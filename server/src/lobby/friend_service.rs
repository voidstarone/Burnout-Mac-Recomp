//! Answers the friends messages of one signed-in player and tells the other
//! players concerned (friend_messages.rs has the protocol).
//!
//! Lasting relations (friendships, requests, blocks) are in the
//! [`FriendStore`]; presence and game invites in [`FriendActivity`]. Other
//! players hear of a change through their mailbox: `+fup FLUP=1` makes their
//! game fetch the list again, `+fup PRES=` carries presence.
//!
//! The website (crate::web) changes friends lists through the same service
//! ([`FriendService::add`] and the methods after it), so a change made there
//! reaches the game at once, and both share one store. A
//! [`PresenceObserver`] hears when a player signs in to the lobby and
//! whom that may be told (Web Push notifications, crate::push).

use super::friend_activity::{FriendActivity, Presence};
use super::friend_messages::{
    codes, friend_reply, presence_bits, status_bits, FfluRequest, FriendEntry, FriendListReply, FupdRequest,
    PresencePush, FFLU, FUPD,
};
use super::mailboxes::Mailboxes;
use super::messages::FuprRequest;
use super::packet::{Packet, Tag};
use crate::accounts::{AccountName, AccountStore, UserId};
use crate::friends::{FriendError, FriendStore, RequestOutcome, Standing};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Hears when players sign in to the lobby and off again.
pub trait PresenceObserver: Send + Sync {
    /// `user` (named `name`) signed in; `audience` are the friends allowed
    /// to know (friends, with no block either way).
    fn signed_in(&self, user: UserId, name: &str, audience: &[UserId]);
    /// One of `user`'s lobby connections ended.
    fn signed_off(&self, user: UserId);
}

/// One entry of a player's friends list, as the website shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FriendView {
    pub name: String,
    /// How the player stands towards this one. `blocked_by` is always
    /// false: nobody learns that they were blocked.
    pub standing: Standing,
    /// Signed in to the lobby now (friends only).
    pub online: bool,
}

/// Friends for every lobby connection and the website.
#[derive(Clone)]
pub struct FriendService {
    accounts: Arc<dyn AccountStore>,
    store: Arc<dyn FriendStore>,
    activity: Arc<FriendActivity>,
    mailboxes: Arc<Mailboxes>,
    observer: Option<Arc<dyn PresenceObserver>>,
}

/// Why a request was refused, as the reply code says.
enum Refusal {
    UnknownPlayer,
    Invalid,
}

impl From<FriendError> for Refusal {
    fn from(error: FriendError) -> Self {
        if let FriendError::Internal(reason) = &error {
            eprintln!("{reason}");
        }
        Refusal::Invalid
    }
}

/// Friends see each other's presence unless one blocks the other.
fn sees_presence(standing: &Standing) -> bool {
    standing.friends && !standing.blocked && !standing.blocked_by
}

impl FriendService {
    pub fn new(
        accounts: Arc<dyn AccountStore>,
        store: Arc<dyn FriendStore>,
        activity: Arc<FriendActivity>,
        mailboxes: Arc<Mailboxes>,
    ) -> Self {
        Self { accounts, store, activity, mailboxes, observer: None }
    }

    /// The same service, telling `observer` about sign-ins and sign-offs.
    pub fn with_observer(mut self, observer: Arc<dyn PresenceObserver>) -> Self {
        self.observer = Some(observer);
        self
    }

    fn name_of(&self, user: UserId) -> Option<String> {
        self.accounts.find(user).map(|account| account.name.as_str().to_owned())
    }

    /// The accounts the names belong to, in order; refused as a whole if
    /// any is unknown (nothing is changed then).
    fn resolve(&self, names: &[Vec<u8>]) -> Result<Vec<UserId>, Refusal> {
        names
            .iter()
            .map(|name| {
                AccountName::parse(name)
                    .ok()
                    .and_then(|name| self.accounts.find_by_name(&name))
                    .map(|account| account.id)
                    .ok_or(Refusal::UnknownPlayer)
            })
            .collect()
    }

    /// Tells `user`'s game to fetch its list again.
    fn refresh(&self, user: UserId) {
        // Not delivered when the player is offline: they fetch the list at sign-in.
        self.mailboxes.post(user, PresencePush { refresh: true, presence: Vec::new() }.to_packet());
    }

    /// Sends `user`'s presence to everyone who sees it.
    fn announce(&self, user: UserId, presence: Presence) {
        let Some(name) = self.name_of(user) else {
            return;
        };
        let push = PresencePush {
            refresh: false,
            presence: vec![FriendEntry { name, bits: presence_bits(presence.state, presence.joinable) }],
        };
        for (other, standing) in self.store.list(user) {
            if sees_presence(&standing) {
                self.mailboxes.post(other, push.to_packet());
            }
        }
    }

    /// Sends `of`'s current presence to `to` alone.
    fn show_presence(&self, of: UserId, to: UserId) {
        let presence = self.activity.presence(of);
        if let Some(name) = self.name_of(of) {
            let entry = FriendEntry { name, bits: presence_bits(presence.state, presence.joinable) };
            self.mailboxes.post(to, PresencePush { refresh: false, presence: vec![entry] }.to_packet());
        }
    }

    /// Two players just became friends: each sees the other's presence.
    fn befriended(&self, a: UserId, b: UserId) {
        self.refresh(a);
        self.refresh(b);
        self.show_presence(a, b);
        self.show_presence(b, a);
    }

    /// `fget`: the list, then the presence of the friends in it.
    pub fn list(&self, me: UserId) -> Vec<Packet> {
        let mut entries = Vec::new();
        let mut online = Vec::new();
        for (other, standing) in self.store.list(me) {
            // Nobody learns that they were blocked: the bit is never sent,
            // and a player linked only by the other's block is left out.
            let standing = Standing { blocked_by: false, ..standing };
            if standing.is_none() {
                continue;
            }
            let Some(name) = self.name_of(other) else {
                continue;
            };
            let bits = status_bits(&standing, self.activity.invited(me, other), self.activity.invited(other, me));
            if sees_presence(&standing) {
                let presence = self.activity.presence(other);
                if presence.state != 0 {
                    online.push(FriendEntry {
                        name: name.clone(),
                        bits: presence_bits(presence.state, presence.joinable),
                    });
                }
            }
            entries.push(FriendEntry { name, bits });
        }
        let mut replies = vec![FriendListReply { entries }.to_packet()];
        if !online.is_empty() {
            replies.push(PresencePush { refresh: false, presence: online }.to_packet());
        }
        replies
    }

    /// `fupd`: add or remove players, or replace the list.
    pub fn update(&self, me: UserId, request: &FupdRequest) -> Packet {
        let outcome = match request {
            FupdRequest::Change { add, delete } => self.resolve(add).and_then(|add| Ok((add, self.resolve(delete)?))),
            FupdRequest::Set(wanted) => self.resolve(wanted).map(|wanted| self.difference(me, &wanted)),
        }
        .and_then(|(add, delete)| self.change(me, &add, &delete));
        self.answer(FUPD, me, outcome)
    }

    /// What to add and remove so that `me`'s friends and sent requests are
    /// exactly `wanted`. Requests from others are left alone.
    fn difference(&self, me: UserId, wanted: &[UserId]) -> (Vec<UserId>, Vec<UserId>) {
        let wanted: BTreeSet<UserId> = wanted.iter().copied().collect();
        let current: BTreeSet<UserId> = self
            .store
            .list(me)
            .into_iter()
            .filter(|(_, standing)| standing.friends || standing.request_sent)
            .map(|(other, _)| other)
            .collect();
        (wanted.difference(&current).copied().collect(), current.difference(&wanted).copied().collect())
    }

    fn change(&self, me: UserId, add: &[UserId], delete: &[UserId]) -> Result<(), Refusal> {
        for &other in add {
            self.request_quietly(me, other)?;
        }
        for &other in delete {
            self.remove_quietly(me, other)?;
        }
        Ok(())
    }

    /// `me` asks `other` to be friends; `other`'s game hears of it. `me`'s
    /// own game is not refreshed (the caller does that).
    fn request_quietly(&self, me: UserId, other: UserId) -> Result<RequestOutcome, FriendError> {
        let outcome = self.store.request(me, other)?;
        match outcome {
            RequestOutcome::Sent => self.refresh(other),
            RequestOutcome::BecameFriends => self.befriended(me, other),
            // The blocker is not told.
            RequestOutcome::Shadowed | RequestOutcome::Unchanged => {}
        }
        Ok(outcome)
    }

    fn remove_quietly(&self, me: UserId, other: UserId) -> Result<bool, FriendError> {
        let invites = self.activity.cancel_invites(me, other);
        let removed = self.store.remove(me, other)?;
        if removed || invites {
            self.refresh(other);
        }
        Ok(removed)
    }

    fn accept_quietly(&self, me: UserId, other: UserId) -> Result<bool, FriendError> {
        let accepted = self.store.accept(me, other)?;
        if accepted {
            self.befriended(me, other);
        }
        Ok(accepted)
    }

    fn block_quietly(&self, me: UserId, other: UserId) -> Result<(), FriendError> {
        self.activity.cancel_invites(me, other);
        self.store.block(me, other)?;
        self.refresh(other);
        Ok(())
    }

    /// `me`'s friends list for the website: friends, requests both ways and
    /// the players `me` blocked, with who of the friends is online.
    pub fn overview(&self, me: UserId) -> Vec<FriendView> {
        let mut views: Vec<FriendView> = self
            .store
            .list(me)
            .into_iter()
            .filter_map(|(other, standing)| {
                let standing = Standing { blocked_by: false, ..standing };
                if standing.is_none() {
                    return None;
                }
                let name = self.name_of(other)?;
                let online = sees_presence(&standing) && self.activity.presence(other).state != 0;
                Some(FriendView { name, standing, online })
            })
            .collect();
        views.sort_by_key(|view| view.name.to_ascii_lowercase());
        views
    }

    /// The website's "add friend": a request to `other`, or acceptance of
    /// theirs. Both players' games are refreshed.
    pub fn add(&self, me: UserId, other: UserId) -> Result<RequestOutcome, FriendError> {
        let outcome = self.request_quietly(me, other)?;
        self.refresh(me);
        Ok(outcome)
    }

    /// Accepts `other`'s request. False if there was none.
    pub fn accept(&self, me: UserId, other: UserId) -> Result<bool, FriendError> {
        let accepted = self.accept_quietly(me, other)?;
        self.refresh(me);
        Ok(accepted)
    }

    /// Ends a friendship, withdraws a request or declines one.
    pub fn remove(&self, me: UserId, other: UserId) -> Result<bool, FriendError> {
        let removed = self.remove_quietly(me, other)?;
        self.refresh(me);
        Ok(removed)
    }

    /// `me` blocks `other`: friendship, requests and invites between them end.
    pub fn block(&self, me: UserId, other: UserId) -> Result<(), FriendError> {
        self.block_quietly(me, other)?;
        self.refresh(me);
        Ok(())
    }

    /// Lifts `me`'s block on `other`. False if there was none.
    pub fn unblock(&self, me: UserId, other: UserId) -> Result<bool, FriendError> {
        let lifted = self.store.unblock(me, other)?;
        self.refresh(me);
        Ok(lifted)
    }

    /// `fflu`: accept, game invites, blocks.
    pub fn flags(&self, me: UserId, request: &FfluRequest) -> Packet {
        let outcome = (|| {
            let accept = self.resolve(&request.accept)?;
            let invite = self.resolve(&request.invite)?;
            let cancel = self.resolve(&request.cancel_invite)?;
            let block = self.resolve(&request.block)?;
            let unblock = self.resolve(&request.unblock)?;
            for other in accept {
                // Accepting a friend request tells both games; failing that,
                // an accepted game invite: the game joins by itself.
                if !self.accept_quietly(me, other)? && self.activity.invited(other, me) {
                    self.activity.cancel_invites(me, other);
                    self.refresh(other);
                }
            }
            for other in invite {
                if !self.store.standing(me, other).friends {
                    return Err(Refusal::Invalid);
                }
                if self.activity.invite(me, other) {
                    self.refresh(other);
                }
            }
            for other in cancel {
                if self.activity.cancel_invites(me, other) {
                    self.refresh(other);
                }
            }
            for other in block {
                if other == me {
                    return Err(Refusal::Invalid);
                }
                self.block_quietly(me, other)?;
            }
            for other in unblock {
                self.store.unblock(me, other)?;
            }
            Ok(())
        })();
        self.answer(FFLU, me, outcome)
    }

    /// The reply; on success `me`'s game fetches the list again so that it
    /// shows what the server made of the change.
    fn answer(&self, command: Tag, me: UserId, outcome: Result<(), Refusal>) -> Packet {
        match outcome {
            Ok(()) => {
                self.refresh(me);
                friend_reply(command, Tag::ZERO)
            }
            Err(Refusal::UnknownPlayer) => friend_reply(command, codes::MISSING),
            Err(Refusal::Invalid) => friend_reply(command, codes::INVALID),
        }
    }

    /// `fupr`: the player's presence, passed on to their friends.
    pub fn set_presence(&self, me: UserId, request: &FuprRequest) -> Packet {
        let presence = Presence { state: request.presence, joinable: request.joinable };
        if self.activity.presence(me) != presence {
            self.activity.set_presence(me, presence);
            self.announce(me, presence);
        }
        request.reply()
    }

    /// The player signed in to the lobby (picked their persona): the
    /// observer hears of it, with the friends allowed to know.
    pub fn sign_on(&self, me: UserId) {
        let Some(observer) = &self.observer else {
            return;
        };
        let Some(name) = self.name_of(me) else { return };
        let audience: Vec<UserId> = self
            .store
            .list(me)
            .into_iter()
            .filter(|(_, standing)| sees_presence(standing))
            .map(|(other, _)| other)
            .collect();
        observer.signed_in(me, &name, &audience);
    }

    /// The player's connection ended: friends see them go offline and
    /// their game invites end.
    pub fn sign_off(&self, me: UserId) {
        if let Some(observer) = &self.observer {
            observer.signed_off(me);
        }
        let was_online = self.activity.presence(me).state != 0;
        for other in self.activity.sign_off(me) {
            self.refresh(other);
        }
        if was_online {
            self.announce(me, Presence::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::MemoryAccounts;
    use crate::friends::MemoryFriends;
    use crate::lobby::friend_messages::{status, FUP};
    use crate::lobby::mailboxes::Mailbox;
    use crate::lobby::messages::FGET;
    use crate::lobby::password;
    use crate::random::FixedEntropy;

    struct World {
        service: FriendService,
        mailboxes: Arc<Mailboxes>,
        ids: Vec<UserId>,
    }

    fn world(names: &[&str]) -> World {
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        let key = [1u8; 16];
        let password = password::decode(&key, &password::encode(&key, b"pw", b"p").unwrap()).unwrap();
        let ids = names
            .iter()
            .map(|name| accounts.create(&AccountName::parse(name.as_bytes()).unwrap(), &password).unwrap())
            .collect();
        let mailboxes = Arc::new(Mailboxes::default());
        let service = FriendService::new(
            accounts,
            Arc::new(MemoryFriends::default()),
            Arc::new(FriendActivity::default()),
            mailboxes.clone(),
        );
        World { service, mailboxes, ids }
    }

    fn change(add: &[&str], delete: &[&str]) -> FupdRequest {
        let list = |names: &[&str]| names.iter().map(|n| n.as_bytes().to_vec()).collect();
        FupdRequest::Change { add: list(add), delete: list(delete) }
    }

    fn flags(field: fn(&mut FfluRequest) -> &mut Vec<Vec<u8>>, name: &str) -> FfluRequest {
        let mut request = FfluRequest::default();
        field(&mut request).push(name.as_bytes().to_vec());
        request
    }

    fn list_body(world: &World, user: UserId) -> String {
        let replies = world.service.list(user);
        assert_eq!(replies[0].command, FGET);
        String::from_utf8(replies[0].body.clone()).unwrap()
    }

    fn bodies(mailbox: &Mailbox) -> Vec<String> {
        mailbox
            .take()
            .into_iter()
            .inspect(|p| assert_eq!(p.command, FUP))
            .map(|p| String::from_utf8(p.body).unwrap())
            .collect()
    }

    #[test]
    fn request_accept_and_presence() {
        let world = world(&["Alpha", "Bravo"]);
        let (alpha, bravo) = (world.ids[0], world.ids[1]);
        let alpha_box = world.mailboxes.open(alpha);
        let bravo_box = world.mailboxes.open(bravo);

        assert_eq!(world.service.update(alpha, &change(&["bravo"], &[])).code, Tag::ZERO);
        assert_eq!(bodies(&bravo_box), vec!["FLUP=1\nPRES=\n\0"], "the asked player's game fetches its list");
        assert_eq!(bodies(&alpha_box), vec!["FLUP=1\nPRES=\n\0"], "and so does the asker's");
        assert_eq!(list_body(&world, alpha), format!("F=Bravo,{}\n\0", status::REQUEST_SENT));
        assert_eq!(list_body(&world, bravo), format!("F=Alpha,{}\n\0", status::REQUEST_RECEIVED));

        world.service.set_presence(alpha, &FuprRequest { presence: 1, joinable: true });
        assert!(bodies(&bravo_box).is_empty(), "no presence before the request is accepted");

        assert_eq!(world.service.flags(bravo, &flags(|r| &mut r.accept, "Alpha")).code, Tag::ZERO);
        assert_eq!(list_body(&world, alpha), "F=Bravo,0\n\0");
        let told = bodies(&bravo_box);
        assert!(told.contains(&"FLUP=0\nPRES=Alpha,9\n\0".to_string()), "{told:?}");
        assert!(
            world.service.list(bravo).iter().any(|p| p.body == b"FLUP=0\nPRES=Alpha,9\n\0"),
            "online friends follow the list"
        );

        alpha_box.take();
        world.service.set_presence(bravo, &FuprRequest { presence: 1, joinable: false });
        assert_eq!(bodies(&alpha_box), vec!["FLUP=0\nPRES=Bravo,1\n\0"]);
        world.service.sign_off(bravo);
        assert_eq!(bodies(&alpha_box), vec!["FLUP=0\nPRES=Bravo,0\n\0"], "offline on sign-off");
    }

    #[test]
    fn unknown_names_change_nothing() {
        let world = world(&["Alpha", "Bravo"]);
        let alpha = world.ids[0];
        assert_eq!(world.service.update(alpha, &change(&["Bravo", "Nobody"], &[])).code, codes::MISSING);
        assert_eq!(world.service.update(alpha, &change(&["two words"], &[])).code, codes::MISSING);
        assert_eq!(list_body(&world, alpha), "F=\n\0");
        assert_eq!(world.service.update(alpha, &change(&["Alpha"], &[])).code, codes::INVALID, "oneself");
    }

    #[test]
    fn set_replaces_friends_and_requests_only() {
        let world = world(&["Alpha", "Bravo", "Charlie", "Delta"]);
        let [alpha, bravo, charlie, delta] = world.ids[..] else { panic!() };
        world.service.update(alpha, &change(&["Bravo"], &[]));
        world.service.update(delta, &change(&["Alpha"], &[]));
        let set = FupdRequest::Set(vec![b"Charlie".to_vec()]);
        assert_eq!(world.service.update(alpha, &set).code, Tag::ZERO);
        assert_eq!(
            list_body(&world, alpha),
            format!("F=Charlie,{},Delta,{}\n\0", status::REQUEST_SENT, status::REQUEST_RECEIVED)
        );
        assert_eq!(list_body(&world, bravo), "F=\n\0");
        let _ = charlie;
    }

    #[test]
    fn game_invites_and_blocks() {
        let world = world(&["Alpha", "Bravo"]);
        let (alpha, bravo) = (world.ids[0], world.ids[1]);
        assert_eq!(world.service.flags(alpha, &flags(|r| &mut r.invite, "Bravo")).code, codes::INVALID, "friends only");
        world.service.update(alpha, &change(&["Bravo"], &[]));
        world.service.flags(bravo, &flags(|r| &mut r.accept, "Alpha"));
        assert_eq!(world.service.flags(alpha, &flags(|r| &mut r.invite, "Bravo")).code, Tag::ZERO);
        assert_eq!(list_body(&world, alpha), format!("F=Bravo,{}\n\0", status::INVITE_SENT));
        assert_eq!(list_body(&world, bravo), format!("F=Alpha,{}\n\0", status::INVITE_RECEIVED));
        world.service.flags(bravo, &flags(|r| &mut r.cancel_invite, "Alpha"));
        assert_eq!(list_body(&world, bravo), "F=Alpha,0\n\0", "declined");

        world.service.set_presence(alpha, &FuprRequest { presence: 1, joinable: false });
        assert_eq!(world.service.flags(bravo, &flags(|r| &mut r.block, "Alpha")).code, Tag::ZERO);
        assert_eq!(list_body(&world, bravo), format!("F=Alpha,{}\n\0", status::BLOCKED));
        assert_eq!(list_body(&world, alpha), "F=\n\0", "the blocked player is not told");
        assert_eq!(world.service.list(bravo).len(), 1, "no presence of a blocked player");
        assert_eq!(world.service.update(alpha, &change(&["Bravo"], &[])).code, Tag::ZERO);
        assert_eq!(
            list_body(&world, bravo),
            format!("F=Alpha,{}\n\0", status::BLOCKED),
            "requests from the blocked player stay hidden"
        );
        assert_eq!(
            list_body(&world, alpha),
            format!("F=Bravo,{}\n\0", status::REQUEST_SENT),
            "the asker sees a pending request and no BLOCKED_BY bit"
        );
        world.service.flags(bravo, &flags(|r| &mut r.unblock, "Alpha"));
        assert_eq!(
            list_body(&world, bravo),
            format!("F=Alpha,{}\n\0", status::REQUEST_RECEIVED),
            "it shows once unblocked"
        );
    }

    /// Records what the observer was told.
    #[derive(Default)]
    struct Recorder(std::sync::Mutex<Vec<String>>);

    impl PresenceObserver for Recorder {
        fn signed_in(&self, user: UserId, name: &str, audience: &[UserId]) {
            let audience: Vec<String> = audience.iter().map(|id| id.to_string()).collect();
            self.0.lock().unwrap().push(format!("in {user} {name} [{}]", audience.join(",")));
        }

        fn signed_off(&self, user: UserId) {
            self.0.lock().unwrap().push(format!("off {user}"));
        }
    }

    #[test]
    fn sign_on_tells_the_observer_whom_it_may_notify() {
        let mut world = world(&["Alpha", "Bravo", "Charlie", "Delta"]);
        let recorder = Arc::new(Recorder::default());
        world.service = world.service.clone().with_observer(recorder.clone());
        let [alpha, bravo, charlie, delta] = world.ids[..] else { panic!() };
        world.service.add(alpha, bravo).unwrap();
        world.service.accept(bravo, alpha).unwrap();
        world.service.add(alpha, charlie).unwrap();
        world.service.accept(charlie, alpha).unwrap();
        world.service.add(alpha, delta).unwrap();
        world.service.block(charlie, alpha).unwrap();
        world.service.sign_on(alpha);
        world.service.sign_off(alpha);
        assert_eq!(
            *recorder.0.lock().unwrap(),
            vec![format!("in {alpha} Alpha [{bravo}]"), format!("off {alpha}")],
            "friends only, never someone who blocked the player or a pending request"
        );
    }

    #[test]
    fn website_changes_reach_both_games_and_hide_blocks() {
        let world = world(&["Alpha", "Bravo"]);
        let (alpha, bravo) = (world.ids[0], world.ids[1]);
        let alpha_box = world.mailboxes.open(alpha);
        let bravo_box = world.mailboxes.open(bravo);
        assert_eq!(world.service.add(alpha, bravo), Ok(RequestOutcome::Sent));
        assert_eq!(bodies(&alpha_box), vec!["FLUP=1\nPRES=\n\0"]);
        assert_eq!(bodies(&bravo_box), vec!["FLUP=1\nPRES=\n\0"]);
        let view = world.service.overview(bravo);
        assert_eq!(view.len(), 1);
        assert!(view[0].standing.request_received && view[0].name == "Alpha");
        assert_eq!(world.service.accept(bravo, alpha), Ok(true));
        world.service.set_presence(alpha, &FuprRequest { presence: 1, joinable: false });
        assert!(world.service.overview(bravo)[0].online);
        world.service.block(bravo, alpha).unwrap();
        assert!(world.service.overview(alpha).is_empty(), "the blocked player is not told");
        assert!(world.service.overview(bravo)[0].standing.blocked);
        assert_eq!(world.service.unblock(bravo, alpha), Ok(true));
        assert!(world.service.overview(bravo).is_empty());
    }
}
