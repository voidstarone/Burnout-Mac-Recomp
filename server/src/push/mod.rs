//! Web Push notifications: "your friend started playing".
//!
//! When a player signs in to the lobby, [`FriendNotifier`] (a
//! [`PresenceObserver`] of the friend service) works out whether that is
//! news ([`debounce`]) and queues one message for each friend allowed to
//! know (friends with no block either way, decided by the friend service)
//! who has notifications on and at least one browser subscribed. A worker
//! thread sends them ([`sender`]), so a slow push service never holds up the
//! lobby, and removes subscriptions the push service says are gone.

pub mod debounce;
pub mod sender;
pub mod subscriptions;
pub mod vapid;

use crate::accounts::UserId;
use crate::clock::Clock;
use crate::lobby::friend_service::PresenceObserver;
use debounce::SignInDebounce;
use sender::{Delivery, PushMessage, PushSender};
use std::collections::HashMap;
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use subscriptions::PushStore;

/// A reconnect within this time is not news.
pub const QUIET_TIME: Duration = Duration::from_secs(5 * 60);
/// Messages waiting for the worker; beyond this new ones are dropped.
const QUEUE_LEN: usize = 1024;
/// How long a push service keeps an "is playing" message for an offline
/// browser: after that it is stale.
const ONLINE_MESSAGE_TTL: Duration = Duration::from_secs(15 * 60);
/// Shortest time between two test notifications for one player.
const TEST_INTERVAL: Duration = Duration::from_secs(30);

/// A line for the server log.
pub type PushLog = Arc<dyn Fn(&str) + Send + Sync>;

struct Job {
    recipient: UserId,
    message: PushMessage,
}

/// The message friends get when `name` (user `user`) signs in.
pub fn friend_online_message(user: UserId, name: &str) -> PushMessage {
    PushMessage {
        title: format!("{name} is playing Burnout Paradise"),
        body: format!("{name} just signed in online. Take Paradise City by storm together!"),
        path: "/friends".to_owned(),
        topic: Some(format!("online-{user}")),
        ttl: ONLINE_MESSAGE_TTL,
    }
}

fn test_message() -> PushMessage {
    PushMessage {
        title: "Notifications are on".to_owned(),
        body: "You will hear here when a friend starts playing Burnout Paradise.".to_owned(),
        path: "/notifications".to_owned(),
        topic: Some("test".to_owned()),
        ttl: Duration::from_secs(60),
    }
}

/// What became of a request for a test notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestOutcome {
    Queued,
    NoDevices,
    TooSoon,
    Busy,
}

/// Sends one queued message to every browser of its recipient, removing
/// subscriptions the push service no longer knows.
fn deliver(store: &dyn PushStore, sender: &PushSender, job: &Job, log: &PushLog) {
    for subscription in store.subscriptions(job.recipient) {
        let host = subscription.host();
        match sender.send(&subscription, &job.message) {
            Delivery::Delivered => log(&format!("user {}: delivered via {host}", job.recipient)),
            Delivery::Gone => {
                log(&format!("user {}: subscription at {host} gone, removed", job.recipient));
                if let Err(e) = store.remove(job.recipient, subscription.endpoint()) {
                    log(&e.to_string());
                }
            }
            Delivery::Failed(reason) => log(&format!("user {}: not delivered via {host}: {reason}", job.recipient)),
        }
    }
}

/// Decides who hears of a sign-in and queues their notifications.
pub struct FriendNotifier {
    store: Arc<dyn PushStore>,
    clock: Box<dyn Clock>,
    debounce: Mutex<SignInDebounce>,
    tests: Mutex<HashMap<UserId, Instant>>,
    queue: SyncSender<Job>,
    log: PushLog,
}

impl FriendNotifier {
    /// The notifier and its worker thread, which sends with `sender`.
    pub fn spawn(
        store: Arc<dyn PushStore>,
        sender: PushSender,
        clock: impl Clock + 'static,
        log: PushLog,
    ) -> (Arc<Self>, thread::JoinHandle<()>) {
        let (queue, jobs) = mpsc::sync_channel::<Job>(QUEUE_LEN);
        let worker_store = Arc::clone(&store);
        let worker_log = Arc::clone(&log);
        let worker = thread::spawn(move || {
            for job in jobs {
                deliver(worker_store.as_ref(), &sender, &job, &worker_log);
            }
        });
        let notifier = Self {
            store,
            clock: Box::new(clock),
            debounce: Mutex::new(SignInDebounce::new(QUIET_TIME)),
            tests: Mutex::new(HashMap::new()),
            queue,
            log,
        };
        (Arc::new(notifier), worker)
    }

    fn enqueue(&self, recipient: UserId, message: PushMessage) -> bool {
        match self.queue.try_send(Job { recipient, message }) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                (self.log)("queue full, notification dropped");
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Whether `user` would get a notification now.
    fn reachable(&self, user: UserId) -> bool {
        self.store.enabled(user) && !self.store.subscriptions(user).is_empty()
    }

    /// Sends `user` a test notification, at most once per [`TEST_INTERVAL`].
    pub fn send_test(&self, user: UserId) -> TestOutcome {
        if self.store.subscriptions(user).is_empty() {
            return TestOutcome::NoDevices;
        }
        let now = self.clock.now();
        {
            let mut tests = self.tests.lock().unwrap_or_else(|e| e.into_inner());
            if tests.get(&user).is_some_and(|then| now.saturating_duration_since(*then) < TEST_INTERVAL) {
                return TestOutcome::TooSoon;
            }
            tests.retain(|_, then| now.saturating_duration_since(*then) < TEST_INTERVAL);
            tests.insert(user, now);
        }
        if self.enqueue(user, test_message()) {
            TestOutcome::Queued
        } else {
            TestOutcome::Busy
        }
    }
}

impl PresenceObserver for FriendNotifier {
    fn signed_in(&self, user: UserId, name: &str, audience: &[UserId]) {
        let news = self.debounce.lock().unwrap_or_else(|e| e.into_inner()).signed_in(user, self.clock.now());
        if !news {
            return;
        }
        let message = friend_online_message(user, name);
        let mut queued = 0;
        for &friend in audience {
            if friend != user && self.reachable(friend) && self.enqueue(friend, message.clone()) {
                queued += 1;
            }
        }
        if queued > 0 {
            (self.log)(&format!("user {user} signed in: notifying {queued} friends"));
        }
    }

    fn signed_off(&self, user: UserId) {
        self.debounce.lock().unwrap_or_else(|e| e.into_inner()).signed_off(user, self.clock.now());
    }
}

#[cfg(test)]
mod tests {
    use super::sender::tests::sender;
    use super::subscriptions::tests::subscription;
    use super::subscriptions::MemoryPushStore;
    use super::*;
    use crate::clock::SystemClock;

    fn user(id: u32) -> UserId {
        UserId::new(id).unwrap()
    }

    fn quiet_log() -> PushLog {
        Arc::new(|_: &str| {})
    }

    /// Waits for the worker to send `count` requests.
    fn wait_for(requests: &Mutex<Vec<http::Request<Vec<u8>>>>, count: usize) {
        for _ in 0..200 {
            if requests.lock().unwrap().len() >= count {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("expected {count} requests, got {}", requests.lock().unwrap().len());
    }

    #[test]
    fn friends_with_devices_and_notifications_on_hear_of_a_sign_in_once() {
        let store: Arc<dyn PushStore> = Arc::new(MemoryPushStore::default());
        store.add(user(2), subscription("https://fcm.googleapis.com/fcm/send/two")).unwrap();
        store.add(user(3), subscription("https://fcm.googleapis.com/fcm/send/three")).unwrap();
        store.set_enabled(user(3), false).unwrap();
        let (sender, requests) = sender(201);
        let (notifier, _worker) = FriendNotifier::spawn(Arc::clone(&store), sender, SystemClock, quiet_log());
        notifier.signed_in(user(1), "Rat", &[user(2), user(3), user(4)]);
        wait_for(&requests, 1);
        notifier.signed_off(user(1));
        notifier.signed_in(user(1), "Rat", &[user(2), user(3), user(4)]);
        thread::sleep(Duration::from_millis(50));
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1, "user 3 turned notifications off, 4 has no device, the reconnect is not news");
        assert_eq!(requests[0].uri(), "https://fcm.googleapis.com/fcm/send/two");
    }

    #[test]
    fn gone_subscriptions_are_removed() {
        let store: Arc<dyn PushStore> = Arc::new(MemoryPushStore::default());
        store.add(user(2), subscription("https://fcm.googleapis.com/fcm/send/two")).unwrap();
        let (sender, requests) = sender(410);
        let (notifier, _worker) = FriendNotifier::spawn(Arc::clone(&store), sender, SystemClock, quiet_log());
        assert_eq!(notifier.send_test(user(2)), TestOutcome::Queued);
        assert_eq!(notifier.send_test(user(2)), TestOutcome::TooSoon);
        assert_eq!(notifier.send_test(user(5)), TestOutcome::NoDevices);
        wait_for(&requests, 1);
        for _ in 0..200 {
            if store.subscriptions(user(2)).is_empty() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("subscription not removed after 410");
    }
}
