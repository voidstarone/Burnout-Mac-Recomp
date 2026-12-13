//! The lobby server proper: the connection the game opens to the address
//! `@dir` gave it.
//!
//! Observed client order: `addr`, `skey`, `news NAME=client.cfg`, all sent
//! without waiting. The game reports the lobby as connected once the `news`
//! reply arrives (0x0087C290) and sends `sele` to choose the lobby updates it
//! wants. Then `acct` creates an account and `auth` logs in. Commands the
//! session does not know yet are rejected, which closes the connection.
//!
//! The connection is plaintext on purpose: the game switches its RC4 stream
//! cipher on only when the server answers `@tic` with a key (0x0087C668), and
//! this server never does. Outside local test mode the whole connection is
//! carried inside the runtime's TLS 1.3 tunnel (docs/ONLINE-SECURITY.md, rule 3).

use super::connection::{Rejection, Responder};
use super::fields::FieldLimits;
use super::friend_messages::{FfluRequest, FupdRequest, FFLU, FUPD};
use super::friend_service::FriendService;
use super::game_messages::{
    codes, game_reply, GamePush, GdelRequest, GpscRequest, GqwkRequest, GseaCancel, GsetKick, GsetRequest,
    GsetSettings, ServerSeat, GDEL, GLEA, GPSC, GQWK, GSEA, GSET,
};
use super::mailboxes::{Mailbox, Mailboxes};
use super::messages::{
    keepalive_ping, ussv_reply, AcctReply, AcctRequest, AddrRequest, AuthReply, AuthRequest, BuddyTarget,
    ClientConfigReply, Credentials, FgetRequest, FuprRequest, HchkRequest, NewsItemReply, NewsRequest, PersReply,
    PersRequest, PingReply, RentRequest, SeleReply, SeleRequest, SkeyReply, SkeyRequest, SlstReply, SlstRequest,
    StatsRequest, UserSettings, UsldReply, UsldRequest, UssvRequest, WhoPush, ACCT, ADDR, AUTH, FGET, FUPR, HCHK, NEWS,
    PERS, PING, RENT, SELE, SERVER_SKEY_LEN, SKEY, SLST, USLD, USSV,
};
use super::packet::Packet;
use super::password;
use crate::accounts::{AccountError, AccountName, AccountStore, CompanionSlot, VerifiedAccount};
use crate::clock::WallClock;
use crate::games::{GameDirectory, GameError, GameView, Player};
use crate::login_tokens::{LoginToken, LoginTokenStore};
use crate::news::NewsLink;
use crate::random::Entropy;
use crate::relay::{virtual_address, Relay, Ticket};
use crate::settings::UserSettingsStore;
use crate::login_guard::{loggable_name, LoginGuard};
use std::net::IpAddr;
use std::sync::Arc;

/// What the session has seen so far. Each handshake request is accepted once.
#[derive(Clone, Copy, Debug, Default)]
struct Handshake {
    addr: bool,
    skey: bool,
    news: bool,
}

/// Most sign-up attempts on one connection (a taken name can be retried).
const MAX_ACCT_ATTEMPTS: u32 = 5;
/// Most login attempts on one connection; the throttle limits them across connections.
const MAX_AUTH_ATTEMPTS: u32 = 5;

/// What every lobby connection shares.
#[derive(Clone)]
pub struct LobbyServices {
    pub accounts: Arc<dyn AccountStore>,
    pub logins: Arc<LoginGuard>,
    /// New accounts per address and in total (rule 11).
    pub signups: Arc<crate::signups::SignupLimit>,
    /// "Remember me" tokens, issued with every login (rule 7).
    pub login_tokens: Arc<dyn LoginTokenStore>,
    /// Calendar time, for token expiry.
    pub wall_clock: Arc<dyn WallClock>,
    /// Sent in news item 8.
    pub buddy: BuddyTarget,
    /// Where the news page is, sent in news item 8; `None` sends no news.
    pub news: Option<NewsLink>,
    /// Friends lists, presence and game invites.
    pub friends: FriendService,
    pub settings: Arc<dyn UserSettingsStore>,
    pub games: Arc<GameDirectory>,
    pub mailboxes: Arc<Mailboxes>,
    pub relay: Arc<Relay>,
    /// The server's own participant in every game.
    pub server_seat: ServerSeat,
}

/// Responder for one lobby connection.
pub struct LobbySession<E: Entropy> {
    entropy: E,
    limits: FieldLimits,
    services: LobbyServices,
    peer: IpAddr,
    handshake: Handshake,
    /// The key sent in `skey`; the game encodes passwords with it.
    server_key: Option<[u8; SERVER_SKEY_LEN]>,
    acct_attempts: u32,
    auth_attempts: u32,
    /// The account this connection logged in to. Bound to this connection only (rule 7).
    logged_in: Option<VerifiedAccount>,
    /// The persona picked with `pers`.
    persona: Option<String>,
    /// Where other sessions post pushes for this player; opened with `pers`.
    mailbox: Option<Mailbox>,
    /// This connection's relay ticket; revoked when the connection ends.
    relay_ticket: Option<Ticket>,
}

impl<E: Entropy> LobbySession<E> {
    pub fn new(entropy: E, limits: FieldLimits, services: LobbyServices, peer: IpAddr) -> Self {
        Self {
            entropy,
            limits,
            services,
            peer,
            handshake: Handshake::default(),
            server_key: None,
            acct_attempts: 0,
            auth_attempts: 0,
            logged_in: None,
            persona: None,
            mailbox: None,
            relay_ticket: None,
        }
    }

    /// The account logged in on this connection, if any.
    pub fn account(&self) -> Option<&AccountName> {
        self.logged_in.as_ref().map(|account| &account.name)
    }

    /// The persona picked on this connection, if any.
    pub fn persona(&self) -> Option<&str> {
        self.persona.as_deref()
    }

    /// `pers`: the only persona an account has is its own name. The reply is
    /// followed by the user's own `+who` record.
    fn pick_persona(&mut self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        let account = self.logged_in.as_ref().ok_or_else(|| reject(&"not logged in"))?;
        if self.persona.is_some() {
            return Err(reject(&"persona already picked"));
        }
        let request = PersRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
        if !request.persona.eq_ignore_ascii_case(account.name.as_str().as_bytes()) {
            return Err(reject(&"not one of the account's personas"));
        }
        let mut lobby_key = [0u8; 16];
        self.entropy.fill(&mut lobby_key).map_err(|e| reject(&e))?;
        let mut relay_ticket = [0u8; 16];
        self.entropy.fill(&mut relay_ticket).map_err(|e| reject(&e))?;
        let persona = account.name.as_str().to_owned();
        let who = WhoPush { user_id: account.id.get(), persona: persona.clone(), game: None };
        self.persona = Some(persona.clone());
        self.mailbox = Some(self.services.mailboxes.open(account.id));
        self.services.relay.issue(Ticket(relay_ticket), account.id);
        self.relay_ticket = Some(Ticket(relay_ticket));
        // Signed in: friends may be notified (sign_off in Drop pairs with it).
        self.services.friends.sign_on(account.id);
        let last_sign_in = self.last_sign_in();
        Ok(vec![PersReply { persona, last_sign_in, lobby_key, relay_ticket }.to_packet(), who.to_packet()])
    }

    /// `LAST` for the `pers` reply. Previous sign-ins are not stored; any
    /// value but 1 keeps the game's first-sign-in popup away. The news's own
    /// date keeps the news new (`NEWS_DATE >= LAST`), as it was without `LAST`.
    fn last_sign_in(&self) -> u64 {
        self.services.news.as_ref().map_or_else(|| self.services.wall_clock.unix_seconds(), NewsLink::date)
    }

    fn log_in(&mut self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        if self.logged_in.is_some() {
            return Err(reject(&"already logged in"));
        }
        self.auth_attempts += 1;
        if self.auth_attempts > MAX_AUTH_ATTEMPTS {
            return Err(reject(&"too many login attempts"));
        }
        let request = AuthRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
        let verified = match request.credentials {
            Credentials::Password { name, encoded_password } => self.check_password(&name, &encoded_password),
            Credentials::Token(token) => self.check_token(&token),
            Credentials::Companion { owner_token, slot, name } => self.check_companion(&owner_token, slot, name.as_ref()),
        };
        let Some(account) = verified else {
            return Ok(vec![AuthReply::Refused.to_packet()]);
        };
        let address = match self.peer {
            IpAddr::V4(v4) => Some(v4),
            IpAddr::V6(v6) => v6.to_ipv4_mapped(),
        };
        // A fresh token with every login: the game saves it only when the
        // player ticked "remember me". Without one the login still stands.
        let token = match self.services.login_tokens.issue(account.id, self.services.wall_clock.unix_seconds()) {
            Ok(token) => Some(token),
            Err(e) => {
                eprintln!("{e}");
                None
            }
        };
        let personas = vec![account.name.as_str().to_owned()];
        let reply = AuthReply::LoggedIn { name: account.name.as_str().to_owned(), address, personas, token };
        self.logged_in = Some(account);
        Ok(vec![reply.to_packet()])
    }

    /// The account when name and password match, throttled per account and
    /// per address (rule 6).
    fn loggable<'a>(&self, name: &'a AccountName) -> &'a str {
        loggable_name(self.services.accounts.as_ref(), name)
    }

    fn check_password(&self, name: &[u8], encoded_password: &[u8]) -> Option<VerifiedAccount> {
        let key = self.server_key.expect("handshake done, so skey was answered");
        let Ok(name) = AccountName::parse(name) else {
            self.services.logins.address_failed(self.peer);
            return None;
        };
        if !self.services.logins.allowed(&name, self.peer) {
            eprintln!("security: login refused, throttled: {} from {}", self.loggable(&name), self.peer);
            return None;
        }
        let verified = password::decode(&key, encoded_password)
            .ok()
            .and_then(|password| self.services.accounts.verify(&name, &password));
        match verified {
            Some(account) => {
                self.services.logins.succeeded(&name, self.peer);
                Some(account)
            }
            None => {
                eprintln!("security: login failed: {} from {}", self.loggable(&name), self.peer);
                self.services.logins.failed(&name, self.peer);
                None
            }
        }
    }

    /// The account a saved login token belongs to. The token is used up
    /// either way; failures count against the address like a wrong password.
    fn check_token(&self, token: &LoginToken) -> Option<VerifiedAccount> {
        if !self.services.logins.address_allowed(self.peer) {
            eprintln!("security: token login refused, throttled: {}", self.peer);
            return None;
        }
        let account = self
            .services
            .login_tokens
            .redeem(token, self.services.wall_clock.unix_seconds())
            .and_then(|id| self.services.accounts.find(id));
        if account.is_none() {
            eprintln!("security: token login failed from {}", self.peer);
            self.services.logins.address_failed(self.peer);
        }
        account
    }

    /// The owner's companion account for `slot` (named `name` when that is
    /// free), when `owner_token` is a valid login token of the owner. The
    /// owner's token stays usable; failures count against the address like a
    /// wrong password.
    fn check_companion(&self, owner_token: &LoginToken, slot: CompanionSlot, name: Option<&AccountName>) -> Option<VerifiedAccount> {
        if !self.services.logins.address_allowed(self.peer) {
            eprintln!("security: companion login refused, throttled: {}", self.peer);
            return None;
        }
        let owner = self.services.login_tokens.owner(owner_token, self.services.wall_clock.unix_seconds());
        let account = match owner.map(|owner| self.services.accounts.companion(owner, slot, name)) {
            Some(Ok(account)) => Some(account),
            Some(Err(e)) => {
                eprintln!("companion login for player {}: {e}", slot.get());
                None
            }
            None => None,
        };
        if account.is_none() {
            eprintln!("security: companion login failed from {}", self.peer);
            self.services.logins.address_failed(self.peer);
        }
        account
    }

    fn create_account(&mut self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        self.acct_attempts += 1;
        if self.acct_attempts > MAX_ACCT_ATTEMPTS {
            return Err(reject(&"too many sign-up attempts"));
        }
        let request = AcctRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
        let key = self.server_key.expect("handshake done, so skey was answered");
        let reply = match (AccountName::parse(&request.name), password::decode(&key, &request.encoded_password)) {
            (_, Err(_)) => AcctReply::BadPassword,
            (Err(_), _) => AcctReply::BadName,
            (Ok(name), Ok(password)) => {
                let Some(slot) = self.services.signups.reserve(self.peer) else {
                    eprintln!("security: sign-up refused, limit reached: {}", self.peer);
                    return Err(reject(&"sign-up limit reached"));
                };
                match self.services.accounts.create(&name, &password) {
                    Ok(_) => {
                        slot.keep();
                    self.services.logins.succeeded(&name, self.peer);
                        AcctReply::Created { name: name.as_str().to_owned() }
                    }
                    Err(AccountError::NameTaken) => AcctReply::NameTaken,
                    Err(error @ (AccountError::Internal(_) | AccountError::NotAnOwner)) => return Err(reject(&error)),
                }
            }
        };
        Ok(vec![reply.to_packet()])
    }

    /// The logged-in user with a persona, as a game participant.
    fn as_player(&self, params: Vec<u8>, flags: u32) -> Option<Player> {
        let account = self.logged_in.as_ref()?;
        let persona = self.persona.clone()?;
        // Other players see only the virtual address; their traffic goes
        // through the relay (rule 5).
        let address = virtual_address(account.id);
        Some(Player {
            user_id: account.id,
            persona,
            address,
            local_address: address,
            params,
            flags,
        })
    }

    /// Answers a game request: the reply, then on success the game record.
    fn game_outcome(&self, command: super::packet::Tag, outcome: Result<crate::games::GameView, GameError>) -> Vec<Packet> {
        match outcome {
            Ok(game) => {
                let me = self.logged_in.as_ref().expect("a player is logged in");
                let who = WhoPush { user_id: me.id.get(), persona: me.name.as_str().to_owned(), game: Some(game.id.get()) };
                self.tell_others(&game, me.id);
                vec![
                    game_reply(command, super::packet::Tag::ZERO),
                    who.to_packet(),
                    GamePush { game: &game, server: &self.services.server_seat }.to_packet(),
                ]
            }
            Err(error) => {
                let code = match error {
                    GameError::NotFound => codes::NOT_FOUND,
                    GameError::AlreadyInGame => codes::IN_GAME,
                    GameError::BadSettings | GameError::NotHost => codes::INVALID,
                };
                vec![game_reply(command, code)]
            }
        }
    }

    /// Sends the game as it is now to every player in it except `me`.
    fn tell_others(&self, game: &GameView, me: crate::accounts::UserId) {
        let push = GamePush { game, server: &self.services.server_seat }.to_packet();
        for player in game.players.iter().filter(|p| p.user_id != me) {
            if !self.services.mailboxes.post(player.user_id, push.clone()) {
                eprintln!("game {}: update for user {} not delivered", game.id, player.user_id);
            }
        }
    }

    /// Takes `user` out of their game, telling the players who stay.
    fn leave_game(&self, user: crate::accounts::UserId) {
        if let Some(game) = self.services.games.leave(user) {
            self.tell_others(&game, user);
        }
    }

    /// `gdel`/`glea`: leave the current game; the players who stay are told.
    fn leave(&self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        GdelRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
        let account = self.logged_in.as_ref().ok_or_else(|| reject(&"not logged in"))?;
        self.leave_game(account.id);
        // The game counts itself out only when its own record names no game
        // (`+who` without `G`); the reply alone leaves it waiting.
        let out = WhoPush { user_id: account.id.get(), persona: account.name.as_str().to_owned(), game: None };
        Ok(vec![game_reply(packet.command, super::packet::Tag::ZERO), out.to_packet()])
    }

    /// `gset`: the session host changes the game, either kicking a player
    /// (`KICK=`) or replacing its settings. Anything refused is answered
    /// `invp`, not with a closed connection: closing it would throw the host
    /// out of their own game.
    fn game_set(&self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        let account = self.logged_in.as_ref().ok_or_else(|| reject(&"not logged in"))?;
        let outcome = match GsetRequest::parse(packet, &self.limits) {
            Ok(GsetRequest::Kick(kick)) => self.kick(account.id, kick),
            Ok(GsetRequest::Settings(change)) => self.change_settings(account.id, change),
            Err(e) => Err(e.to_string()),
        };
        Ok(vec![match outcome {
            Ok(()) => game_reply(GSET, super::packet::Tag::ZERO),
            Err(why) => {
                eprintln!("gset from user {} refused: {why}", account.id);
                game_reply(GSET, codes::INVALID)
            }
        }])
    }

    /// The settings form of `gset`: everyone in the game, the host
    /// included, gets the changed game.
    fn change_settings(&self, host: crate::accounts::UserId, change: GsetSettings) -> Result<(), String> {
        let game = self.services.games.game_of(host).ok_or("not in a game")?;
        if game.id.get() != change.game_id {
            return Err(format!("not in game {}", change.game_id));
        }
        let game = self.services.games.change_settings(host, game.id, change.settings).map_err(|e| e.to_string())?;
        eprintln!("game {}: user {} changed the settings", game.id, host);
        let push = GamePush { game: &game, server: &self.services.server_seat }.to_packet();
        for player in &game.players {
            if !self.services.mailboxes.post(player.user_id, push.clone()) {
                eprintln!("game {}: update for user {} not delivered", game.id, player.user_id);
            }
        }
        Ok(())
    }

    /// `gset KICK=<persona>`: the session host removes a player. The others
    /// get the game without them; the kicked player gets a `+who` with no
    /// game.
    fn kick(&self, host: crate::accounts::UserId, kick: GsetKick) -> Result<(), String> {
        let Some(game) = self.services.games.game_of(host) else { return Err("not in a game".into()) };
        if game.session_host().user_id != host {
            return Err("not the session host".into());
        }
        let Some(target) = game.players.iter().find(|p| p.persona.as_bytes() == kick.persona.as_slice()) else {
            return Err("no such player in the game".into());
        };
        if target.user_id == host {
            return Err("cannot kick oneself".into());
        }
        eprintln!("game {}: user {} kicked user {} (reason {})", game.id, host, target.user_id, kick.reason);
        let left = WhoPush { user_id: target.user_id.get(), persona: target.persona.clone(), game: None };
        if !self.services.mailboxes.post(target.user_id, left.to_packet()) {
            eprintln!("game {}: kick notice for user {} not delivered", game.id, target.user_id);
        }
        self.leave_game(target.user_id);
        Ok(())
    }

    /// `gqwk`: join an open game, or `nfnd` so the game creates one.
    fn quick_match(&self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        let request = GqwkRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
        let player = self.as_player(request.user_params, request.user_flags).ok_or_else(|| reject(&"no persona picked"))?;
        if request.force_leave {
            self.leave_game(player.user_id);
        }
        Ok(self.game_outcome(GQWK, self.services.games.quick_join(player)))
    }

    /// `gpsc`: create a game with this player as its session host.
    fn create_game(&self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        let request = GpscRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
        let player = self.as_player(request.user_params, request.user_flags).ok_or_else(|| reject(&"no persona picked"))?;
        // FORCE_LEAVE=1 is always sent: leave a previous game first.
        self.leave_game(player.user_id);
        Ok(self.game_outcome(GPSC, self.services.games.create(player, request.settings)))
    }

    /// The friends requests: `fget`, `fupd`, `fflu`, `fupr`.
    fn friends(&self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        let me = match (&self.logged_in, &self.persona) {
            (Some(account), Some(_)) => account.id,
            _ => return Err(reject(&"no persona picked")),
        };
        let friends = &self.services.friends;
        Ok(match packet.command {
            FGET => {
                FgetRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
                friends.list(me)
            }
            FUPD => vec![friends.update(me, &FupdRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?)],
            FFLU => vec![friends.flags(me, &FfluRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?)],
            _ => vec![friends.set_presence(me, &FuprRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?)],
        })
    }

    /// `usld`: the logged-in user's settings, empty if never saved.
    fn load_settings(&self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        let account = self.logged_in.as_ref().ok_or_else(|| reject(&"not logged in"))?;
        UsldRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
        let settings = match self.services.settings.load(account.id) {
            // Stored bodies were checked when saved; check again in case the limits changed.
            Some(body) => UserSettings::parse(&body, &self.limits).unwrap_or_else(|_| UserSettings::empty()),
            None => UserSettings::empty(),
        };
        Ok(vec![UsldReply { settings }.to_packet()])
    }

    /// `ussv`: stores the logged-in user's settings.
    fn save_settings(&self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        let account = self.logged_in.as_ref().ok_or_else(|| reject(&"not logged in"))?;
        let request = UssvRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
        self.services.settings.save(account.id, request.settings.as_bytes().to_vec());
        Ok(vec![ussv_reply()])
    }

    /// True once `addr`, `skey` and `news` have all been answered.
    pub fn handshake_done(&self) -> bool {
        self.handshake.addr && self.handshake.skey && self.handshake.news
    }

    /// Marks a handshake step as seen; a repeat is rejected.
    fn once(seen: &mut bool, packet: &Packet) -> Result<(), Rejection> {
        if std::mem::replace(seen, true) {
            Err(Rejection::new(packet.command, "repeated"))
        } else {
            Ok(())
        }
    }
}

impl<E: Entropy> Responder for LobbySession<E> {
    fn respond(&mut self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        match packet.command {
            ADDR => {
                // The reported address is checked but not used: players
                // see each other's virtual addresses only (rule 5).
                AddrRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
                Self::once(&mut self.handshake.addr, packet)?;
                Ok(Vec::new())
            }
            SKEY => {
                SkeyRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
                Self::once(&mut self.handshake.skey, packet)?;
                let mut key = [0u8; SERVER_SKEY_LEN];
                self.entropy.fill(&mut key).map_err(|e| reject(&e))?;
                self.server_key = Some(key);
                Ok(vec![SkeyReply { key }.to_packet()])
            }
            NEWS => match NewsRequest::parse(packet, &self.limits).map_err(|e| reject(&e))? {
                NewsRequest::ClientConfig => {
                    Self::once(&mut self.handshake.news, packet)?;
                    Ok(vec![ClientConfigReply::default().to_packet()])
                }
                NewsRequest::Item(item) => {
                    Ok(vec![NewsItemReply { item, buddy: self.services.buddy, news: self.services.news.as_ref() }
                        .to_packet()])
                }
            },
            SELE if !self.handshake_done() => Err(reject(&"before the handshake")),
            SELE => {
                let accepted = SeleRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
                Ok(vec![SeleReply { accepted }.to_packet()])
            }
            ACCT if !self.handshake_done() => Err(reject(&"before the handshake")),
            ACCT => self.create_account(packet),
            AUTH if !self.handshake_done() => Err(reject(&"before the handshake")),
            AUTH => self.log_in(packet),
            PERS => self.pick_persona(packet),
            FGET | FUPD | FFLU | FUPR => self.friends(packet),
            SLST if self.logged_in.is_none() => Err(reject(&"not logged in")),
            SLST => {
                SlstRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
                Ok(vec![SlstReply::default().to_packet()])
            }
            RENT if self.logged_in.is_none() => Err(reject(&"not logged in")),
            RENT => Ok(vec![RentRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?.reply()]),
            PING => {
                PingReply::parse(packet, &self.limits).map_err(|e| reject(&e))?;
                Ok(Vec::new())
            }
            HCHK if self.logged_in.is_none() => Err(reject(&"not logged in")),
            HCHK => Ok(vec![HchkRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?.reply()]),
            command if StatsRequest::COMMANDS.contains(&command) => {
                if self.logged_in.is_none() {
                    return Err(reject(&"not logged in"));
                }
                Ok(vec![StatsRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?.reply()])
            }
            GQWK => self.quick_match(packet),
            GPSC => self.create_game(packet),
            GDEL | GLEA => self.leave(packet),
            GSEA if self.persona.is_none() => Err(reject(&"no persona picked")),
            GSEA => {
                GseaCancel::parse(packet, &self.limits).map_err(|e| reject(&e))?;
                Ok(vec![game_reply(GSEA, super::packet::Tag::ZERO)])
            }
            GSET => self.game_set(packet),
            USLD => self.load_settings(packet),
            USSV => self.save_settings(packet),
            _ => Err(reject(&"unknown command")),
        }
    }

    fn pushes(&mut self) -> Vec<Packet> {
        self.mailbox.as_ref().map(Mailbox::take).unwrap_or_default()
    }

    /// `~png` once the handshake is done; the game answers it.
    fn keepalive(&self) -> Option<Packet> {
        self.handshake_done().then(keepalive_ping)
    }
}

impl<E: Entropy> Drop for LobbySession<E> {
    /// A player whose connection ends leaves their game.
    fn drop(&mut self) {
        if let Some(account) = &self.logged_in {
            self.leave_game(account.id);
            if self.persona.is_some() {
                self.services.friends.sign_off(account.id);
            }
        }
        if let Some(mailbox) = &self.mailbox {
            self.services.mailboxes.close(mailbox);
        }
        if let Some(ticket) = self.relay_ticket {
            self.services.relay.revoke(ticket);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::MemoryAccounts;
    use crate::lobby::game_messages::{GLEA, GSET, MGM};
    use crate::lobby::messages::{ACCT, WHO};
    use crate::lobby::packet::Tag;
    use crate::random::FixedEntropy;
    use crate::throttle::{SystemClock, ThrottlePolicy};

    fn services(accounts: Arc<dyn AccountStore>) -> LobbyServices {
        let games = Arc::new(GameDirectory::default());
        let logins = LoginGuard::standard(SystemClock);
        let mailboxes = Arc::new(Mailboxes::default());
        let friends = FriendService::new(
            accounts.clone(),
            Arc::new(crate::friends::MemoryFriends::default()),
            Arc::new(crate::lobby::friend_activity::FriendActivity::default()),
            mailboxes.clone(),
        );
        LobbyServices {
            accounts,
            news: Some(NewsLink::new(std::net::Ipv4Addr::LOCALHOST, 17552, 1_800_000_000)),
            friends,
            logins: Arc::new(logins),
            signups: Arc::new(crate::signups::SignupLimit::new(Default::default(), SystemClock)),
            login_tokens: Arc::new(crate::login_tokens::MemoryLoginTokens::new(FixedEntropy(0x5c))),
            wall_clock: Arc::new(FixedWallClock),
            buddy: BuddyTarget { address: std::net::Ipv4Addr::LOCALHOST, port: 13505 },
            settings: Arc::new(crate::settings::MemorySettings::default()),
            relay: Arc::new(Relay::new(games.clone(), Default::default())),
            games,
            mailboxes,
            server_seat: ServerSeat { user_id: 0x7fff_0000, address: std::net::Ipv4Addr::LOCALHOST },
        }
    }

    fn session() -> LobbySession<FixedEntropy> {
        let accounts = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        LobbySession::new(FixedEntropy(0xaa), FieldLimits::default(), services(accounts), PEER)
    }

    const PEER: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    struct FixedWallClock;

    impl WallClock for FixedWallClock {
        fn unix_seconds(&self) -> u64 {
            1_800_000_000
        }
    }

    fn handshaken(accounts: Arc<dyn AccountStore>) -> LobbySession<FixedEntropy> {
        handshaken_with(services(accounts))
    }

    fn handshaken_with(services: LobbyServices) -> LobbySession<FixedEntropy> {
        let mut session = LobbySession::new(FixedEntropy(0xaa), FieldLimits::default(), services, PEER);
        for packet in captured() {
            session.respond(&packet).unwrap();
        }
        session
    }

    fn escaped_password(password_text: &[u8]) -> String {
        password::encode(&[0xaa; SERVER_SKEY_LEN], password_text, b"pad")
            .unwrap()
            .iter()
            .map(|&b| if b == b'"' || b == b'%' || b == b'=' || b >= 0x7f { format!("%{b:02x}") } else { (b as char).to_string() })
            .collect()
    }

    fn auth(name: &str, password_text: &[u8]) -> Packet {
        let body = format!("VERS=x\nSKU=PC\nNAME={name}\nMAIL=\nPASS=\"{}\"\n\0", escaped_password(password_text));
        Packet::new(AUTH, Tag::ZERO, body.into_bytes())
    }

    #[test]
    fn logs_in_with_the_right_password_only() {
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        handshaken(accounts.clone()).respond(&acct("Racer", b"hunter2")).unwrap();
        let mut session = handshaken(accounts.clone());
        assert_eq!(session.respond(&auth("Racer", b"wrong")).unwrap()[0], AuthReply::Refused.to_packet());
        assert_eq!(session.respond(&auth("Nobody", b"hunter2")).unwrap()[0], AuthReply::Refused.to_packet());
        let reply = session.respond(&auth("racer", b"hunter2")).unwrap();
        assert_eq!(reply[0].code, Tag::ZERO);
        let token = format!("TOKEN={}\n", "5c".repeat(32));
        assert_eq!(reply[0].body, format!("NAME=Racer\nADDR=127.0.0.1\nPERSONAS=Racer\n{token}\0").into_bytes());
        assert_eq!(session.account().map(AccountName::as_str), Some("Racer"));
        assert!(session.respond(&auth("Racer", b"hunter2")).is_err(), "second login on one connection");
        let pers = |name: &str| Packet::new(PERS, Tag::ZERO, format!("PERS={name}\nMAC=$00\nCDEV=\n\0").into_bytes());
        let reply = session.respond(&pers("racer")).unwrap();
        assert!(reply[0].body.starts_with(b"PERS=Racer\nLKEY="));
        let body = String::from_utf8(reply[0].body.clone()).unwrap();
        assert!(body.ends_with("\nLAST=1800000000\n\0"), "not a first sign-in, news still new: {body}");
        assert_eq!(reply[1], WhoPush { user_id: 1, persona: "Racer".into(), game: None }.to_packet(), "own +who after pers");
        let usld = Packet::new(USLD, Tag::ZERO, vec![0]);
        assert_eq!(session.respond(&usld).unwrap()[0].body, [0]);
        session.respond(&Packet::new(USSV, Tag::ZERO, b"TELE_NABL=1\n\0".to_vec())).unwrap();
        assert_eq!(session.respond(&usld).unwrap()[0].body, b"TELE_NABL=1\n\0");
        assert_eq!(session.persona(), Some("Racer"));
        assert!(session.respond(&pers("Racer")).is_err(), "persona picked twice");
    }

    /// Different bytes on every draw, so each issued token differs.
    struct CountingEntropy(u8);

    impl Entropy for CountingEntropy {
        fn fill(&mut self, buffer: &mut [u8]) -> std::io::Result<()> {
            self.0 = self.0.wrapping_add(1);
            buffer.fill(self.0);
            Ok(())
        }
    }

    fn token_of(reply: &Packet) -> String {
        let fields = crate::lobby::fields::Fields::parse(&reply.body, &FieldLimits::default()).unwrap();
        String::from_utf8(fields.get("TOKEN").expect("auth reply carries a token").to_vec()).unwrap()
    }

    fn token_auth(token: &str) -> Packet {
        Packet::new(AUTH, Tag::ZERO, format!("VERS=x\nSKU=PC\nTOKEN={token}\nLOGD=x\nENTL=1\n\0").into_bytes())
    }

    #[test]
    fn remember_me_token_signs_in_once_and_is_replaced() {
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        let mut shared = services(accounts.clone());
        shared.login_tokens = Arc::new(crate::login_tokens::MemoryLoginTokens::new(CountingEntropy(0)));
        handshaken_with(shared.clone()).respond(&acct("Racer", b"hunter2")).unwrap();
        let first = token_of(&handshaken_with(shared.clone()).respond(&auth("Racer", b"hunter2")).unwrap()[0]);

        let mut next_start = handshaken_with(shared.clone());
        let reply = next_start.respond(&token_auth(&first)).unwrap();
        assert_eq!(reply[0].code, Tag::ZERO);
        assert!(reply[0].body.starts_with(b"NAME=Racer\n"));
        assert_eq!(next_start.account().map(AccountName::as_str), Some("Racer"));
        let second = token_of(&reply[0]);
        assert_ne!(second, first, "a new token replaces the used one");

        let mut replay = handshaken_with(shared.clone());
        assert_eq!(replay.respond(&token_auth(&first)).unwrap()[0], AuthReply::Refused.to_packet());
        assert_eq!(replay.account(), None);
        let mut later = handshaken_with(shared);
        assert_eq!(later.respond(&token_auth(&second)).unwrap()[0].code, Tag::ZERO);
    }

    #[test]
    fn companion_signs_in_with_the_owners_token_and_leaves_it_usable() {
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        let mut shared = services(accounts.clone());
        shared.login_tokens = Arc::new(crate::login_tokens::MemoryLoginTokens::new(CountingEntropy(0)));
        handshaken_with(shared.clone()).respond(&acct("Racer", b"hunter2")).unwrap();
        let owner = token_of(&handshaken_with(shared.clone()).respond(&auth("Racer", b"hunter2")).unwrap()[0]);

        let mut player2 = handshaken_with(shared.clone());
        let reply = player2.respond(&token_auth(&format!("{owner}-2"))).unwrap();
        assert!(reply[0].body.starts_with(b"NAME=Racer-2\n"), "{:?}", String::from_utf8_lossy(&reply[0].body));
        let own = token_of(&reply[0]);
        assert_ne!(own, owner);
        let pers = Packet::new(PERS, Tag::ZERO, b"PERS=Racer-2\n\0".to_vec());
        assert_eq!(player2.respond(&pers).unwrap()[1], WhoPush { user_id: 2, persona: "Racer-2".into(), game: None }.to_packet());

        let again = handshaken_with(shared.clone()).respond(&token_auth(&format!("{owner}-2"))).unwrap();
        assert!(again[0].body.starts_with(b"NAME=Racer-2\n"), "same slot, same account");
        let own_reply = handshaken_with(shared.clone()).respond(&token_auth(&own)).unwrap();
        assert!(own_reply[0].body.starts_with(b"NAME=Racer-2\n"), "the companion's own token");
        let named = handshaken_with(shared.clone()).respond(&token_auth(&format!("{owner}-2-Sam"))).unwrap();
        assert!(named[0].body.starts_with(b"NAME=Sam\n"), "a name in the request renames the companion");
        let owner_reply = handshaken_with(shared.clone()).respond(&token_auth(&owner)).unwrap();
        assert!(owner_reply[0].body.starts_with(b"NAME=Racer\n"), "the owner's token still signs the owner in");

        let refused = handshaken_with(shared.clone()).respond(&token_auth(&format!("{owner}-3"))).unwrap();
        assert_eq!(refused[0], AuthReply::Refused.to_packet(), "the owner's token is used up now");
        let refused = handshaken_with(shared).respond(&token_auth(&format!("{}-3", token_of(&own_reply[0])))).unwrap();
        assert_eq!(refused[0], AuthReply::Refused.to_packet(), "a companion has no companions");
    }

    /// A session logged in as `name` with its persona picked.
    fn playing(shared: &LobbyServices, name: &str) -> LobbySession<FixedEntropy> {
        let mut session = handshaken_with(shared.clone());
        session.respond(&auth(name, b"hunter2")).unwrap();
        session.respond(&Packet::new(PERS, Tag::ZERO, format!("PERS={name}\n\0").into_bytes())).unwrap();
        session
    }

    fn game_command(command: Tag, body: &[u8]) -> Packet {
        Packet::new(command, Tag::ZERO, body.to_vec())
    }

    const GPSC_BODY: &[u8] = b"NAME=a\nPASS=\nPARAMS=,,,d800b87\nMINSIZE=2\nMAXSIZE=9\nCUSTFLAGS=1\nSYSFLAGS=64\nPRIV=0\nSEED=0\nFORCE_LEAVE=1\nUSERPARAMS=P\nUSERFLAGS=0\n\0";
    const GQWK_BODY: &[u8] = b"GS0=0\nFORCE_LEAVE=1\nUSERPARAMS=P\nUSERFLAGS=0\nGPS=1\n\0";

    #[test]
    fn players_in_a_game_hear_of_joins_and_leaves() {
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        for name in ["Alpha", "Bravo"] {
            handshaken(accounts.clone()).respond(&acct(name, b"hunter2")).unwrap();
        }
        let shared = services(accounts);
        let mut alpha = playing(&shared, "Alpha");
        let mut bravo = playing(&shared, "Bravo");
        let replies = bravo.respond(&game_command(GQWK, GQWK_BODY)).unwrap();
        assert_eq!(replies[0].code, codes::NOT_FOUND, "no game yet");
        let replies = alpha.respond(&game_command(GPSC, GPSC_BODY)).unwrap();
        assert_eq!((replies[0].code, replies[1].command, replies[2].command), (Tag::ZERO, WHO, MGM));
        assert!(replies[1].body.ends_with(b"G=1\n\0"), "own +who names the game");
        assert!(alpha.pushes().is_empty());
        let replies = bravo.respond(&game_command(GQWK, GQWK_BODY)).unwrap();
        assert_eq!((replies[0].code, replies[2].command), (Tag::ZERO, MGM));
        let update = alpha.pushes();
        assert_eq!(update.len(), 1, "the creator is told");
        assert!(update[0].body.windows(8).any(|w| w == b"COUNT=3\n"), "server seat and two players");
        // A player who is not the host leaves with `glea` (the host with `gdel`).
        let replies = bravo.respond(&game_command(GLEA, b"SET=0\nFORCE=1\n\0")).unwrap();
        assert_eq!((replies[0].command, replies[0].code), (GLEA, Tag::ZERO));
        assert_eq!(replies[1].command, WHO, "the leaver's own record follows the reply");
        assert!(!replies[1].body.windows(2).any(|w| w == b"G="), "and names no game");
        let update = alpha.pushes();
        assert!(update[0].body.windows(8).any(|w| w == b"COUNT=2\n"), "leaving is told too");
        let replies = bravo.respond(&game_command(GSEA, b"CANCEL=1\n\0")).unwrap();
        assert_eq!((replies[0].command, replies[0].code), (GSEA, Tag::ZERO));
        drop(bravo);
        assert!(alpha.pushes().is_empty(), "already left: nothing more to tell");
    }

    #[test]
    fn host_kicks_a_player_and_others_cannot() {
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        for name in ["Alpha", "Bravo", "Charlie"] {
            handshaken(accounts.clone()).respond(&acct(name, b"hunter2")).unwrap();
        }
        let shared = services(accounts);
        let mut alpha = playing(&shared, "Alpha");
        let mut bravo = playing(&shared, "Bravo");
        let mut charlie = playing(&shared, "Charlie");
        alpha.respond(&game_command(GPSC, GPSC_BODY)).unwrap();
        bravo.respond(&game_command(GQWK, GQWK_BODY)).unwrap();
        charlie.respond(&game_command(GQWK, GQWK_BODY)).unwrap();
        alpha.pushes();
        bravo.pushes();

        let refused = bravo.respond(&game_command(GSET, b"KICK=Charlie\nKICK_REASON=3\nKICK_SET=0\n\0")).unwrap();
        assert_eq!(refused[0].code, codes::INVALID, "only the host kicks");
        let refused = alpha.respond(&game_command(GSET, b"PARAMS=x\n\0")).unwrap();
        assert_eq!(refused[0].code, codes::INVALID, "unknown gset forms are refused, not fatal");

        let replies = alpha.respond(&game_command(GSET, b"KICK=Charlie\nKICK_REASON=3\nKICK_SET=0\n\0")).unwrap();
        assert_eq!((replies[0].command, replies[0].code), (GSET, Tag::ZERO));
        let kicked = charlie.pushes();
        assert_eq!(kicked[0].command, WHO);
        assert!(!kicked[0].body.windows(2).any(|w| w == b"G="), "the kicked player is in no game");
        for stays in [&mut alpha, &mut bravo] {
            let update = stays.pushes();
            assert!(update[0].body.windows(8).any(|w| w == b"COUNT=3\n"), "server seat and two players remain");
        }
    }

    #[test]
    fn host_changes_settings_and_everyone_is_told() {
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        for name in ["Alpha", "Bravo"] {
            handshaken(accounts.clone()).respond(&acct(name, b"hunter2")).unwrap();
        }
        let shared = services(accounts);
        let mut alpha = playing(&shared, "Alpha");
        let mut bravo = playing(&shared, "Bravo");
        alpha.respond(&game_command(GPSC, GPSC_BODY)).unwrap();
        bravo.respond(&game_command(GQWK, GQWK_BODY)).unwrap();
        alpha.pushes();
        bravo.pushes();
        // As captured when the host pressed the button to leave.
        let change = |ident: u32| {
            format!("NAME=a\nPASS=\nPARAMS=,,,d900b87\nMINSIZE=2\nMAXSIZE=9\nCUSTFLAGS=1\nSYSFLAGS=64\nROOM=0\nIDENT={ident}\nSESS=@brobot{ident}-a-6b172b80\nPRIV=0\nSEED=0\nFORCE_LEAVE=1\n\0")
        };

        let refused = bravo.respond(&game_command(GSET, change(1).as_bytes())).unwrap();
        assert_eq!(refused[0].code, codes::INVALID, "only the host changes settings");
        let refused = alpha.respond(&game_command(GSET, change(2).as_bytes())).unwrap();
        assert_eq!(refused[0].code, codes::INVALID, "only the host's own game");

        let replies = alpha.respond(&game_command(GSET, change(1).as_bytes())).unwrap();
        assert_eq!((replies[0].command, replies[0].code), (GSET, Tag::ZERO));
        for player in [&mut alpha, &mut bravo] {
            let update = player.pushes();
            assert_eq!(update[0].command, MGM);
            assert!(update[0].body.windows(16).any(|w| w == b"PARAMS=,,,d900b8"), "new settings pushed");
        }
    }

    #[test]
    fn persona_must_belong_to_the_account_and_needs_a_login() {
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        handshaken(accounts.clone()).respond(&acct("Racer", b"hunter2")).unwrap();
        let pers = |name: &str| Packet::new(PERS, Tag::ZERO, format!("PERS={name}\n\0").into_bytes());
        let mut session = handshaken(accounts);
        assert!(session.respond(&pers("Racer")).is_err(), "before auth");
        let mut session = handshaken(session.services.accounts.clone());
        session.respond(&auth("Racer", b"hunter2")).unwrap();
        assert!(session.respond(&pers("Other")).is_err());
    }

    #[test]
    fn repeated_failures_from_one_address_lock_the_account_across_connections() {
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        handshaken(accounts.clone()).respond(&acct("Racer", b"hunter2")).unwrap();
        let shared = services(accounts);
        for _ in 0..ThrottlePolicy::default().free_failures {
            handshaken_with(shared.clone()).respond(&auth("Racer", b"guess")).unwrap();
        }
        let reply = handshaken_with(shared).respond(&auth("Racer", b"hunter2")).unwrap();
        assert_eq!(reply[0], AuthReply::Refused.to_packet(), "locked out even with the right password");
    }

    /// A sign-up with made-up details and `password` encoded under the key
    /// FixedEntropy(0xaa) produces.
    fn acct(name: &str, password_text: &[u8]) -> Packet {
        let encoded = password::encode(&[0xaa; SERVER_SKEY_LEN], password_text, b"pad").unwrap();
        let escaped: String = encoded
            .iter()
            .map(|&b| if b == b'"' || b == b'%' || b == b'=' || b >= 0x7f { format!("%{b:02x}") } else { (b as char).to_string() })
            .collect();
        let body = format!(
            "VERS=x\nSKU=PC\nSLUS=07604772/US\nSDKVERS=6.4.0.0\nBUILDDATE=\"Feb  2 2009\"\nMAIL=a@example.org\nGEND=M\nSPAM=NN\nBORN=19900101\nFROM=GB\nLANG=EN\nLOGD=x\nENTL=1\nNAME={name}\nMAC=$8b2bb57db39b\nPASS=\"{escaped}\"\n\0"
        );
        Packet::new(ACCT, Tag::ZERO, body.into_bytes())
    }

    #[test]
    fn creates_account_with_hashed_password() {
        let accounts = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        let mut session = handshaken(accounts.clone());
        let reply = session.respond(&acct("Racer", b"hunter2")).unwrap();
        assert_eq!(reply[0], AcctReply::Created { name: "Racer".into() }.to_packet());
        let name = AccountName::parse(b"Racer").unwrap();
        let key = [0xaa; SERVER_SKEY_LEN];
        let check = |text: &[u8]| password::decode(&key, &password::encode(&key, text, b"p").unwrap()).unwrap();
        assert!(accounts.verify(&name, &check(b"hunter2")).is_some());
        assert!(accounts.verify(&name, &check(b"hunter3")).is_none());
    }

    #[test]
    fn acct_reports_taken_and_bad_names() {
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        handshaken(accounts.clone()).respond(&acct("Racer", b"one")).unwrap();
        let mut session = handshaken(accounts);
        assert_eq!(session.respond(&acct("racer", b"two")).unwrap()[0], AcctReply::NameTaken.to_packet());
        assert_eq!(session.respond(&acct("Admin", b"two")).unwrap()[0], AcctReply::BadName.to_packet());
        assert_eq!(session.respond(&acct("x", b"two")).unwrap()[0], AcctReply::BadName.to_packet());
    }

    #[test]
    fn acct_attempts_are_limited_and_need_the_handshake() {
        assert!(session().respond(&acct("Racer", b"pw")).is_err());
        let mut session = handshaken(Arc::new(MemoryAccounts::new(FixedEntropy(1))));
        for _ in 0..MAX_ACCT_ATTEMPTS {
            session.respond(&acct("x", b"pw")).unwrap();
        }
        assert!(session.respond(&acct("x", b"pw")).is_err());
    }

    /// The game's three handshake packets, as captured.
    fn captured() -> [Packet; 3] {
        [
            Packet::new(ADDR, Tag::ZERO, b"ADDR=127.0.0.1\nPORT=53805\n\0".to_vec()),
            Packet::new(SKEY, Tag::ZERO, b"SKEY=$5075626c6963204b6579\n\0".to_vec()),
            Packet::new(NEWS, Tag::ZERO, b"NAME=client.cfg\0".to_vec()),
        ]
    }

    #[test]
    fn answers_captured_handshake() {
        let mut session = session();
        let [addr, skey, news] = captured();
        assert_eq!(session.respond(&addr), Ok(vec![]));
        let skey_reply = session.respond(&skey).unwrap();
        assert_eq!(skey_reply[0].command, SKEY);
        assert_eq!(skey_reply[0].body, b"SKEY=$aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n\0");
        assert!(!session.handshake_done());
        let news_reply = session.respond(&news).unwrap();
        assert_eq!((news_reply[0].command, news_reply[0].code), (NEWS, Tag::ZERO));
        assert!(session.handshake_done());
    }

    #[test]
    fn sele_is_answered_after_the_handshake_only() {
        let sele = Packet::new(SELE, Tag::ZERO, b"MYGAME=1 STATS=500\0".to_vec());
        assert!(session().respond(&sele).is_err());
        let mut session = session();
        for packet in captured() {
            session.respond(&packet).unwrap();
        }
        let reply = session.respond(&sele).unwrap();
        assert_eq!(reply[0].body, b"MYGAME=1\nSTATS=500\nMORE=0\n\0");
        assert!(session.respond(&sele).is_ok(), "selections may change later");
    }

    #[test]
    fn rejects_repeats_and_unknown_commands() {
        for packet in captured() {
            let mut session = session();
            session.respond(&packet).unwrap();
            assert!(session.respond(&packet).is_err(), "{} twice", packet.command);
        }
        let auth = Packet::new(Tag::new(b"auth"), Tag::ZERO, b"\0".to_vec());
        assert!(session().respond(&auth).is_err());
    }

    #[test]
    fn rejects_invalid_request_without_marking_it_seen() {
        let mut session = session();
        let bad = Packet::new(SKEY, Tag::ZERO, b"SKEY=nothex\n\0".to_vec());
        assert!(session.respond(&bad).is_err());
        assert!(session.respond(&captured()[1]).is_ok());
    }

    #[test]
    fn friends_over_the_lobby() {
        use crate::lobby::friend_messages::{FFLU, FUP, FUPD};
        let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
        for name in ["Alpha", "Bravo"] {
            handshaken(accounts.clone()).respond(&acct(name, b"hunter2")).unwrap();
        }
        let shared = services(accounts);
        let fget = Packet::new(FGET, Tag::ZERO, b"TAG=F\n\0".to_vec());
        assert!(handshaken_with(shared.clone()).respond(&fget).is_err(), "needs a persona");
        let mut alpha = playing(&shared, "Alpha");
        let mut bravo = playing(&shared, "Bravo");
        assert_eq!(alpha.respond(&fget).unwrap()[0].body, b"F=\n\0");

        let add = Packet::new(FUPD, Tag::ZERO, b"TAG=F\nADD=bravo\n\0".to_vec());
        assert_eq!(alpha.respond(&add).unwrap(), vec![Packet::new(FUPD, Tag::ZERO, vec![0])]);
        let pushed = bravo.pushes();
        assert_eq!((pushed[0].command, pushed[0].body.as_slice()), (FUP, &b"FLUP=1\nPRES=\n\0"[..]));
        assert_eq!(bravo.respond(&fget).unwrap()[0].body, b"F=Alpha,1\n\0");

        let accept = Packet::new(FFLU, Tag::ZERO, b"TAG=F\nACPT=Alpha\n\0".to_vec());
        assert_eq!(bravo.respond(&accept).unwrap()[0].code, Tag::ZERO);
        alpha.pushes();
        let fupr = Packet::new(FUPR, Tag::ZERO, b"PRES=1\nJOIN=1\n\0".to_vec());
        assert_eq!(bravo.respond(&fupr).unwrap()[0].code, Tag::ZERO);
        assert_eq!(alpha.pushes().last().unwrap().body, b"FLUP=0\nPRES=Bravo,9\n\0");
        drop(bravo);
        assert_eq!(
            alpha.pushes().last().unwrap().body,
            b"FLUP=0\nPRES=Bravo,0\n\0",
            "offline when the connection ends"
        );
        assert_eq!(alpha.respond(&fget).unwrap()[0].body, b"F=Bravo,0\n\0");
    }

    #[test]
    fn settings_item_points_at_the_news_page() {
        let mut session = session();
        let item = Packet::new(NEWS, Tag::ZERO, b"NAME=8\n\0".to_vec());
        let reply = session.respond(&item).unwrap();
        let body = String::from_utf8(reply[0].body.clone()).unwrap();
        assert!(body.contains("\nNEWS_URL=http://127.0.0.1:17552/news\nNEWS_DATE=1800000000\n"), "{body}");
    }
}
