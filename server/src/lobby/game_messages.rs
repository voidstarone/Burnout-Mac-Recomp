//! Game-session lobby messages: finding, creating and leaving an online game.
//!
//! The game's matchmaking layer (0x00800800..0x00800E00) sends one of
//! `gcre`, `gjoi`, `gqwk`, `gsea`, `glea`, `gset` (command table 0x00A5D608)
//! and treats the reply as success when its code is zero. Anything else is an
//! error code, looked up per request in the table at 0x00A5D8E0; for `gqwk`
//! those include `nfnd` (no game found), `full`, `ugam` (unknown game) and
//! `ingm` (already in a game). What the player joined arrives afterwards as
//! pushes (`+mgm`, then `+ses` when the session starts), parsed at 0x00885380.

use super::fields::{FieldLimits, Fields};
use super::messages::{request_fields, MessageError};
use super::packet::{Packet, Tag};
use crate::games::{GameSettings, GameView};
use std::net::Ipv4Addr;

pub const GQWK: Tag = Tag::new(b"gqwk");
/// Create a game in GPS mode (`gcre` + 0xD00FE, 0x008830B0).
pub const GPSC: Tag = Tag::new(b"gpsc");
/// Leave the current game (`SET=0 FORCE=1` seen when quitting Freeburn);
/// sent by the session host.
pub const GDEL: Tag = Tag::new(b"gdel");
/// Leave the current game; sent by a player who is not the session host,
/// same body as `gdel`.
pub const GLEA: Tag = Tag::new(b"glea");
/// Matchmaking search; `CANCEL=1` stops one (seen after leaving a game).
pub const GSEA: Tag = Tag::new(b"gsea");
/// Change the game; the session host kicks a player with it (`KICK=`).
pub const GSET: Tag = Tag::new(b"gset");
/// Pushed by the server: the game the player is in (handler 0x00884400,
/// raised to the game as the `game` event).
pub const MGM: Tag = Tag::new(b"+mgm");

/// Error codes the game knows for game-session requests.
pub mod codes {
    use super::Tag;
    /// No game matched (`gqwk`).
    pub const NOT_FOUND: Tag = Tag::new(b"nfnd");
    /// Already in a game.
    pub const IN_GAME: Tag = Tag::new(b"ingm");
    /// Invalid parameters (`gpsc`).
    pub const INVALID: Tag = Tag::new(b"invp");
}

/// Longest value of any `gqwk` field. The game builds `USERPARAMS` from a
/// fixed pattern well under this.
const MAX_GQWK_VALUE_LEN: usize = 128;

/// `gqwk`: quick match. Captured body:
/// `GS0=0 GS1=0 GS2=2 GS3=1 GS4=7 GS5=0 FORCE_LEAVE=1
/// USERPARAMS=PASBS01?????,,,ff,,1000d,,,f40906ab USERFLAGS=0 GPS=1`.
/// `GSn` are the search criteria (game settings the match must have),
/// `USERPARAMS`/`USERFLAGS` the player's own entry in the game, and `GPS=1`
/// (key at 0x00AAE9F4, added when lobby +0x27D2 is set) asks for a game whose
/// host the server picks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GqwkRequest {
    /// `GS0`..`GS5`, in order; missing ones are `None`.
    pub criteria: [Option<u32>; 6],
    pub user_params: Vec<u8>,
    pub user_flags: u32,
    pub force_leave: bool,
    pub server_picks_host: bool,
}

impl GqwkRequest {
    const FIELDS: &'static [&'static str] =
        &["GS0", "GS1", "GS2", "GS3", "GS4", "GS5", "FORCE_LEAVE", "USERPARAMS", "USERFLAGS", "GPS"];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        for key in Self::FIELDS {
            if fields.get(key).is_some_and(|value| value.len() > MAX_GQWK_VALUE_LEN) {
                return Err(MessageError::BadField(key));
            }
        }
        let mut criteria = [None; 6];
        for (index, key) in ["GS0", "GS1", "GS2", "GS3", "GS4", "GS5"].into_iter().enumerate() {
            criteria[index] = optional_number(&fields, key)?;
        }
        let user_params = fields.get("USERPARAMS").unwrap_or_default();
        if !user_params.iter().all(u8::is_ascii_graphic) {
            return Err(MessageError::BadField("USERPARAMS"));
        }
        Ok(Self {
            criteria,
            user_params: user_params.to_vec(),
            user_flags: optional_number(&fields, "USERFLAGS")?.unwrap_or(0),
            force_leave: flag(&fields, "FORCE_LEAVE")?,
            server_picks_host: flag(&fields, "GPS")?,
        })
    }
}

/// `gpsc`: create a game whose host the server picks. Captured body:
/// `NAME=rat PASS= PARAMS=,,,d800b87 MINSIZE=2 MAXSIZE=9
/// CUSTFLAGS=413345024 SYSFLAGS=64 PRIV=0 SEED=0 FORCE_LEAVE=1
/// USERPARAMS=PUSCC01?????,,20ff,,1000a,,,f40906ab USERFLAGS=0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpscRequest {
    pub settings: GameSettings,
    pub user_params: Vec<u8>,
    pub user_flags: u32,
}

impl GpscRequest {
    const FIELDS: &'static [&'static str] = &[
        "NAME", "PASS", "PARAMS", "MINSIZE", "MAXSIZE", "CUSTFLAGS", "SYSFLAGS", "PRIV", "SEED", "FORCE_LEAVE",
        "USERPARAMS", "USERFLAGS",
    ];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        Ok(Self {
            settings: game_settings(&fields)?,
            user_params: graphic_text(&fields, "USERPARAMS", MAX_GQWK_VALUE_LEN)?,
            user_flags: optional_number(&fields, "USERFLAGS")?.unwrap_or(0),
        })
    }
}

/// Printable ASCII without spaces, at most `max` bytes; empty when absent.
fn graphic_text(fields: &Fields, key: &'static str, max: usize) -> Result<Vec<u8>, MessageError> {
    let value = fields.get(key).unwrap_or_default();
    if value.len() > max || !value.iter().all(u8::is_ascii_graphic) {
        return Err(MessageError::BadField(key));
    }
    Ok(value.to_vec())
}

/// The game settings `gpsc` and the settings form of `gset` both carry.
/// Lengths: what the game's record keeps (NAME 0x24, PARAMS 0x104 with the
/// terminator, 0x00885380).
fn game_settings(fields: &Fields) -> Result<GameSettings, MessageError> {
    let size = |key: &'static str| -> Result<u8, MessageError> {
        let value = optional_number(fields, key)?.ok_or(MessageError::MissingField(key))?;
        u8::try_from(value).map_err(|_| MessageError::BadField(key))
    };
    flag(fields, "FORCE_LEAVE")?;
    Ok(GameSettings {
        name: String::from_utf8(graphic_text(fields, "NAME", 0x23)?).expect("ASCII"),
        params: graphic_text(fields, "PARAMS", 0x103)?,
        min_size: size("MINSIZE")?,
        max_size: size("MAXSIZE")?,
        custom_flags: optional_number(fields, "CUSTFLAGS")?.unwrap_or(0),
        system_flags: optional_number(fields, "SYSFLAGS")?.unwrap_or(0),
        private: flag(fields, "PRIV")?,
        seed: optional_number(fields, "SEED")?.unwrap_or(0),
        password: graphic_text(fields, "PASS", 32)?,
    })
}

/// The server's own participant in every game (see `crate::games`): listed
/// first, named as `HOST`, skipped by the game because its persona starts
/// with `@`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerSeat {
    /// User ID given for it (`OPID0`); outside the range accounts use.
    pub user_id: u32,
    pub address: Ipv4Addr,
}

impl ServerSeat {
    fn persona(game: &GameView) -> String {
        format!("@brobot{}", game.id)
    }
}

/// `+mgm`: the game the player is in, as the record parser (0x00885380)
/// reads it. Participant 0 is the server's seat, then the players;
/// `GPSHOST` is the player running the session. One partition holds
/// everyone (`NUMPART=1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GamePush<'a> {
    pub game: &'a GameView,
    pub server: &'a ServerSeat,
}

impl GamePush<'_> {
    pub fn fields(&self) -> Fields {
        let game = self.game;
        let settings = &game.settings;
        let bot = ServerSeat::persona(game);
        let mut fields = Fields::new()
            .with("IDENT", game.id.to_string())
            .with("NAME", settings.name.as_str())
            .with("HOST", bot.as_str())
            .with("GPSHOST", game.session_host().persona.as_str())
            .with("PARAMS", settings.params.clone())
            .with("ROOM", "0")
            .with("CUSTFLAGS", settings.custom_flags.to_string())
            .with("SYSFLAGS", settings.system_flags.to_string())
            .with("COUNT", (game.players.len() + 1).to_string())
            .with("PRIV", u8::from(settings.private).to_string())
            .with("MINSIZE", settings.min_size.to_string())
            .with("MAXSIZE", settings.max_size.to_string())
            .with("NUMPART", "1")
            .with("PARTSIZE0", settings.max_size.to_string())
            .with("SEED", settings.seed.to_string());
        let seat = |fields: Fields, index: usize, id: u32, persona: &str, address: Ipv4Addr, local: Ipv4Addr, params: &[u8], flags: u32| {
            fields
                .with(&format!("OPID{index}"), id.to_string())
                .with(&format!("OPPO{index}"), persona)
                .with(&format!("ADDR{index}"), address.to_string())
                .with(&format!("LADDR{index}"), local.to_string())
                .with(&format!("OPPART{index}"), "0")
                .with(&format!("OPPARAM{index}"), params.to_vec())
                .with(&format!("OPFLAG{index}"), flags.to_string())
        };
        fields = seat(fields, 0, self.server.user_id, &bot, self.server.address, self.server.address, b"", 0);
        for (index, player) in game.players.iter().enumerate() {
            fields = seat(
                fields,
                index + 1,
                player.user_id.get(),
                &player.persona,
                player.address,
                player.local_address,
                &player.params,
                player.flags,
            );
        }
        fields
    }

    pub fn to_packet(&self) -> Packet {
        Packet::new(MGM, Tag::ZERO, self.fields().encode())
    }
}

/// The reply to a game-session request: code zero, or one of [`codes`]. The
/// game reads nothing from the body.
pub fn game_reply(command: Tag, code: Tag) -> Packet {
    Packet::new(command, code, Fields::new().encode())
}

/// A decimal number of at most 10 digits that fits in a `u32`.
fn optional_number(fields: &Fields, key: &'static str) -> Result<Option<u32>, MessageError> {
    let Some(value) = fields.get(key) else { return Ok(None) };
    if value.is_empty() || value.len() > 10 || !value.iter().all(u8::is_ascii_digit) {
        return Err(MessageError::BadField(key));
    }
    std::str::from_utf8(value).expect("digits").parse().map(Some).map_err(|_| MessageError::BadField(key))
}

/// `0` or `1`; absent is `false`.
fn flag(fields: &Fields, key: &'static str) -> Result<bool, MessageError> {
    match fields.get(key) {
        None | Some(b"0") => Ok(false),
        Some(b"1") => Ok(true),
        Some(_) => Err(MessageError::BadField(key)),
    }
}

/// `gdel` (session host) or `glea` (other players): leave the current
/// game. Captured body of both: `SET=0 FORCE=1`. The server leaves the player out of their game either
/// way; the fields only have to be 0 or 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GdelRequest;

impl GdelRequest {
    const FIELDS: &'static [&'static str] = &["SET", "FORCE"];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        for key in Self::FIELDS {
            flag(&fields, key)?;
        }
        Ok(Self)
    }
}

/// `gsea`: matchmaking search. Only `CANCEL=1` has been seen; the server
/// runs no searches (quick match answers at once), so there is nothing to
/// cancel and anything else is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GseaCancel;

impl GseaCancel {
    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, &["CANCEL"], limits)?;
        if flag(&fields, "CANCEL")? {
            Ok(Self)
        } else {
            Err(MessageError::BadField("CANCEL"))
        }
    }
}

/// `gset` with `KICK`: the session host removes a player. Captured body:
/// `KICK=bot1 KICK_REASON=3 KICK_SET=0`, sent about 9 s after the bot
/// joined without answering the game's peer connection requests (so 3 is
/// probably "did not connect"). The other form is [`GsetSettings`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GsetKick {
    /// Persona of the player to remove.
    pub persona: Vec<u8>,
    pub reason: u32,
}

impl GsetKick {
    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, &["KICK", "KICK_REASON", "KICK_SET"], limits)?;
        let persona = fields.get("KICK").ok_or(MessageError::MissingField("KICK"))?;
        if persona.is_empty() || persona.len() > 0x23 || !persona.iter().all(u8::is_ascii_graphic) {
            return Err(MessageError::BadField("KICK"));
        }
        optional_number(&fields, "KICK_SET")?;
        Ok(Self { persona: persona.to_vec(), reason: optional_number(&fields, "KICK_REASON")?.unwrap_or(0) })
    }
}

/// `gset` without `KICK`: the session host changes the game's settings.
/// Captured when the host pressed the button to leave a two-player Freeburn
/// game (PARAMS went from `,,,d800b87` to `,,,d900b87`): `NAME=rat PASS=
/// PARAMS=,,,d900b87 MINSIZE=2 MAXSIZE=9 CUSTFLAGS=413345024 SYSFLAGS=64
/// ROOM=0 IDENT=6 SESS=@brobot6-rat-6b172b80 PRIV=0 SEED=0 FORCE_LEAVE=1`.
/// The game waits for a zero reply before it goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GsetSettings {
    /// The game being changed (`IDENT`).
    pub game_id: u32,
    pub settings: GameSettings,
}

impl GsetSettings {
    const FIELDS: &'static [&'static str] = &[
        "NAME", "PASS", "PARAMS", "MINSIZE", "MAXSIZE", "CUSTFLAGS", "SYSFLAGS", "ROOM", "IDENT", "SESS", "PRIV", "SEED",
        "FORCE_LEAVE",
    ];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        let game_id = optional_number(&fields, "IDENT")?.ok_or(MessageError::MissingField("IDENT"))?;
        if optional_number(&fields, "ROOM")?.unwrap_or(0) != 0 {
            return Err(MessageError::BadField("ROOM"));
        }
        // SESS names the session (`@brobot<id>-<host>-<hex>`); only checked for form.
        graphic_text(&fields, "SESS", 0x3f)?;
        Ok(Self { game_id, settings: game_settings(&fields)? })
    }
}

/// The two `gset` forms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GsetRequest {
    Kick(GsetKick),
    Settings(GsetSettings),
}

impl GsetRequest {
    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        if Fields::parse(&packet.body, limits)?.get("KICK").is_some() {
            GsetKick::parse(packet, limits).map(Self::Kick)
        } else {
            GsetSettings::parse(packet, limits).map(Self::Settings)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPTURED_SETTINGS: &[u8] = b"NAME=rat\nPASS=\nPARAMS=,,,d900b87\nMINSIZE=2\nMAXSIZE=9\nCUSTFLAGS=413345024\nSYSFLAGS=64\nROOM=0\nIDENT=6\nSESS=@brobot6-rat-6b172b80\nPRIV=0\nSEED=0\nFORCE_LEAVE=1\n\0";

    #[test]
    fn parses_captured_settings_change() {
        let packet = Packet::new(GSET, Tag::ZERO, CAPTURED_SETTINGS.to_vec());
        let GsetRequest::Settings(change) = GsetRequest::parse(&packet, &FieldLimits::default()).unwrap() else {
            panic!("settings form expected");
        };
        assert_eq!(change.game_id, 6);
        assert_eq!(change.settings.params, b",,,d900b87");
        assert_eq!((change.settings.min_size, change.settings.max_size, change.settings.custom_flags), (2, 9, 413345024));
        let kick = Packet::new(GSET, Tag::ZERO, b"KICK=bot1\nKICK_REASON=3\nKICK_SET=0\n\0".to_vec());
        assert!(matches!(GsetRequest::parse(&kick, &FieldLimits::default()).unwrap(), GsetRequest::Kick(_)));
        let other_room = Packet::new(GSET, Tag::ZERO, b"NAME=a\nMINSIZE=2\nMAXSIZE=9\nROOM=1\nIDENT=6\n\0".to_vec());
        assert!(GsetRequest::parse(&other_room, &FieldLimits::default()).is_err());
    }

    #[test]
    fn parses_captured_kick() {
        let packet = Packet::new(GSET, Tag::ZERO, b"KICK=bot1\nKICK_REASON=3\nKICK_SET=0\n\0".to_vec());
        let kick = GsetKick::parse(&packet, &FieldLimits::default()).unwrap();
        assert_eq!((kick.persona.as_slice(), kick.reason), (&b"bot1"[..], 3));
        let settings = Packet::new(GSET, Tag::ZERO, b"PARAMS=x\n\0".to_vec());
        assert!(GsetKick::parse(&settings, &FieldLimits::default()).is_err());
    }

    /// The `gqwk` the game sent when the player picked online Freeburn.
    pub(crate) fn captured_gqwk() -> Packet {
        let body = b"GS0=0\nGS1=0\nGS2=2\nGS3=1\nGS4=7\nGS5=0\nFORCE_LEAVE=1\nUSERPARAMS=PASBS01?????,,,ff,,1000d,,,f40906ab\nUSERFLAGS=0\nGPS=1\n\0";
        Packet::new(GQWK, Tag::ZERO, body.to_vec())
    }

    #[test]
    fn parses_captured_quick_match() {
        let request = GqwkRequest::parse(&captured_gqwk(), &FieldLimits::default()).unwrap();
        assert_eq!(request.criteria, [Some(0), Some(0), Some(2), Some(1), Some(7), Some(0)]);
        assert_eq!(request.user_params, b"PASBS01?????,,,ff,,1000d,,,f40906ab");
        assert_eq!(request.user_flags, 0);
        assert!(request.force_leave && request.server_picks_host);
    }

    #[test]
    fn rejects_unknown_fields_and_bad_values() {
        let limits = FieldLimits::default();
        let with = |body: &[u8]| GqwkRequest::parse(&Packet::new(GQWK, Tag::ZERO, body.to_vec()), &limits);
        assert!(with(b"GS0=0\nHACK=1\n\0").is_err());
        assert!(with(b"GS0=x\n\0").is_err());
        assert!(with(b"GPS=2\n\0").is_err());
        assert!(with(b"USERFLAGS=99999999999\n\0").is_err());
        assert!(with(b"\0").is_ok());
    }

    /// The `gpsc` the game sent after `gqwk` found nothing.
    fn captured_gpsc() -> Packet {
        let body = b"NAME=rat\nPASS=\nPARAMS=,,,d800b87\nMINSIZE=2\nMAXSIZE=9\nCUSTFLAGS=413345024\nSYSFLAGS=64\nPRIV=0\nSEED=0\nFORCE_LEAVE=1\nUSERPARAMS=PUSCC01?????,,20ff,,1000a,,,f40906ab\nUSERFLAGS=0\n\0";
        Packet::new(GPSC, Tag::ZERO, body.to_vec())
    }

    #[test]
    fn parses_captured_create() {
        let request = GpscRequest::parse(&captured_gpsc(), &FieldLimits::default()).unwrap();
        let settings = &request.settings;
        assert_eq!((settings.name.as_str(), settings.params.as_slice()), ("rat", &b",,,d800b87"[..]));
        assert_eq!((settings.min_size, settings.max_size), (2, 9));
        assert_eq!((settings.custom_flags, settings.system_flags, settings.seed), (413345024, 64, 0));
        assert!(!settings.private && settings.password.is_empty());
        assert_eq!(request.user_params, b"PUSCC01?????,,20ff,,1000a,,,f40906ab");
        let limits = FieldLimits::default();
        let with = |body: &[u8]| GpscRequest::parse(&Packet::new(GPSC, Tag::ZERO, body.to_vec()), &limits);
        assert!(with(b"MINSIZE=2\nMAXSIZE=300\n\0").is_err());
        assert!(with(b"MAXSIZE=9\n\0").is_err(), "MINSIZE is required");
        assert!(with(b"MINSIZE=2\nMAXSIZE=9\nEXTRA=1\n\0").is_err());
    }

    #[test]
    fn game_push_lists_the_server_seat_then_the_players() {
        use crate::accounts::UserId;
        use crate::games::{GameDirectory, Player};
        let request = GpscRequest::parse(&captured_gpsc(), &FieldLimits::default()).unwrap();
        let creator = Player {
            user_id: UserId::new(1).unwrap(),
            persona: "rat".into(),
            address: Ipv4Addr::new(127, 0, 0, 1),
            local_address: Ipv4Addr::new(192, 168, 1, 2),
            params: request.user_params.clone(),
            flags: 0,
        };
        let game = GameDirectory::default().create(creator, request.settings).unwrap();
        let server = ServerSeat { user_id: 0x7fff_0000, address: Ipv4Addr::LOCALHOST };
        let push = GamePush { game: &game, server: &server }.to_packet();
        assert_eq!(push.command, MGM);
        let fields = Fields::parse(&push.body, &FieldLimits::default()).unwrap();
        assert_eq!(fields.get("HOST"), Some(&b"@brobot1"[..]));
        assert_eq!(fields.get("GPSHOST"), Some(&b"rat"[..]));
        assert_eq!(fields.get("COUNT"), Some(&b"2"[..]));
        assert_eq!(fields.get("OPPO0"), Some(&b"@brobot1"[..]));
        assert_eq!(fields.get("OPPO1"), Some(&b"rat"[..]));
        assert_eq!(fields.get("LADDR1"), Some(&b"192.168.1.2"[..]));
        assert_eq!(fields.get("OPPARAM1"), Some(&b"PUSCC01?????,,20ff,,1000a,,,f40906ab"[..]));
    }

    #[test]
    fn reply_carries_the_code() {
        let reply = game_reply(GQWK, codes::NOT_FOUND);
        assert_eq!((reply.command, reply.code, reply.body.as_slice()), (GQWK, codes::NOT_FOUND, &[0u8][..]));
    }

    #[test]
    fn parses_gdel_and_gsea_cancel() {
        let limits = FieldLimits::default();
        assert_eq!(GdelRequest::parse(&Packet::new(GDEL, Tag::ZERO, b"SET=0\nFORCE=1\n\0".to_vec()), &limits), Ok(GdelRequest));
        assert!(GdelRequest::parse(&Packet::new(GDEL, Tag::ZERO, b"SET=2\n\0".to_vec()), &limits).is_err());
        assert_eq!(GseaCancel::parse(&Packet::new(GSEA, Tag::ZERO, b"CANCEL=1\n\0".to_vec()), &limits), Ok(GseaCancel));
        assert!(GseaCancel::parse(&Packet::new(GSEA, Tag::ZERO, b"GS0=1\n\0".to_vec()), &limits).is_err());
    }
}
