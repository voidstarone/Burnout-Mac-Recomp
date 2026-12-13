//! What friends see of each other while signed in: presence and game
//! invites. Nothing here is saved; it ends with the player's connection.

use crate::accounts::UserId;
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

/// A player's presence as the game reports it with `fupr`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Presence {
    /// The game's presence number (`PRES`); 0 means offline.
    pub state: u16,
    /// Friends may join the player's game (`JOIN=1`).
    pub joinable: bool,
}

#[derive(Default)]
struct State {
    presence: HashMap<UserId, Presence>,
    /// Game invites, from and to.
    invites: BTreeSet<(UserId, UserId)>,
}

/// Presence and game invites of every signed-in player. Shared by all
/// lobby connections.
#[derive(Default)]
pub struct FriendActivity {
    state: Mutex<State>,
}

impl FriendActivity {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_presence(&self, user: UserId, presence: Presence) {
        self.lock().presence.insert(user, presence);
    }

    /// The player's presence; offline when they never sent one.
    pub fn presence(&self, user: UserId) -> Presence {
        self.lock().presence.get(&user).copied().unwrap_or_default()
    }

    /// `from` invites `to` into their game. False if already invited.
    pub fn invite(&self, from: UserId, to: UserId) -> bool {
        self.lock().invites.insert((from, to))
    }

    pub fn invited(&self, from: UserId, to: UserId) -> bool {
        self.lock().invites.contains(&(from, to))
    }

    /// Drops the invites between the two players, either way. False if
    /// there were none.
    pub fn cancel_invites(&self, a: UserId, b: UserId) -> bool {
        let mut state = self.lock();
        let one = state.invites.remove(&(a, b));
        let other = state.invites.remove(&(b, a));
        one || other
    }

    /// The player signed off: their presence and invites go. Returns the
    /// other players who had an invite from or to them.
    pub fn sign_off(&self, user: UserId) -> Vec<UserId> {
        let mut state = self.lock();
        state.presence.remove(&user);
        let mut others = Vec::new();
        state.invites.retain(|&(from, to)| {
            if from == user || to == user {
                others.push(if from == user { to } else { from });
                false
            } else {
                true
            }
        });
        others
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: u32) -> UserId {
        UserId::new(id).unwrap()
    }

    #[test]
    fn presence_and_invites_end_with_the_connection() {
        let activity = FriendActivity::default();
        assert_eq!(activity.presence(user(1)), Presence::default());
        activity.set_presence(user(1), Presence { state: 1, joinable: true });
        assert!(activity.invite(user(1), user(2)));
        assert!(!activity.invite(user(1), user(2)));
        activity.invite(user(3), user(1));
        assert!(activity.invited(user(1), user(2)) && !activity.invited(user(2), user(1)));
        assert_eq!(activity.sign_off(user(1)), vec![user(2), user(3)]);
        assert_eq!(activity.presence(user(1)), Presence::default());
        assert!(!activity.invited(user(3), user(1)));
        activity.invite(user(4), user(5));
        assert!(activity.cancel_invites(user(5), user(4)));
        assert!(!activity.cancel_invites(user(5), user(4)));
    }
}
