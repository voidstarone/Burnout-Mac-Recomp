//! A lobby client that is not the game: signs in, joins online Freeburn and
//! stays, so the server, the relay and a real player's game can be tested
//! with more players than there are game copies.
//!
//! What it does not do: the game's peer protocol (UDP between the players,
//! which carries challenges and car positions) is not known, so the bot
//! answers none of it. It registers with the relay and reports every peer
//! datagram it gets, which is how that protocol can be recorded.
//!
//! Layers: [`requests`] builds the game's packets, [`link`] moves them,
//! [`relay_client`] handles the relay, and [`Bot`] runs the sign-in and
//! game steps over any [`LobbyLink`], reporting to a [`BotObserver`].

pub mod link;
pub mod relay_client;
pub mod requests;

use crate::lobby::fields::{FieldLimits, Fields};
use crate::lobby::game_messages::{codes, GQWK, MGM};
use crate::lobby::messages::{decode_dollar_hex, ACCT, AUTH, NEWS, PERS, PING, SKEY, WHO};
use crate::lobby::packet::{Packet, Tag};
use crate::lobby::password;
use crate::random::Entropy;
use link::LobbyLink;
use std::fmt;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long to wait for a reply before giving up.
const REPLY_TIMEOUT: Duration = Duration::from_secs(15);

/// `+mgm` lists up to nine participants with seven fields each.
const PUSH_LIMITS: FieldLimits = FieldLimits { max_fields: 128, max_key_len: 32, max_value_len: 1024 };

/// How the bot gets into a game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinMode {
    /// Like the game: quick match, and create a game when none is open.
    JoinOrCreate,
    /// Quick match only; fail when no game is open.
    JoinOnly,
    /// Always create a new game (the bot becomes its session host).
    Create,
}

/// The game the bot is in, from the latest `+mgm`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameSummary {
    pub ident: u32,
    /// The player running the session.
    pub session_host: String,
    /// Personas in the game, the server's `@` seat left out.
    pub players: Vec<String>,
}

impl GameSummary {
    /// Reads a `+mgm` body; `None` if it is not one the bot understands.
    pub fn from_push(packet: &Packet) -> Option<Self> {
        let fields = Fields::parse(&packet.body, &PUSH_LIMITS).ok()?;
        let text = |key: &str| fields.get(key).map(|v| String::from_utf8_lossy(v).into_owned());
        let count: usize = text("COUNT")?.parse().ok()?;
        let players = (0..count.min(16))
            .filter_map(|i| text(&format!("OPPO{i}")))
            .filter(|persona| !persona.starts_with('@'))
            .collect();
        Some(Self { ident: text("IDENT")?.parse().ok()?, session_host: text("GPSHOST")?, players })
    }
}

/// What a bot reports while it runs.
pub trait BotObserver {
    fn sent(&mut self, _packet: &Packet) {}
    fn received(&mut self, _packet: &Packet) {}
    /// The game changed: joined, someone came or went, the host moved.
    fn game_changed(&mut self, _game: &GameSummary) {}
    fn note(&mut self, _text: &str) {}
}

/// What sign-in gave the bot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedIn {
    pub persona: String,
    /// The relay ticket from the `pers` reply, if the server sent one.
    pub relay_ticket: Option<[u8; 16]>,
}

/// Why the bot stopped.
#[derive(Debug)]
pub enum BotError {
    Io(std::io::Error),
    /// No reply in time.
    Timeout(Tag),
    /// The server answered with an error code.
    Refused { command: Tag, code: Tag },
    /// A reply the bot cannot read.
    BadReply(Tag),
    /// The password cannot be encoded (empty, too long or not printable ASCII).
    BadPassword,
}

impl fmt::Display for BotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BotError::Io(e) => write!(f, "{e}"),
            BotError::Timeout(command) => write!(f, "no reply to {command}"),
            BotError::Refused { command, code } => write!(f, "{command} refused with code {code}"),
            BotError::BadReply(command) => write!(f, "unreadable reply to {command}"),
            BotError::BadPassword => write!(f, "the password cannot be sent (1 to 29 printable ASCII characters)"),
        }
    }
}

impl std::error::Error for BotError {}

impl From<std::io::Error> for BotError {
    fn from(e: std::io::Error) -> Self {
        BotError::Io(e)
    }
}

/// One bot player on one lobby connection.
pub struct Bot<L, O> {
    link: L,
    observer: O,
    user_id: Option<u32>,
    game: Option<GameSummary>,
}

impl<L: LobbyLink, O: BotObserver> Bot<L, O> {
    pub fn new(link: L, observer: O) -> Self {
        Self { link, observer, user_id: None, game: None }
    }

    /// The user ID from the server's `+who`, once it arrived.
    pub fn user_id(&self) -> Option<u32> {
        self.user_id
    }

    pub fn game(&self) -> Option<&GameSummary> {
        self.game.as_ref()
    }

    pub fn observer(&mut self) -> &mut O {
        &mut self.observer
    }

    fn send(&mut self, packet: &Packet) -> Result<(), BotError> {
        self.observer.sent(packet);
        Ok(self.link.send(packet)?)
    }

    /// Handles a packet that is not the reply being waited for: answers the
    /// keep-alive and keeps track of `+who` and `+mgm`.
    fn unsolicited(&mut self, packet: &Packet) -> Result<(), BotError> {
        match packet.command {
            PING => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
                self.send(&requests::ping_reply(now))?;
            }
            WHO => {
                if let Ok(fields) = Fields::parse(&packet.body, &PUSH_LIMITS) {
                    self.user_id = fields.get("I").and_then(|v| std::str::from_utf8(v).ok()?.parse().ok());
                    if fields.get("G").is_none() {
                        self.game = None;
                    }
                }
            }
            MGM => match GameSummary::from_push(packet) {
                Some(game) => {
                    self.observer.game_changed(&game);
                    self.game = Some(game);
                }
                None => self.observer.note("unreadable +mgm"),
            },
            _ => self.observer.note(&format!("unexpected {} ignored", packet.command)),
        }
        Ok(())
    }

    /// Receives one packet within the link's wait, handling it if it is not
    /// a reply anyone waits for. Call this while idle.
    pub fn pump(&mut self) -> Result<(), BotError> {
        if let Some(packet) = self.link.receive()? {
            self.observer.received(&packet);
            self.unsolicited(&packet)?;
        }
        Ok(())
    }

    /// Sends `packet` and returns the reply: the next packet with the same
    /// command. Anything else that arrives meanwhile is handled as usual.
    fn request(&mut self, packet: Packet) -> Result<Packet, BotError> {
        let command = packet.command;
        self.send(&packet)?;
        let deadline = Instant::now() + REPLY_TIMEOUT;
        while Instant::now() < deadline {
            let Some(reply) = self.link.receive()? else { continue };
            self.observer.received(&reply);
            if reply.command == command {
                return Ok(reply);
            }
            self.unsolicited(&reply)?;
        }
        Err(BotError::Timeout(command))
    }

    /// Like [`request`](Self::request), but a non-zero code is an error.
    fn expect_ok(&mut self, packet: Packet) -> Result<Packet, BotError> {
        let reply = self.request(packet)?;
        if reply.code != Tag::ZERO {
            return Err(BotError::Refused { command: reply.command, code: reply.code });
        }
        Ok(reply)
    }

    /// The game's sign-in sequence: handshake, optional sign-up, login,
    /// persona, then the requests the game makes once online.
    /// `local` is the address and port the bot's connection comes from.
    pub fn sign_in(
        &mut self,
        local: (Ipv4Addr, u16),
        name: &str,
        password_text: &str,
        create_account: bool,
        entropy: &mut dyn Entropy,
    ) -> Result<SignedIn, BotError> {
        self.send(&requests::addr(local.0, local.1))?;
        let reply = self.expect_ok(requests::skey())?;
        let server_key = Fields::parse(&reply.body, &FieldLimits::default())
            .ok()
            .and_then(|f| decode_dollar_hex(f.get("SKEY")?))
            .ok_or(BotError::BadReply(SKEY))?;
        self.expect_ok(requests::client_config())?;
        self.expect_ok(requests::sele())?;

        let mut padding = [0u8; password::ENCODED_LEN];
        entropy.fill(&mut padding)?;
        let encoded = password::encode(&server_key, password_text.as_bytes(), &padding).ok_or(BotError::BadPassword)?;
        let escaped = requests::escape_password(&encoded);
        if create_account {
            let reply = self.request(requests::acct(name, &escaped))?;
            match &reply.code.0 {
                [0, 0, 0, 0] => self.observer.note("account created"),
                b"dupl" => self.observer.note("account exists already"),
                _ => return Err(BotError::Refused { command: ACCT, code: reply.code }),
            }
        }
        let reply = self.expect_ok(requests::auth(name, &escaped))?;
        let fields = Fields::parse(&reply.body, &FieldLimits::default()).map_err(|_| BotError::BadReply(AUTH))?;
        let persona = fields
            .get("PERSONAS")
            .and_then(|list| list.split(|&b| b == b',').next())
            .filter(|first| !first.is_empty())
            .or_else(|| fields.get("NAME"))
            .map(|v| String::from_utf8_lossy(v).into_owned())
            .ok_or(BotError::BadReply(AUTH))?;

        let reply = self.expect_ok(requests::pers(&persona))?;
        let relay_ticket = Fields::parse(&reply.body, &FieldLimits::default())
            .map_err(|_| BotError::BadReply(PERS))?
            .get("RELAY")
            .and_then(parse_hex16);
        self.expect_ok(requests::friends())?;
        self.expect_ok_or(requests::news_item(8), NEWS, b"new8")?;
        self.expect_ok(requests::usld())?;
        self.expect_ok(requests::slst())?;
        self.expect_ok(requests::rent())?;
        Ok(SignedIn { persona, relay_ticket })
    }

    /// `news` items come back with the item's own code, not zero.
    fn expect_ok_or(&mut self, packet: Packet, command: Tag, code: &[u8; 4]) -> Result<Packet, BotError> {
        let reply = self.request(packet)?;
        if reply.code != Tag::ZERO && reply.code.0 != *code {
            return Err(BotError::Refused { command, code: reply.code });
        }
        Ok(reply)
    }

    /// Gets into online Freeburn and waits for the game record.
    pub fn join(&mut self, mode: JoinMode, game_name: &str) -> Result<GameSummary, BotError> {
        let joined = match mode {
            JoinMode::Create => false,
            JoinMode::JoinOnly | JoinMode::JoinOrCreate => {
                let reply = self.request(requests::quick_match())?;
                match reply.code {
                    Tag::ZERO => true,
                    code if code == codes::NOT_FOUND && mode == JoinMode::JoinOrCreate => false,
                    code => return Err(BotError::Refused { command: GQWK, code }),
                }
            }
        };
        if !joined {
            self.expect_ok(requests::create_game(game_name))?;
        }
        let deadline = Instant::now() + REPLY_TIMEOUT;
        while self.game.is_none() {
            if Instant::now() >= deadline {
                return Err(BotError::Timeout(MGM));
            }
            self.pump()?;
        }
        Ok(self.game.clone().expect("checked above"))
    }

    /// Leaves the game with `gdel`, as the game does when quitting Freeburn.
    pub fn leave(&mut self) -> Result<(), BotError> {
        self.expect_ok(requests::leave())?;
        self.game = None;
        Ok(())
    }
}

/// 32 hex digits.
fn parse_hex16(text: &[u8]) -> Option<[u8; 16]> {
    if text.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (byte, pair) in out.iter_mut().zip(text.chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests;
