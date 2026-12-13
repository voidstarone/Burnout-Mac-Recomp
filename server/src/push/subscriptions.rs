//! Push subscriptions: where to send a player's notifications, per browser
//! or device, and whether the player wants them at all.
//!
//! A subscription comes from the browser's `PushManager.subscribe()`: the
//! push service's endpoint URL and the browser's keys (RFC 8291: a P-256
//! public key and a 16-byte authentication secret). The endpoint is a URL
//! the server will POST to, so it is checked against [`EndpointPolicy`]:
//! HTTPS to a known push service only. Anything else would let a visitor
//! make the server send requests into its own network (SSRF).
//!
//! The store can be backed by a file, one line per subscription
//! (`sub <user ID> <endpoint> <p256dh> <auth>`, keys in unpadded base64url)
//! and one per player who turned notifications off (`off <user ID>`).
//! Rewritten whole after every change, readable by its owner only.

use crate::accounts::UserId;
use crate::private_file::{read_limited, write_private};
use base64ct::{Base64UrlUnpadded, Encoding};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Longest endpoint URL accepted. Real ones are under 600 characters.
pub const MAX_ENDPOINT_LEN: usize = 1024;
/// Browsers and devices one player may register; the oldest is dropped.
pub const MAX_SUBSCRIPTIONS_PER_USER: usize = 8;
/// Longest base64url key field accepted (a 65-byte key is 87 characters).
pub const MAX_KEY_FIELD_LEN: usize = 128;
const P256DH_LEN: usize = 65;
const AUTH_LEN: usize = 16;
/// Largest subscription file read at startup.
const MAX_FILE_LEN: u64 = 64 * 1024 * 1024;

/// The push services of the browsers in use: host, or `.suffix` for any
/// host under it. Port 443 only, and only as browsers spell it: lowercase,
/// no port.
const PUSH_SERVICES: &[&str] = &[
    // Chrome, Edge on Android, Opera, Samsung Internet.
    "fcm.googleapis.com",
    // Firefox.
    ".push.services.mozilla.com",
    // Safari on macOS, iOS and iPadOS home-screen web apps.
    ".push.apple.com",
    // Edge on Windows.
    ".notify.windows.com",
];

/// Which endpoint URLs the server will send to.
#[derive(Clone, Debug, Default)]
pub struct EndpointPolicy {
    /// Extra URL prefixes allowed, for a local test push service only.
    test_prefixes: Vec<String>,
}

impl EndpointPolicy {
    /// The browsers' push services only.
    pub fn public() -> Self {
        Self::default()
    }

    /// Also allows endpoints starting with `prefix` (which must end with
    /// `/`), plain HTTP included: for a mock push service in tests.
    pub fn with_test_prefix(mut self, prefix: &str) -> Self {
        self.test_prefixes.push(prefix.to_owned());
        self
    }

    /// Whether the server may POST to `endpoint`.
    pub fn allows(&self, endpoint: &str) -> bool {
        if !endpoint_form_ok(endpoint) {
            return false;
        }
        if self.test_prefixes.iter().any(|prefix| prefix.ends_with('/') && endpoint.starts_with(prefix.as_str())) {
            return true;
        }
        let Ok(uri) = endpoint.parse::<http::Uri>() else {
            return false;
        };
        let Some(authority) = uri.authority() else {
            return false;
        };
        if uri.scheme_str() != Some("https") || authority.as_str().contains('@') {
            return false;
        }
        // Only the one spelling browsers use (lowercase host, no port), so
        // that one endpoint cannot be stored twice under different spellings,
        // and the default port 443 is the only one.
        let host = authority.host();
        if authority.as_str() != host || host.bytes().any(|b| b.is_ascii_uppercase()) {
            return false;
        }
        PUSH_SERVICES.iter().any(|service| {
            if service.starts_with('.') {
                // Any host under the domain, not the domain itself.
                host.len() > service.len() && host.ends_with(service)
            } else {
                host == *service
            }
        })
    }
}

/// Printable ASCII without spaces, of a sane length.
fn endpoint_form_ok(endpoint: &str) -> bool {
    (1..=MAX_ENDPOINT_LEN).contains(&endpoint.len()) && endpoint.bytes().all(|b| (0x21..0x7f).contains(&b))
}

/// Why a subscription was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubscriptionError {
    /// Not a push service the server sends to.
    Endpoint,
    /// The browser's public key is not a P-256 point.
    Key,
    /// The authentication secret is not 16 bytes.
    Auth,
}

impl fmt::Display for SubscriptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SubscriptionError::Endpoint => write!(f, "endpoint is not a known push service"),
            SubscriptionError::Key => write!(f, "bad p256dh key"),
            SubscriptionError::Auth => write!(f, "bad auth secret"),
        }
    }
}

impl std::error::Error for SubscriptionError {}

/// One browser's push subscription. The endpoint is a capability (whoever
/// knows it can try to send to the browser), so `Debug` shows only its host.
#[derive(Clone, PartialEq, Eq)]
pub struct Subscription {
    endpoint: String,
    p256dh: [u8; P256DH_LEN],
    auth: [u8; AUTH_LEN],
}

fn decode_key<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() > MAX_KEY_FIELD_LEN {
        return None;
    }
    // Some browsers pad; the standard form is unpadded.
    let bytes = Base64UrlUnpadded::decode_vec(text.trim_end_matches('=')).ok()?;
    bytes.try_into().ok()
}

impl Subscription {
    /// A subscription as the browser sent it, checked against `policy`.
    pub fn parse(endpoint: &str, p256dh: &str, auth: &str, policy: &EndpointPolicy) -> Result<Self, SubscriptionError> {
        if !policy.allows(endpoint) {
            return Err(SubscriptionError::Endpoint);
        }
        Self::parse_stored(endpoint, p256dh, auth)
    }

    /// A subscription read back from the store: its form is checked, the
    /// endpoint policy is applied when sending.
    fn parse_stored(endpoint: &str, p256dh: &str, auth: &str) -> Result<Self, SubscriptionError> {
        if !endpoint_form_ok(endpoint) {
            return Err(SubscriptionError::Endpoint);
        }
        let p256dh: [u8; P256DH_LEN] = decode_key(p256dh).ok_or(SubscriptionError::Key)?;
        if p256dh[0] != 0x04 || p256::PublicKey::from_sec1_bytes(&p256dh).is_err() {
            return Err(SubscriptionError::Key);
        }
        let auth = decode_key(auth).ok_or(SubscriptionError::Auth)?;
        Ok(Self { endpoint: endpoint.to_owned(), p256dh, auth })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// The browser's P-256 public key, uncompressed SEC1.
    pub fn p256dh(&self) -> &[u8; P256DH_LEN] {
        &self.p256dh
    }

    pub fn auth(&self) -> &[u8; AUTH_LEN] {
        &self.auth
    }

    /// The push service's host, for logs.
    pub fn host(&self) -> String {
        self.endpoint
            .parse::<http::Uri>()
            .ok()
            .and_then(|uri| uri.host().map(str::to_owned))
            .unwrap_or_else(|| "?".to_owned())
    }

    fn line(&self, user: UserId) -> String {
        format!(
            "sub {user} {} {} {}\n",
            self.endpoint,
            Base64UrlUnpadded::encode_string(&self.p256dh),
            Base64UrlUnpadded::encode_string(&self.auth)
        )
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Subscription({})", self.host())
    }
}

#[derive(Debug)]
pub struct PushStoreError(String);

impl fmt::Display for PushStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "push subscription store error: {}", self.0)
    }
}

impl std::error::Error for PushStoreError {}

/// Where push subscriptions and the players' choices live.
pub trait PushStore: Send + Sync {
    /// Adds a browser for `user`. An endpoint already registered (by anyone)
    /// is replaced; beyond the cap the oldest of the user's is dropped.
    fn add(&self, user: UserId, subscription: Subscription) -> Result<(), PushStoreError>;
    /// Removes `user`'s subscription with this endpoint. False if none.
    fn remove(&self, user: UserId, endpoint: &str) -> Result<bool, PushStoreError>;
    /// Removes all of `user`'s subscriptions.
    fn remove_all(&self, user: UserId) -> Result<(), PushStoreError>;
    fn subscriptions(&self, user: UserId) -> Vec<Subscription>;
    /// Whether `user` wants notifications (on unless turned off).
    fn enabled(&self, user: UserId) -> bool;
    fn set_enabled(&self, user: UserId, enabled: bool) -> Result<(), PushStoreError>;
}

#[derive(Clone, Default, PartialEq, Eq)]
struct UserPush {
    off: bool,
    /// Oldest first.
    subscriptions: Vec<Subscription>,
}

/// Subscriptions kept in memory, saved to a file when opened with [`open`].
///
/// [`open`]: MemoryPushStore::open
#[derive(Default)]
pub struct MemoryPushStore {
    users: Mutex<BTreeMap<UserId, UserPush>>,
    file: Option<PathBuf>,
}

impl MemoryPushStore {
    /// A store saved to `path`, loaded from it if it exists. A malformed
    /// line is an error.
    pub fn open(path: &Path) -> Result<Self, PushStoreError> {
        let text = read_limited(path, MAX_FILE_LEN).map_err(|e| PushStoreError(format!("{}: {e}", path.display())))?;
        let users = match text {
            Some(text) => {
                parse_file(&text).map_err(|reason| PushStoreError(format!("{}: {reason}", path.display())))?
            }
            None => BTreeMap::new(),
        };
        Ok(Self { users: Mutex::new(users), file: Some(path.to_owned()) })
    }

    /// Number of subscriptions, over all players.
    pub fn len(&self) -> usize {
        self.lock().values().map(|user| user.subscriptions.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<UserId, UserPush>> {
        self.users.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Applies `change` to a copy, saves it, then keeps it: a failed save
    /// changes nothing, and changes from many threads never overwrite each
    /// other (the lock is held throughout).
    fn change<T>(&self, change: impl FnOnce(&mut BTreeMap<UserId, UserPush>) -> T) -> Result<T, PushStoreError> {
        let mut users = self.lock();
        let mut changed = users.clone();
        let result = change(&mut changed);
        changed.retain(|_, user| user.off || !user.subscriptions.is_empty());
        if changed != *users {
            if let Some(path) = &self.file {
                save_file(path, &changed)?;
            }
            *users = changed;
        }
        Ok(result)
    }
}

impl PushStore for MemoryPushStore {
    fn add(&self, user: UserId, subscription: Subscription) -> Result<(), PushStoreError> {
        self.change(|users| {
            for entry in users.values_mut() {
                entry.subscriptions.retain(|existing| existing.endpoint != subscription.endpoint);
            }
            let entry = users.entry(user).or_default();
            entry.subscriptions.push(subscription);
            let excess = entry.subscriptions.len().saturating_sub(MAX_SUBSCRIPTIONS_PER_USER);
            entry.subscriptions.drain(..excess);
        })
    }

    fn remove(&self, user: UserId, endpoint: &str) -> Result<bool, PushStoreError> {
        self.change(|users| {
            let Some(entry) = users.get_mut(&user) else {
                return false;
            };
            let before = entry.subscriptions.len();
            entry.subscriptions.retain(|existing| existing.endpoint != endpoint);
            entry.subscriptions.len() != before
        })
    }

    fn remove_all(&self, user: UserId) -> Result<(), PushStoreError> {
        self.change(|users| {
            if let Some(entry) = users.get_mut(&user) {
                entry.subscriptions.clear();
            }
        })
    }

    fn subscriptions(&self, user: UserId) -> Vec<Subscription> {
        self.lock().get(&user).map(|entry| entry.subscriptions.clone()).unwrap_or_default()
    }

    fn enabled(&self, user: UserId) -> bool {
        !self.lock().get(&user).is_some_and(|entry| entry.off)
    }

    fn set_enabled(&self, user: UserId, enabled: bool) -> Result<(), PushStoreError> {
        self.change(|users| users.entry(user).or_default().off = !enabled)
    }
}

fn parse_file(text: &str) -> Result<BTreeMap<UserId, UserPush>, String> {
    let mut users: BTreeMap<UserId, UserPush> = BTreeMap::new();
    for (number, line) in (1..).zip(text.lines()) {
        let parts: Vec<&str> = line.split(' ').collect();
        let user =
            |text: &str| text.parse().ok().and_then(UserId::new).ok_or_else(|| format!("line {number}: bad user ID"));
        match parts[..] {
            ["off", id] => users.entry(user(id)?).or_default().off = true,
            ["sub", id, endpoint, p256dh, auth] => {
                let subscription =
                    Subscription::parse_stored(endpoint, p256dh, auth).map_err(|e| format!("line {number}: {e}"))?;
                if users.values().any(|entry| entry.subscriptions.iter().any(|s| s.endpoint == subscription.endpoint)) {
                    return Err(format!("line {number}: duplicate endpoint"));
                }
                users.entry(user(id)?).or_default().subscriptions.push(subscription);
            }
            _ => return Err(format!("line {number}: expected 'sub' or 'off' line")),
        }
    }
    Ok(users)
}

fn save_file(path: &Path, users: &BTreeMap<UserId, UserPush>) -> Result<(), PushStoreError> {
    let mut text = String::new();
    for (user, entry) in users {
        if entry.off {
            text.push_str(&format!("off {user}\n"));
        }
        for subscription in &entry.subscriptions {
            text.push_str(&subscription.line(*user));
        }
    }
    write_private(path, text.as_bytes()).map_err(|e| PushStoreError(format!("{}: {e}", path.display())))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A valid browser key (from RFC 8291, appendix A).
    pub const P256DH: &str = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    pub const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";

    fn user(id: u32) -> UserId {
        UserId::new(id).unwrap()
    }

    pub fn subscription(endpoint: &str) -> Subscription {
        Subscription::parse(endpoint, P256DH, AUTH, &EndpointPolicy::public()).unwrap()
    }

    #[test]
    fn only_known_push_services_over_https() {
        let policy = EndpointPolicy::public();
        for good in [
            "https://fcm.googleapis.com/fcm/send/abc:def",
            "https://updates.push.services.mozilla.com/wpush/v2/gAAAA",
            "https://web.push.apple.com/QGuQ",
            "https://wns2-par02p.notify.windows.com/w/?token=AQE",
        ] {
            assert!(policy.allows(good), "{good}");
        }
        for bad in [
            "http://fcm.googleapis.com/fcm/send/x",
            "https://fcm.googleapis.com:8443/x",
            // Other spellings of a good endpoint: one spelling only.
            "https://FCM.googleapis.com/fcm/send/x",
            "https://fcm.googleapis.com:443/fcm/send/x",
            "https://fcm.googleapis.com./fcm/send/x",
            "https://evil.example/fcm.googleapis.com/",
            "https://fcm.googleapis.com.evil.example/x",
            "https://user@fcm.googleapis.com/x",
            "https://push.apple.com/x",
            "https://evilpush.apple.com.example/x",
            "https://notpush.apple.com/x",
            "https://127.0.0.1/x",
            "https://10.1.2.3/x",
            "https://fcm.googleapis.com/a b",
            "https://fcm.googleapis.com/\u{e9}",
            "",
        ] {
            assert!(!policy.allows(bad), "{bad}");
        }
        assert!(!policy.allows(&format!("https://fcm.googleapis.com/{}", "a".repeat(MAX_ENDPOINT_LEN))));
        let test = EndpointPolicy::public().with_test_prefix("http://10.9.8.7:9999/");
        assert!(test.allows("http://10.9.8.7:9999/push/1"));
        assert!(!test.allows("http://10.9.8.7:99999/push/1"));
        assert!(!EndpointPolicy::public().with_test_prefix("http://h").allows("http://h.evil/"), "prefixes end with /");
    }

    #[test]
    fn keys_are_checked() {
        let policy = EndpointPolicy::public();
        let endpoint = "https://fcm.googleapis.com/fcm/send/x";
        assert!(Subscription::parse(endpoint, P256DH, AUTH, &policy).is_ok());
        assert!(Subscription::parse(endpoint, &format!("{P256DH}="), &format!("{AUTH}=="), &policy).is_ok(), "padding");
        assert_eq!(Subscription::parse(endpoint, "AAAA", AUTH, &policy), Err(SubscriptionError::Key));
        let off_curve = format!("BA{}", &P256DH[2..]);
        assert_eq!(Subscription::parse(endpoint, &off_curve, AUTH, &policy), Err(SubscriptionError::Key));
        assert_eq!(Subscription::parse(endpoint, P256DH, "AAAA", &policy), Err(SubscriptionError::Auth));
        assert_eq!(Subscription::parse(endpoint, &"A".repeat(4096), AUTH, &policy), Err(SubscriptionError::Key));
        let debug = format!("{:?}", subscription(endpoint));
        assert_eq!(debug, "Subscription(fcm.googleapis.com)", "the endpoint itself is not printed");
    }

    #[test]
    fn per_user_cap_moves_and_settings() {
        let store = MemoryPushStore::default();
        for i in 0..MAX_SUBSCRIPTIONS_PER_USER + 2 {
            store.add(user(1), subscription(&format!("https://fcm.googleapis.com/fcm/send/{i}"))).unwrap();
        }
        let kept = store.subscriptions(user(1));
        assert_eq!(kept.len(), MAX_SUBSCRIPTIONS_PER_USER);
        assert!(kept[0].endpoint().ends_with("/2"), "oldest dropped");
        store.add(user(2), subscription("https://fcm.googleapis.com/fcm/send/5")).unwrap();
        assert_eq!(store.subscriptions(user(1)).len(), MAX_SUBSCRIPTIONS_PER_USER - 1, "an endpoint has one owner");
        assert!(store.remove(user(1), "https://fcm.googleapis.com/fcm/send/6").unwrap());
        assert!(!store.remove(user(2), "https://fcm.googleapis.com/fcm/send/7").unwrap(), "not another's");
        assert!(store.enabled(user(3)));
        store.set_enabled(user(3), false).unwrap();
        assert!(!store.enabled(user(3)));
        store.remove_all(user(1)).unwrap();
        assert!(store.subscriptions(user(1)).is_empty());
    }

    #[test]
    fn file_survives_a_restart_and_bad_files_are_refused() {
        let dir = std::env::temp_dir().join(format!("paradise-push-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("push-subscriptions.txt");
        let _ = std::fs::remove_file(&path);
        let store = MemoryPushStore::open(&path).unwrap();
        store.add(user(4), subscription("https://web.push.apple.com/abc")).unwrap();
        store.set_enabled(user(5), false).unwrap();
        let reopened = MemoryPushStore::open(&path).unwrap();
        assert_eq!(reopened.subscriptions(user(4)), vec![subscription("https://web.push.apple.com/abc")]);
        assert!(!reopened.enabled(user(5)));
        for bad in ["sub 1 x y z\n", "off 0\n", "what\n", "sub 1 https://a/ AAAA BTBZMqHH6r4Tts7J_aSIgg\n"] {
            std::fs::write(&path, bad).unwrap();
            assert!(MemoryPushStore::open(&path).is_err(), "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
