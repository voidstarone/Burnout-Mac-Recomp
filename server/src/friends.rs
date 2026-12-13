//! Friends lists: who is friends with whom, open friend requests and blocks.
//!
//! The game keeps its friends list on the lobby server (`fget`, `fupd`,
//! `fflu`; protocol in docs/ONLINE-PROGRESS.md, "Friends"). This module holds
//! the lasting part of it, by user ID so that a renamed account keeps its
//! friends:
//! - a friendship, which both players agreed to;
//! - a friend request from one player to another, not yet answered;
//! - a block: the blocker never hears from the blocked player again.
//!
//! A block is never revealed to the blocked player. Their friend request to
//! the blocker is stored as usual and stays pending on their side, but the
//! blocker does not see it ([`Standing::request_received`] is false while
//! the block stands); a request already pending when the block is made stays
//! the same way. A friendship ends with a block, which looks the same to the
//! other player as being removed.
//!
//! Presence and game invites last only while players are signed in and live
//! in [`crate::lobby::friend_activity`].
//!
//! The store can be backed by a file, one relation per line: kind
//! (`friend`, `request`, `block`) and two user IDs, separated by spaces. A
//! friendship is written once, lower ID first; a request and a block go from
//! the first ID to the second. The file is rewritten whole (temporary file,
//! then rename) after every change, readable by its owner only, like the
//! account and login-token files.

use crate::accounts::UserId;
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Most players one user's list may hold (friends, requests both ways and
/// blocks together): the game's own list has room for 100 (0x00808ED3).
pub const MAX_RELATIONS_PER_USER: usize = 100;
/// Largest friends file read at startup.
const MAX_FILE_LEN: u64 = 64 * 1024 * 1024;

/// How one user stands towards another, from the first user's side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    pub friends: bool,
    /// The first user asked the other to be friends.
    pub request_sent: bool,
    /// The other user asked the first to be friends.
    pub request_received: bool,
    /// The first user blocked the other.
    pub blocked: bool,
    /// The other user blocked the first.
    pub blocked_by: bool,
}

impl Standing {
    /// Nothing links the two users.
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// What a friend request did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestOutcome {
    /// The request waits for the other player.
    Sent,
    /// The other player had asked first: the two are friends now.
    BecameFriends,
    /// Stored, but the other player blocked the asker and never sees it.
    /// The asker is told the same as for [`RequestOutcome::Sent`].
    Shadowed,
    /// Nothing changed: already friends, already asked, or the asker blocks
    /// the other.
    Unchanged,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FriendError {
    /// A user cannot befriend or block themselves.
    SameUser,
    /// The list of one of the two users is full.
    ListFull,
    Internal(String),
}

impl fmt::Display for FriendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FriendError::SameUser => write!(f, "a player cannot be their own friend"),
            FriendError::ListFull => write!(f, "friends list full ({MAX_RELATIONS_PER_USER})"),
            FriendError::Internal(reason) => write!(f, "friends store error: {reason}"),
        }
    }
}

impl std::error::Error for FriendError {}

/// Where friends lists live. Shared by every connection.
pub trait FriendStore: Send + Sync {
    /// Everyone linked to `user`, with how `user` stands towards them.
    fn list(&self, user: UserId) -> Vec<(UserId, Standing)>;
    /// How `user` stands towards `other`.
    fn standing(&self, user: UserId, other: UserId) -> Standing;
    /// `from` asks `to` to be friends; a request the other way is accepted.
    fn request(&self, from: UserId, to: UserId) -> Result<RequestOutcome, FriendError>;
    /// `user` accepts `other`'s request. False if there was none.
    fn accept(&self, user: UserId, other: UserId) -> Result<bool, FriendError>;
    /// Ends a friendship, withdraws `user`'s request to `other` or declines
    /// `other`'s request. Blocks stay. False if there was nothing to remove.
    fn remove(&self, user: UserId, other: UserId) -> Result<bool, FriendError>;
    /// `user` blocks `other`: any friendship or request between them ends.
    fn block(&self, user: UserId, other: UserId) -> Result<(), FriendError>;
    /// `user` lifts a block on `other`. False if there was none.
    fn unblock(&self, user: UserId, other: UserId) -> Result<bool, FriendError>;
}

/// One stored relation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Relation {
    /// Lower ID first.
    Friends(UserId, UserId),
    /// From, to.
    Request(UserId, UserId),
    /// Blocker, blocked.
    Block(UserId, UserId),
}

impl Relation {
    fn friends(a: UserId, b: UserId) -> Self {
        Relation::Friends(a.min(b), a.max(b))
    }

    fn involves(&self, user: UserId) -> Option<UserId> {
        let (a, b) = match *self {
            Relation::Friends(a, b) | Relation::Request(a, b) | Relation::Block(a, b) => (a, b),
        };
        if a == user {
            Some(b)
        } else if b == user {
            Some(a)
        } else {
            None
        }
    }

    fn line(&self) -> String {
        match self {
            Relation::Friends(a, b) => format!("friend {a} {b}\n"),
            Relation::Request(a, b) => format!("request {a} {b}\n"),
            Relation::Block(a, b) => format!("block {a} {b}\n"),
        }
    }
}

/// Friends lists kept in memory, and saved to a file when opened with
/// [`open`].
///
/// [`open`]: MemoryFriends::open
#[derive(Default)]
pub struct MemoryFriends {
    relations: Mutex<BTreeSet<Relation>>,
    file: Option<PathBuf>,
}

impl MemoryFriends {
    /// A store saved to `path`, loaded from it if it exists. A malformed
    /// line is an error.
    pub fn open(path: &Path) -> Result<Self, FriendError> {
        let relations = match fs::metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeSet::new(),
            Err(e) => return Err(file_error(path, e)),
            Ok(meta) if meta.len() > MAX_FILE_LEN => {
                return Err(FriendError::Internal(format!("{} is larger than {MAX_FILE_LEN} bytes", path.display())))
            }
            Ok(_) => parse_file(&fs::read_to_string(path).map_err(|e| file_error(path, e))?)
                .map_err(|reason| FriendError::Internal(format!("{}: {reason}", path.display())))?,
        };
        Ok(Self { relations: Mutex::new(relations), file: Some(path.to_owned()) })
    }

    /// Number of stored relations.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeSet<Relation>> {
        self.relations.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Applies `change` to a copy, saves the copy, then keeps it: a failed
    /// save changes nothing.
    fn change<T>(
        &self,
        change: impl FnOnce(&mut BTreeSet<Relation>) -> Result<T, FriendError>,
    ) -> Result<T, FriendError> {
        let mut relations = self.lock();
        let mut changed = relations.clone();
        let result = change(&mut changed)?;
        if changed != *relations {
            if let Some(path) = &self.file {
                save_file(path, &changed)?;
            }
            *relations = changed;
        }
        Ok(result)
    }
}

fn standing_in(relations: &BTreeSet<Relation>, user: UserId, other: UserId) -> Standing {
    Standing {
        friends: relations.contains(&Relation::friends(user, other)),
        request_sent: relations.contains(&Relation::Request(user, other)),
        // A request from a player `user` blocked stays out of sight.
        request_received: relations.contains(&Relation::Request(other, user))
            && !relations.contains(&Relation::Block(user, other)),
        blocked: relations.contains(&Relation::Block(user, other)),
        blocked_by: relations.contains(&Relation::Block(other, user)),
    }
}

/// The users `user` has any relation with.
fn linked(relations: &BTreeSet<Relation>, user: UserId) -> BTreeSet<UserId> {
    relations.iter().filter_map(|relation| relation.involves(user)).collect()
}

/// Fails if adding a link between the two would overfill either list.
fn check_room(relations: &BTreeSet<Relation>, a: UserId, b: UserId) -> Result<(), FriendError> {
    for (user, other) in [(a, b), (b, a)] {
        let links = linked(relations, user);
        if !links.contains(&other) && links.len() >= MAX_RELATIONS_PER_USER {
            return Err(FriendError::ListFull);
        }
    }
    Ok(())
}

impl FriendStore for MemoryFriends {
    fn list(&self, user: UserId) -> Vec<(UserId, Standing)> {
        let relations = self.lock();
        linked(&relations, user).into_iter().map(|other| (other, standing_in(&relations, user, other))).collect()
    }

    fn standing(&self, user: UserId, other: UserId) -> Standing {
        standing_in(&self.lock(), user, other)
    }

    fn request(&self, from: UserId, to: UserId) -> Result<RequestOutcome, FriendError> {
        if from == to {
            return Err(FriendError::SameUser);
        }
        self.change(|relations| {
            let standing = standing_in(relations, from, to);
            if standing.friends || standing.request_sent || standing.blocked {
                return Ok(RequestOutcome::Unchanged);
            }
            if standing.blocked_by {
                // Pending for the asker, invisible to the blocker. Only the
                // asker's list needs room: the blocker's does not show it.
                if linked(relations, from).len() >= MAX_RELATIONS_PER_USER && !linked(relations, from).contains(&to) {
                    return Err(FriendError::ListFull);
                }
                relations.insert(Relation::Request(from, to));
                return Ok(RequestOutcome::Shadowed);
            }
            if standing.request_received {
                relations.remove(&Relation::Request(to, from));
                relations.insert(Relation::friends(from, to));
                return Ok(RequestOutcome::BecameFriends);
            }
            check_room(relations, from, to)?;
            relations.insert(Relation::Request(from, to));
            Ok(RequestOutcome::Sent)
        })
    }

    fn accept(&self, user: UserId, other: UserId) -> Result<bool, FriendError> {
        self.change(|relations| {
            // No friendship through a block, either way.
            if relations.contains(&Relation::Block(user, other)) || relations.contains(&Relation::Block(other, user)) {
                return Ok(false);
            }
            if !relations.remove(&Relation::Request(other, user)) {
                return Ok(false);
            }
            relations.remove(&Relation::Request(user, other));
            relations.insert(Relation::friends(user, other));
            Ok(true)
        })
    }

    fn remove(&self, user: UserId, other: UserId) -> Result<bool, FriendError> {
        self.change(|relations| {
            let ended = relations.remove(&Relation::friends(user, other));
            let withdrawn = relations.remove(&Relation::Request(user, other));
            let declined = relations.remove(&Relation::Request(other, user));
            Ok(ended || withdrawn || declined)
        })
    }

    fn block(&self, user: UserId, other: UserId) -> Result<(), FriendError> {
        if user == other {
            return Err(FriendError::SameUser);
        }
        self.change(|relations| {
            relations.remove(&Relation::friends(user, other));
            relations.remove(&Relation::Request(user, other));
            // `other`'s pending request stays, hidden from `user`: removing it
            // would show `other` that something happened.
            check_room(relations, user, other)?;
            relations.insert(Relation::Block(user, other));
            Ok(())
        })
    }

    fn unblock(&self, user: UserId, other: UserId) -> Result<bool, FriendError> {
        self.change(|relations| Ok(relations.remove(&Relation::Block(user, other))))
    }
}

fn file_error(path: &Path, e: io::Error) -> FriendError {
    FriendError::Internal(format!("{}: {e}", path.display()))
}

fn parse_file(text: &str) -> Result<BTreeSet<Relation>, String> {
    let mut relations = BTreeSet::new();
    for (number, line) in (1..).zip(text.lines()) {
        let mut parts = line.split(' ');
        let (Some(kind), Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            return Err(format!("line {number}: expected kind and two user IDs"));
        };
        let id =
            |text: &str| text.parse().ok().and_then(UserId::new).ok_or_else(|| format!("line {number}: bad user ID"));
        let (a, b) = (id(a)?, id(b)?);
        if a == b {
            return Err(format!("line {number}: a user related to themselves"));
        }
        let relation = match kind {
            "friend" => Relation::friends(a, b),
            "request" => Relation::Request(a, b),
            "block" => Relation::Block(a, b),
            _ => return Err(format!("line {number}: unknown kind {kind:?}")),
        };
        if !relations.insert(relation) {
            return Err(format!("line {number}: duplicate relation"));
        }
    }
    Ok(relations)
}

fn save_file(path: &Path, relations: &BTreeSet<Relation>) -> Result<(), FriendError> {
    let text: String = relations.iter().map(Relation::line).collect();
    crate::private_file::write_private(path, text.as_bytes()).map_err(|e| file_error(path, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: u32) -> UserId {
        UserId::new(id).unwrap()
    }

    #[test]
    fn a_request_becomes_a_friendship_when_accepted() {
        let store = MemoryFriends::default();
        let (alpha, bravo) = (user(1), user(2));
        assert_eq!(store.request(alpha, bravo), Ok(RequestOutcome::Sent));
        assert_eq!(store.request(alpha, bravo), Ok(RequestOutcome::Unchanged), "asked once");
        assert_eq!(store.standing(alpha, bravo), Standing { request_sent: true, ..Default::default() });
        assert_eq!(store.standing(bravo, alpha), Standing { request_received: true, ..Default::default() });
        assert_eq!(store.accept(alpha, bravo), Ok(false), "only the asked player accepts");
        assert_eq!(store.accept(bravo, alpha), Ok(true));
        assert_eq!(store.standing(alpha, bravo), Standing { friends: true, ..Default::default() });
        assert_eq!(store.list(bravo), vec![(alpha, Standing { friends: true, ..Default::default() })]);
    }

    #[test]
    fn asking_back_is_accepting() {
        let store = MemoryFriends::default();
        store.request(user(1), user(2)).unwrap();
        assert_eq!(store.request(user(2), user(1)), Ok(RequestOutcome::BecameFriends));
        assert!(store.standing(user(1), user(2)).friends);
    }

    #[test]
    fn remove_ends_friendships_and_requests_either_way() {
        let store = MemoryFriends::default();
        store.request(user(1), user(2)).unwrap();
        assert_eq!(store.remove(user(2), user(1)), Ok(true), "declined");
        assert!(store.list(user(1)).is_empty());
        store.request(user(1), user(2)).unwrap();
        store.accept(user(2), user(1)).unwrap();
        assert_eq!(store.remove(user(1), user(2)), Ok(true), "unfriended");
        assert!(store.list(user(2)).is_empty());
        assert_eq!(store.remove(user(1), user(2)), Ok(false));
        assert_eq!(store.request(user(3), user(3)), Err(FriendError::SameUser));
    }

    #[test]
    fn a_block_ends_everything_and_stops_requests() {
        let store = MemoryFriends::default();
        store.request(user(1), user(2)).unwrap();
        store.accept(user(2), user(1)).unwrap();
        store.block(user(2), user(1)).unwrap();
        assert_eq!(store.standing(user(2), user(1)), Standing { blocked: true, ..Default::default() });
        assert_eq!(store.standing(user(1), user(2)), Standing { blocked_by: true, ..Default::default() });
        assert_eq!(store.request(user(1), user(2)), Ok(RequestOutcome::Shadowed), "the blocked player may ask");
        assert_eq!(
            store.standing(user(1), user(2)),
            Standing { request_sent: true, blocked_by: true, ..Default::default() },
            "pending on the asker's side, as an ignored request would be"
        );
        assert_eq!(
            store.standing(user(2), user(1)),
            Standing { blocked: true, ..Default::default() },
            "the blocker never sees it"
        );
        assert_eq!(store.accept(user(2), user(1)), Ok(false), "no friendship through a block");
        assert_eq!(
            store.request(user(2), user(1)),
            Ok(RequestOutcome::Unchanged),
            "the blocker cannot ask, until unblocked"
        );
        assert_eq!(store.unblock(user(2), user(1)), Ok(true));
        assert!(store.standing(user(2), user(1)).request_received, "after the block the request shows");
    }

    #[test]
    fn a_pending_request_survives_a_block_unseen() {
        let store = MemoryFriends::default();
        store.request(user(1), user(2)).unwrap();
        store.block(user(2), user(1)).unwrap();
        assert_eq!(
            store.standing(user(1), user(2)),
            Standing { request_sent: true, blocked_by: true, ..Default::default() }
        );
        assert_eq!(store.standing(user(2), user(1)), Standing { blocked: true, ..Default::default() });
    }

    #[test]
    fn lists_are_capped() {
        let store = MemoryFriends::default();
        for other in 2..2 + MAX_RELATIONS_PER_USER as u32 {
            store.request(user(1), user(other)).unwrap();
        }
        assert_eq!(store.request(user(1), user(1000)), Err(FriendError::ListFull));
        assert_eq!(store.request(user(1000), user(1)), Err(FriendError::ListFull), "the other list counts too");
        assert_eq!(
            store.request(user(2), user(1)),
            Ok(RequestOutcome::BecameFriends),
            "an existing link still changes"
        );
    }

    #[test]
    fn file_survives_a_restart_and_rejects_bad_lines() {
        let dir = std::env::temp_dir().join(format!("paradise-friends-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("friends.txt");
        let _ = fs::remove_file(&path);
        {
            let store = MemoryFriends::open(&path).unwrap();
            store.request(user(2), user(1)).unwrap();
            store.request(user(3), user(1)).unwrap();
            store.accept(user(1), user(3)).unwrap();
            store.block(user(4), user(1)).unwrap();
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "friend 1 3\nrequest 2 1\nblock 4 1\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let reopened = MemoryFriends::open(&path).unwrap();
        assert_eq!(reopened.len(), 3);
        assert!(reopened.standing(user(3), user(1)).friends);
        for bad in ["friend 1\n", "friend 1 1\n", "pal 1 2\n", "friend 1 x\n", "friend 1 2\nfriend 2 1\n"] {
            fs::write(&path, bad).unwrap();
            assert!(MemoryFriends::open(&path).is_err(), "{bad:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn concurrent_changes_from_many_threads_are_all_saved() {
        // The game's lobby connections and the website share one store: every
        // change from every thread must reach the file.
        let dir = std::env::temp_dir().join(format!("paradise-friends-concurrent-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("friends.txt");
        let _ = fs::remove_file(&path);
        let store = std::sync::Arc::new(MemoryFriends::open(&path).unwrap());
        let threads: Vec<_> = (0..8u32)
            .map(|t| {
                let store = std::sync::Arc::clone(&store);
                std::thread::spawn(move || {
                    for i in 0..10u32 {
                        store.request(user(1000 + t), user(1 + t * 10 + i)).unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let reopened = MemoryFriends::open(&path).unwrap();
        assert_eq!(reopened.len(), 80);
        let _ = fs::remove_dir_all(&dir);
    }
}
