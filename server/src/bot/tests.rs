//! Bots against the real lobby session, in memory: every request the bot
//! sends must be one the server accepts, and the game record must follow
//! joins, leaves and the host passing on.

use super::*;
use crate::accounts::MemoryAccounts;
use crate::clock::WallClock;
use crate::games::GameDirectory;
use crate::lobby::connection::Responder;
use crate::lobby::game_messages::ServerSeat;
use crate::lobby::mailboxes::Mailboxes;
use crate::lobby::messages::BuddyTarget;
use crate::lobby::session::{LobbyServices, LobbySession};
use crate::random::FixedEntropy;
use crate::relay::Relay;
use crate::throttle::SystemClock;
use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::Arc;

struct FixedWallClock;

impl WallClock for FixedWallClock {
    fn unix_seconds(&self) -> u64 {
        1_800_000_000
    }
}

fn services() -> LobbyServices {
    let games = Arc::new(GameDirectory::default());
    let accounts: Arc<dyn crate::accounts::AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(1)));
    let mailboxes = Arc::new(Mailboxes::default());
    let friends = crate::lobby::friend_service::FriendService::new(
        accounts.clone(),
        Arc::new(crate::friends::MemoryFriends::default()),
        Arc::new(crate::lobby::friend_activity::FriendActivity::default()),
        mailboxes.clone(),
    );
    LobbyServices {
        accounts,
        news: None,
        friends,
        logins: Arc::new(crate::login_guard::LoginGuard::standard(SystemClock)),
        signups: Arc::new(crate::signups::SignupLimit::new(Default::default(), SystemClock)),
        login_tokens: Arc::new(crate::login_tokens::MemoryLoginTokens::new(FixedEntropy(0x5c))),
        wall_clock: Arc::new(FixedWallClock),
        buddy: BuddyTarget { address: Ipv4Addr::LOCALHOST, port: 13505 },
        settings: Arc::new(crate::settings::MemorySettings::default()),
        relay: Arc::new(Relay::new(games.clone(), Default::default())),
        games,
        mailboxes,
        server_seat: ServerSeat { user_id: 0x7fff_0000, address: Ipv4Addr::LOCALHOST },
    }
}

/// A link straight into a [`LobbySession`]: what the session answers or has
/// pushed is what the bot receives. A rejected request fails the test.
struct SessionLink {
    session: LobbySession<FixedEntropy>,
    inbox: VecDeque<Packet>,
}

impl SessionLink {
    fn new(services: &LobbyServices) -> Self {
        let session = LobbySession::new(FixedEntropy(0xaa), FieldLimits::default(), services.clone(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        Self { session, inbox: VecDeque::new() }
    }
}

impl LobbyLink for SessionLink {
    fn send(&mut self, packet: &Packet) -> std::io::Result<()> {
        let replies = self.session.respond(packet).unwrap_or_else(|rejection| panic!("server refused: {rejection}"));
        self.inbox.extend(replies);
        Ok(())
    }

    fn receive(&mut self) -> std::io::Result<Option<Packet>> {
        if self.inbox.is_empty() {
            self.inbox.extend(self.session.pushes());
        }
        Ok(self.inbox.pop_front())
    }
}

#[derive(Default)]
struct Recorder {
    games: Vec<GameSummary>,
}

impl BotObserver for Recorder {
    fn game_changed(&mut self, game: &GameSummary) {
        self.games.push(game.clone());
    }
}

type TestBot = Bot<SessionLink, Recorder>;

fn signed_in(services: &LobbyServices, name: &str) -> TestBot {
    let mut bot = Bot::new(SessionLink::new(services), Recorder::default());
    let signed = bot.sign_in((Ipv4Addr::LOCALHOST, 5000), name, "hunter2", true, &mut FixedEntropy(7)).unwrap();
    assert_eq!(signed.persona, name);
    assert!(signed.relay_ticket.is_some(), "pers reply carries the relay ticket");
    bot
}

/// Lets a bot read what was pushed to it.
fn drain(bot: &mut TestBot) {
    for _ in 0..8 {
        bot.pump().unwrap();
    }
}

#[test]
fn bots_join_leave_and_see_the_host_pass_on() {
    let shared = services();
    let mut alpha = signed_in(&shared, "Alpha");
    let mut bravo = signed_in(&shared, "Bravo");
    let mut charlie = signed_in(&shared, "Charlie");
    assert!(alpha.user_id().is_some(), "+who after pers gives the user ID");

    assert!(matches!(bravo.join(JoinMode::JoinOnly, "Bravo"), Err(BotError::Refused { code, .. }) if code == codes::NOT_FOUND));
    let game = alpha.join(JoinMode::JoinOrCreate, "Alpha").unwrap();
    assert_eq!((game.session_host.as_str(), game.players.as_slice()), ("Alpha", &["Alpha".to_owned()][..]));

    bravo.join(JoinMode::JoinOnly, "Bravo").unwrap();
    let game = charlie.join(JoinMode::JoinOrCreate, "Charlie").unwrap();
    assert_eq!(game.players, ["Alpha", "Bravo", "Charlie"]);
    drain(&mut alpha);
    assert_eq!(alpha.game().unwrap().players.len(), 3, "the host hears of both joins");

    alpha.leave().unwrap();
    assert!(alpha.game().is_none());
    drain(&mut bravo);
    let game = bravo.game().unwrap();
    assert_eq!((game.session_host.as_str(), game.players.as_slice()), ("Bravo", &["Bravo".to_owned(), "Charlie".to_owned()][..]));

    drop(charlie);
    drain(&mut bravo);
    assert_eq!(bravo.game().unwrap().players, ["Bravo"], "a dropped connection counts as leaving");
}

#[test]
fn create_mode_makes_a_separate_game() {
    let shared = services();
    let first = signed_in(&shared, "Alpha").join(JoinMode::Create, "Alpha").unwrap();
    let second = signed_in(&shared, "Bravo").join(JoinMode::Create, "Bravo").unwrap();
    assert_ne!(first.ident, second.ident);
}

#[test]
fn wrong_password_is_refused() {
    let shared = services();
    signed_in(&shared, "Alpha");
    let mut bot = Bot::new(SessionLink::new(&shared), Recorder::default());
    let error = bot.sign_in((Ipv4Addr::LOCALHOST, 5000), "Alpha", "wrong", false, &mut FixedEntropy(7)).unwrap_err();
    assert!(matches!(error, BotError::Refused { command, .. } if command == AUTH));
}

#[test]
fn reads_hex_tickets() {
    assert_eq!(parse_hex16(b"000102030405060708090a0b0c0d0e0f"), Some(core::array::from_fn(|i| i as u8)));
    assert_eq!(parse_hex16(b"00"), None);
    assert_eq!(parse_hex16(b"zz0102030405060708090a0b0c0d0e0f"), None);
}
