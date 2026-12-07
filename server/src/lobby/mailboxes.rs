//! Delivery of server pushes to other players' connections.
//!
//! Each logged-in connection registers a mailbox under its user ID once a
//! persona is picked; any session can then post packets (`+mgm`, `+who`) to
//! another player, and the owning connection sends them between the client's
//! own packets ([`super::connection::Responder::pushes`]). A user has at most
//! one mailbox: a newer connection replaces the older one's (rule 7, a
//! session belongs to one connection).

use super::packet::Packet;
use crate::accounts::UserId;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;

/// Most packets waiting for one connection; above this, posts are dropped
/// and the connection will catch up from the next full update (rule 11).
pub const MAX_QUEUED: usize = 64;

struct Slot {
    owner: u64,
    sender: Sender<Packet>,
    queued: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// Every registered mailbox. Shared by all lobby connections.
#[derive(Default)]
pub struct Mailboxes {
    slots: Mutex<HashMap<UserId, Slot>>,
    next_owner: AtomicU64,
}

/// The receiving side, owned by one connection. Unregisters itself when
/// dropped, unless a newer connection has taken the user's slot.
pub struct Mailbox {
    user: UserId,
    owner: u64,
    receiver: Receiver<Packet>,
    queued: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Mailbox {
    /// Everything posted so far, oldest first.
    pub fn take(&self) -> Vec<Packet> {
        let packets: Vec<Packet> = self.receiver.try_iter().collect();
        self.queued.fetch_sub(packets.len(), Ordering::SeqCst);
        packets
    }

    pub fn user(&self) -> UserId {
        self.user
    }
}

impl Mailboxes {
    fn slots(&self) -> std::sync::MutexGuard<'_, HashMap<UserId, Slot>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Opens `user`'s mailbox, replacing any older one.
    pub fn open(&self, user: UserId) -> Mailbox {
        let (sender, receiver) = mpsc::channel();
        let owner = self.next_owner.fetch_add(1, Ordering::SeqCst);
        let queued = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        self.slots().insert(user, Slot { owner, sender, queued: queued.clone() });
        Mailbox { user, owner, receiver, queued }
    }

    /// Closes `mailbox`'s slot if it is still the current one for its user.
    pub fn close(&self, mailbox: &Mailbox) {
        let mut slots = self.slots();
        if slots.get(&mailbox.user).is_some_and(|slot| slot.owner == mailbox.owner) {
            slots.remove(&mailbox.user);
        }
    }

    /// Posts `packet` to `user`. Returns false if the user has no mailbox or
    /// too much is already waiting.
    pub fn post(&self, user: UserId, packet: Packet) -> bool {
        let slots = self.slots();
        let Some(slot) = slots.get(&user) else { return false };
        if slot.queued.load(Ordering::SeqCst) >= MAX_QUEUED {
            return false;
        }
        slot.queued.fetch_add(1, Ordering::SeqCst);
        if slot.sender.send(packet).is_err() {
            slot.queued.fetch_sub(1, Ordering::SeqCst);
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lobby::packet::Tag;

    fn packet(n: u8) -> Packet {
        Packet::new(Tag::new(b"+mgm"), Tag::ZERO, vec![n, 0])
    }

    #[test]
    fn posts_reach_the_current_mailbox_only() {
        let boxes = Mailboxes::default();
        let user = UserId::new(5).unwrap();
        assert!(!boxes.post(user, packet(1)), "no mailbox yet");
        let old = boxes.open(user);
        assert!(boxes.post(user, packet(1)));
        assert_eq!(old.take(), vec![packet(1)]);
        let new = boxes.open(user);
        boxes.close(&old);
        assert!(boxes.post(user, packet(2)), "closing the replaced mailbox keeps the new one");
        assert_eq!(new.take(), vec![packet(2)]);
        assert!(old.take().is_empty());
        boxes.close(&new);
        assert!(!boxes.post(user, packet(3)));
    }

    #[test]
    fn a_full_mailbox_drops_posts() {
        let boxes = Mailboxes::default();
        let user = UserId::new(5).unwrap();
        let mailbox = boxes.open(user);
        for _ in 0..MAX_QUEUED {
            assert!(boxes.post(user, packet(0)));
        }
        assert!(!boxes.post(user, packet(0)));
        assert_eq!(mailbox.take().len(), MAX_QUEUED);
        assert!(boxes.post(user, packet(0)), "room again once taken");
    }
}
