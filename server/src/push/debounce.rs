//! When a sign-in is news: a player who drops off and reconnects within a
//! few minutes, or has a second connection open, does not set off another
//! "friend started playing" notification.

use crate::accounts::UserId;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    /// Lobby connections open now.
    online: u32,
    /// When the last one ended.
    last_off: Option<Instant>,
    /// When friends were last notified.
    last_notified: Option<Instant>,
}

/// Sign-ins and sign-offs per player, in memory.
pub struct SignInDebounce {
    quiet: Duration,
    seen: HashMap<UserId, Seen>,
}

impl SignInDebounce {
    /// A sign-in is news when the player had no connection open and none
    /// within `quiet`, and friends were not notified within `quiet`.
    pub fn new(quiet: Duration) -> Self {
        Self { quiet, seen: HashMap::new() }
    }

    fn within(&self, then: Option<Instant>, now: Instant) -> bool {
        then.is_some_and(|then| now.saturating_duration_since(then) < self.quiet)
    }

    /// `user` signed in at `now`; true when friends should be notified.
    pub fn signed_in(&mut self, user: UserId, now: Instant) -> bool {
        let seen = self.seen.get(&user).copied().unwrap_or_default();
        let news = seen.online == 0 && !self.within(seen.last_off, now) && !self.within(seen.last_notified, now);
        let entry = self.seen.entry(user).or_default();
        entry.online = entry.online.saturating_add(1);
        if news {
            entry.last_notified = Some(now);
        }
        news
    }

    /// One of `user`'s connections ended at `now`.
    pub fn signed_off(&mut self, user: UserId, now: Instant) {
        if let Some(entry) = self.seen.get_mut(&user) {
            entry.online = entry.online.saturating_sub(1);
            entry.last_off = Some(now);
        }
        // Forget players gone for longer than the quiet time: the table
        // holds only those online or recently seen.
        let quiet = self.quiet;
        let recent = |then: Option<Instant>| then.is_some_and(|then| now.saturating_duration_since(then) < quiet);
        self.seen.retain(|_, seen| seen.online > 0 || recent(seen.last_off) || recent(seen.last_notified));
    }

    /// Players tracked now.
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: Duration = Duration::from_secs(300);

    fn user(id: u32) -> UserId {
        UserId::new(id).unwrap()
    }

    #[test]
    fn reconnects_and_second_connections_are_not_news() {
        let mut debounce = SignInDebounce::new(QUIET);
        let start = Instant::now();
        assert!(debounce.signed_in(user(1), start), "first sign-in");
        assert!(!debounce.signed_in(user(1), start + Duration::from_secs(1)), "second connection");
        debounce.signed_off(user(1), start + Duration::from_secs(2));
        debounce.signed_off(user(1), start + Duration::from_secs(3600));
        assert!(!debounce.signed_in(user(1), start + Duration::from_secs(3660)), "back within the quiet time");
        debounce.signed_off(user(1), start + Duration::from_secs(3700));
        assert!(debounce.signed_in(user(1), start + Duration::from_secs(3700) + QUIET), "back after the quiet time");
        assert!(debounce.signed_in(user(2), start), "players are independent");
    }

    #[test]
    fn notifications_are_spaced_even_after_a_short_session() {
        let mut debounce = SignInDebounce::new(QUIET);
        let start = Instant::now();
        assert!(debounce.signed_in(user(1), start));
        debounce.signed_off(user(1), start);
        assert!(!debounce.signed_in(user(1), start + QUIET - Duration::from_secs(1)));
    }

    #[test]
    fn the_table_forgets_players_long_gone() {
        let mut debounce = SignInDebounce::new(QUIET);
        let start = Instant::now();
        for id in 1..=10 {
            debounce.signed_in(user(id), start);
            debounce.signed_off(user(id), start);
        }
        debounce.signed_in(user(11), start + QUIET * 2);
        debounce.signed_off(user(11), start + QUIET * 2);
        assert_eq!(debounce.len(), 1);
    }
}
