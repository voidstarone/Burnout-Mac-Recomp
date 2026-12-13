//! The friends list messages on the lobby connection, read from the game's
//! friends manager (functions 0x008052A0..0x00805AF8, state machine
//! 0x008083A0; requests go through the lobby's own request queue 0x0087CEC0):
//!
//! | Client sends | Meaning | Reply |
//! | --- | --- | --- |
//! | `fget TAG=F` | the list | `F=name,status,...` ([`FriendListReply`]) |
//! | `fupd TAG=F ADD=a,b DELETE=c` | add / remove players | code 0 |
//! | `fupd TAG=F SET=a,b` | replace the list | code 0 |
//! | `fflu TAG=F ACPT= INV= CINV= BLCK= UBLK=` | accept, game invite, cancel invite, block, unblock | code 0 |
//! | `fupr PRES=n JOIN=0/1` | own presence (messages.rs) | code 0 |
//!
//! Name lists are comma-separated; a name with a space is quoted (0x00805470).
//! The server pushes `+fup` ([`PresencePush`]; push table 0x00B16B10, handler
//! 0x00805100): `FLUP=1` makes the game fetch the list again (state 5 ->
//! 1, 0x00808618), `PRES` gives friends' presence.
//!
//! The status number per name: the game copies six bits into its friend
//! record (0x0080BA9C). What the game does with them, read from the
//! disassembly: neither 0x1 nor 0x2 set = a friend (counted by 0x0080B650);
//! 0x4 or 0x8 set = a game invite that `CINV` can cancel (0x0080B0A0,
//! 0x0080B0E0); 0x10 or 0x20 set = presence hidden (0x0080B6A0, blocks).
//! Which of each pair is "mine" and which "theirs" is an inference to be
//! confirmed with two players (docs/ONLINE-PROGRESS.md, Friends).

use super::fields::{FieldLimits, Fields};
use super::messages::{request_fields, MessageError};
use super::packet::{Packet, Tag};
use crate::friends::Standing;

pub const FUPD: Tag = Tag::new(b"fupd");
pub const FFLU: Tag = Tag::new(b"fflu");
/// Pushed by the server: friends' presence, or "fetch the list again".
pub const FUP: Tag = Tag::new(b"+fup");

/// The only list tag the game uses (string at 0x00AAAA38).
pub const FRIENDS_TAG: &[u8] = b"F";
/// Most names in one request: the game's list holds 100.
const MAX_NAMES: usize = 100;

/// Reply codes the game knows for the friends requests (tables at
/// 0x00A5DE1C..): anything but 0 is a failure.
pub mod codes {
    use super::Tag;
    /// A named player does not exist.
    pub const MISSING: Tag = Tag::new(b"miss");
    /// The request cannot be carried out (list full, oneself, ...).
    pub const INVALID: Tag = Tag::new(b"invp");
}

/// Status bits of one entry in the `fget` reply.
pub mod status {
    /// The other player asked to be friends; `ACPT` accepts.
    pub const REQUEST_RECEIVED: u32 = 0x01;
    /// This player asked; waiting for the other.
    pub const REQUEST_SENT: u32 = 0x02;
    /// This player invited the other into their game.
    pub const INVITE_SENT: u32 = 0x04;
    /// The other player invited this one into their game.
    pub const INVITE_RECEIVED: u32 = 0x08;
    /// This player blocked the other.
    pub const BLOCKED: u32 = 0x10;
    /// The other player blocked this one.
    pub const BLOCKED_BY: u32 = 0x20;
}

/// The status number of `other` in `user`'s list.
pub fn status_bits(standing: &Standing, invite_sent: bool, invite_received: bool) -> u32 {
    [
        (standing.request_received, status::REQUEST_RECEIVED),
        (standing.request_sent, status::REQUEST_SENT),
        (invite_sent, status::INVITE_SENT),
        (invite_received, status::INVITE_RECEIVED),
        (standing.blocked, status::BLOCKED),
        (standing.blocked_by, status::BLOCKED_BY),
    ]
    .iter()
    .filter(|(set, _)| *set)
    .fold(0, |bits, (_, bit)| bits | bit)
}

/// The `PRES` number of one friend in `+fup`: the presence with bit 0x8
/// meaning "may join" (0x00805190).
pub fn presence_bits(state: u16, joinable: bool) -> u32 {
    (u32::from(state) & !0x8) | if joinable { 0x8 } else { 0 }
}

/// Checks that the request's `TAG` is the friends list.
fn check_tag(fields: &Fields) -> Result<(), MessageError> {
    match fields.get("TAG") {
        Some(FRIENDS_TAG) => Ok(()),
        Some(_) => Err(MessageError::BadField("TAG")),
        None => Err(MessageError::MissingField("TAG")),
    }
}

/// A comma-separated list of names, each optionally in double quotes. The
/// names are not checked against the account rules here: a name that is no
/// account is answered `miss`, not with a closed connection. (The game
/// quotes only names with a space, which no account has; a single quoted
/// name arrives unquoted from the field parser, several are refused by it.)
fn names(fields: &Fields, key: &'static str) -> Result<Vec<Vec<u8>>, MessageError> {
    let Some(value) = fields.get(key) else {
        return Ok(Vec::new());
    };
    if value.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<Vec<u8>> = value
        .split(|&b| b == b',')
        .map(|name| match name {
            [b'"', inner @ .., b'"'] => inner.to_vec(),
            _ => name.to_vec(),
        })
        .collect();
    if names.len() > MAX_NAMES
        || names.iter().any(|name| name.is_empty() || !name.iter().all(|&b| b == b' ' || b.is_ascii_graphic()))
    {
        return Err(MessageError::BadField(key));
    }
    Ok(names)
}

/// `fupd`: change the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FupdRequest {
    /// `ADD` and/or `DELETE`.
    Change { add: Vec<Vec<u8>>, delete: Vec<Vec<u8>> },
    /// `SET`: the whole list as the game wants it.
    Set(Vec<Vec<u8>>),
}

impl FupdRequest {
    const FIELDS: &'static [&'static str] = &["TAG", "ADD", "DELETE", "SET"];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        check_tag(&fields)?;
        if fields.get("SET").is_some() {
            if fields.get("ADD").is_some() || fields.get("DELETE").is_some() {
                return Err(MessageError::BadField("SET"));
            }
            return Ok(FupdRequest::Set(names(&fields, "SET")?));
        }
        Ok(FupdRequest::Change { add: names(&fields, "ADD")?, delete: names(&fields, "DELETE")? })
    }
}

/// `fflu`: per-player flags (built at 0x00805710 from the game's queue,
/// 0x0080A680). `INV` is only sent while the player is in a game
/// (0x00800E00).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FfluRequest {
    pub accept: Vec<Vec<u8>>,
    pub invite: Vec<Vec<u8>>,
    pub cancel_invite: Vec<Vec<u8>>,
    pub block: Vec<Vec<u8>>,
    pub unblock: Vec<Vec<u8>>,
}

impl FfluRequest {
    const FIELDS: &'static [&'static str] = &["TAG", "ACPT", "INV", "CINV", "BLCK", "UBLK"];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        check_tag(&fields)?;
        Ok(Self {
            accept: names(&fields, "ACPT")?,
            invite: names(&fields, "INV")?,
            cancel_invite: names(&fields, "CINV")?,
            block: names(&fields, "BLCK")?,
            unblock: names(&fields, "UBLK")?,
        })
    }
}

/// One player in a list sent to the game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FriendEntry {
    pub name: String,
    pub bits: u32,
}

/// `name,bits,name,bits` (names are account names: no commas or spaces).
fn entry_list(entries: &[FriendEntry]) -> String {
    let parts: Vec<String> = entries
        .iter()
        .map(|entry| {
            assert!(!entry.name.contains([',', ' ', '"']), "account names have no separators");
            format!("{},{}", entry.name, entry.bits)
        })
        .collect();
    parts.join(",")
}

/// Reply to `fget`: the field named by the tag holds the list (parsed by
/// 0x008052A0, at most 100 entries, names of up to 19 characters).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FriendListReply {
    pub entries: Vec<FriendEntry>,
}

impl FriendListReply {
    pub fn to_packet(&self) -> Packet {
        Packet::new(super::messages::FGET, Tag::ZERO, Fields::new().with("F", entry_list(&self.entries)).encode())
    }
}

/// `+fup`: presence of friends (`PRES`, same form as the list), and with
/// `refresh` a request to fetch the list again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresencePush {
    pub refresh: bool,
    pub presence: Vec<FriendEntry>,
}

impl PresencePush {
    pub fn to_packet(&self) -> Packet {
        let fields =
            Fields::new().with("FLUP", if self.refresh { "1" } else { "0" }).with("PRES", entry_list(&self.presence));
        Packet::new(FUP, Tag::ZERO, fields.encode())
    }
}

/// A code-only reply to `fupd` or `fflu`.
pub fn friend_reply(command: Tag, code: Tag) -> Packet {
    Packet::new(command, code, vec![0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(command: Tag, body: &[u8]) -> Packet {
        Packet::new(command, Tag::ZERO, body.to_vec())
    }

    #[test]
    fn parses_list_changes() {
        let limits = FieldLimits::default();
        let add = FupdRequest::parse(&packet(FUPD, b"TAG=F\nADD=bob,amy\nDELETE=cat\n\0"), &limits).unwrap();
        assert_eq!(
            add,
            FupdRequest::Change { add: vec![b"bob".to_vec(), b"amy".to_vec()], delete: vec![b"cat".to_vec()] }
        );
        let spaced = FupdRequest::parse(&packet(FUPD, b"TAG=F\nADD=\"two words\"\n\0"), &limits).unwrap();
        assert_eq!(
            spaced,
            FupdRequest::Change { add: vec![b"two words".to_vec()], delete: vec![] },
            "answered miss later"
        );
        let set = FupdRequest::parse(&packet(FUPD, b"TAG=F\nSET=bob\n\0"), &limits).unwrap();
        assert_eq!(set, FupdRequest::Set(vec![b"bob".to_vec()]));
        assert_eq!(FupdRequest::parse(&packet(FUPD, b"TAG=F\nSET=\n\0"), &limits).unwrap(), FupdRequest::Set(vec![]));
        for bad in [
            &b"ADD=bob\n\0"[..],
            b"TAG=G\nADD=bob\n\0",
            b"TAG=F\nADD=bob,,cat\n\0",
            b"TAG=F\nSET=a\nADD=b\n\0",
            b"TAG=F\nX=1\n\0",
        ] {
            assert!(FupdRequest::parse(&packet(FUPD, bad), &limits).is_err(), "{}", String::from_utf8_lossy(bad));
        }
        let flags = FfluRequest::parse(&packet(FFLU, b"TAG=F\nACPT=bob\nBLCK=cat,dog\n\0"), &limits).unwrap();
        assert_eq!(flags.accept, vec![b"bob".to_vec()]);
        assert_eq!(flags.block, vec![b"cat".to_vec(), b"dog".to_vec()]);
        assert!(flags.invite.is_empty() && flags.cancel_invite.is_empty() && flags.unblock.is_empty());
    }

    #[test]
    fn builds_the_list_and_presence() {
        let entries = vec![FriendEntry { name: "bob".into(), bits: 0 }, FriendEntry { name: "amy".into(), bits: 3 }];
        assert_eq!(FriendListReply { entries }.to_packet().body, b"F=bob,0,amy,3\n\0");
        assert_eq!(FriendListReply { entries: vec![] }.to_packet().body, b"F=\n\0");
        let push = PresencePush {
            refresh: false,
            presence: vec![FriendEntry { name: "bob".into(), bits: presence_bits(1, true) }],
        };
        assert_eq!((push.to_packet().command, push.to_packet().body), (FUP, b"FLUP=0\nPRES=bob,9\n\0".to_vec()));
        assert_eq!(PresencePush { refresh: true, presence: vec![] }.to_packet().body, b"FLUP=1\nPRES=\n\0");
    }

    #[test]
    fn status_and_presence_bits() {
        let standing = Standing { request_sent: true, blocked_by: true, ..Default::default() };
        assert_eq!(
            status_bits(&standing, false, true),
            status::REQUEST_SENT | status::INVITE_RECEIVED | status::BLOCKED_BY
        );
        assert_eq!(
            status_bits(&Standing { friends: true, ..Default::default() }, false, false),
            0,
            "a friend has no bits"
        );
        assert_eq!(presence_bits(9, false), 1, "bit 0x8 is the join flag only");
        assert_eq!(presence_bits(0, true), 8);
    }
}
