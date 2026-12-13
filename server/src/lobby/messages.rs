//! Typed lobby messages, built from and into [`Packet`]s.
//!
//! Each request type knows exactly which fields it accepts; a field it does not
//! know is an error, not something to ignore (docs/ONLINE-SECURITY.md, rule 10).

use super::fields::{percent_decode, FieldError, FieldLimits, Fields};
use super::packet::{Packet, Tag};
use crate::accounts::{AccountName, CompanionSlot};
use crate::login_tokens::LoginToken;
use crate::news::NewsLink;
use std::fmt;
use std::net::Ipv4Addr;

pub const TIC: Tag = Tag::new(b"@tic");
pub const DIR: Tag = Tag::new(b"@dir");
pub const ADDR: Tag = Tag::new(b"addr");
pub const SKEY: Tag = Tag::new(b"skey");
pub const NEWS: Tag = Tag::new(b"news");
pub const SELE: Tag = Tag::new(b"sele");
pub const ACCT: Tag = Tag::new(b"acct");
pub const AUTH: Tag = Tag::new(b"auth");
pub const PERS: Tag = Tag::new(b"pers");
pub const FGET: Tag = Tag::new(b"fget");
pub const USLD: Tag = Tag::new(b"usld");
pub const USSV: Tag = Tag::new(b"ussv");
pub const SLST: Tag = Tag::new(b"slst");
pub const RENT: Tag = Tag::new(b"rent");
pub const PING: Tag = Tag::new(b"~png");
pub const FUPR: Tag = Tag::new(b"fupr");
pub const HCHK: Tag = Tag::new(b"hchk");
/// Pushed by the server, not a reply: a user's lobby record.
pub const WHO: Tag = Tag::new(b"+who");

/// Why a packet is not a valid message of its type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageError {
    Fields(FieldError),
    UnexpectedCode(Tag),
    UnknownField(String),
    MissingField(&'static str),
    BadField(&'static str),
}

impl From<FieldError> for MessageError {
    fn from(error: FieldError) -> Self {
        MessageError::Fields(error)
    }
}

impl fmt::Display for MessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MessageError::Fields(error) => error.fmt(f),
            MessageError::UnexpectedCode(code) => write!(f, "unexpected code {code}"),
            MessageError::UnknownField(key) => write!(f, "unknown field {key}"),
            MessageError::MissingField(key) => write!(f, "missing field {key}"),
            MessageError::BadField(key) => write!(f, "invalid value in field {key}"),
        }
    }
}

impl std::error::Error for MessageError {}

/// Takes the fields of a request, checking that the code is zero and that
/// every key is one of `allowed`.
pub(crate) fn request_fields(packet: &Packet, allowed: &[&str], limits: &FieldLimits) -> Result<Fields, MessageError> {
    if packet.code != Tag::ZERO {
        return Err(MessageError::UnexpectedCode(packet.code));
    }
    let fields = Fields::parse(&packet.body, limits)?;
    if let Some(unknown) = fields.keys().find(|key| !allowed.contains(key)) {
        return Err(MessageError::UnknownField(unknown.to_owned()));
    }
    Ok(fields)
}

pub(crate) fn required<'a>(fields: &'a Fields, key: &'static str) -> Result<&'a [u8], MessageError> {
    fields.get(key).ok_or(MessageError::MissingField(key))
}

/// Printable ASCII only, for fields that are plain text.
pub(crate) fn text(fields: &Fields, key: &'static str) -> Result<String, MessageError> {
    let value = required(fields, key)?;
    if value.iter().all(|&b| (0x20..0x7f).contains(&b)) {
        Ok(String::from_utf8(value.to_vec()).expect("ASCII"))
    } else {
        Err(MessageError::BadField(key))
    }
}

/// `@tic`: the client announces the stream cipher it wants. The body is a
/// bare NUL-terminated name, not a field list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tic {
    pub cipher: TicCipher,
}

/// Ciphers the server understands. Only the one the game sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TicCipher {
    Rc4Md5V2,
}

impl TryFrom<&Packet> for Tic {
    type Error = MessageError;

    fn try_from(packet: &Packet) -> Result<Self, MessageError> {
        if packet.code != Tag::ZERO {
            return Err(MessageError::UnexpectedCode(packet.code));
        }
        match packet.body.as_slice() {
            b"RC4+MD5-V2\0" => Ok(Tic { cipher: TicCipher::Rc4Md5V2 }),
            _ => Err(MessageError::BadField("cipher")),
        }
    }
}

/// `@dir`: the client asks the redirector which lobby server to use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirRequest {
    /// Obfuscated game version string, kept as received.
    pub version: Vec<u8>,
    pub sku: String,
    pub slus: String,
    pub sdk_version: String,
    pub build_date: String,
}

impl DirRequest {
    const FIELDS: &'static [&'static str] = &["VERS", "SKU", "SLUS", "SDKVERS", "BUILDDATE"];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        Ok(Self {
            version: required(&fields, "VERS")?.to_vec(),
            sku: text(&fields, "SKU")?,
            slus: text(&fields, "SLUS")?,
            sdk_version: text(&fields, "SDKVERS")?,
            build_date: text(&fields, "BUILDDATE")?,
        })
    }
}

/// Reply to `@dir`: where the lobby server is, and the session the client
/// presents to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirReply {
    pub address: Ipv4Addr,
    pub port: u16,
    pub session: u32,
    pub mask: [u8; 16],
}

impl DirReply {
    pub fn to_packet(&self) -> Packet {
        let mask: String = self.mask.iter().map(|b| format!("{b:02x}")).collect();
        let fields = Fields::new()
            .with("ADDR", self.address.to_string())
            .with("PORT", self.port.to_string())
            .with("SESS", self.session.to_string())
            .with("MASK", mask);
        Packet::new(DIR, Tag::ZERO, fields.encode())
    }
}

/// `addr`: the client reports the address and port it sees for itself. The
/// server only checks the form; it uses the connection's real peer address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddrRequest {
    pub address: Ipv4Addr,
    pub port: u16,
}

impl AddrRequest {
    const FIELDS: &'static [&'static str] = &["ADDR", "PORT"];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        Ok(Self {
            address: text(&fields, "ADDR")?.parse().map_err(|_| MessageError::BadField("ADDR"))?,
            port: text(&fields, "PORT")?.parse().map_err(|_| MessageError::BadField("PORT"))?,
        })
    }
}

/// Longest key accepted in `skey`, in bytes. The game's is 10 ("Public Key").
pub const MAX_SKEY_LEN: usize = 32;
/// Length of the key the server sends back; the game stores at most 16 bytes.
pub const SERVER_SKEY_LEN: usize = 16;

/// `skey`: the client's key, sent as `SKEY=$` and hex digits. The game sends
/// the constant "Public Key" (code at 0x0085E9D0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkeyRequest {
    pub key: Vec<u8>,
}

impl SkeyRequest {
    const FIELDS: &'static [&'static str] = &["SKEY"];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        let key = decode_dollar_hex(required(&fields, "SKEY")?).ok_or(MessageError::BadField("SKEY"))?;
        if key.is_empty() || key.len() > MAX_SKEY_LEN {
            return Err(MessageError::BadField("SKEY"));
        }
        Ok(Self { key })
    }
}

/// Reply to `skey`. The game (0x0087D69A) decodes `SKEY` into a 16-byte
/// buffer; the optional `DP` field is not sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkeyReply {
    pub key: [u8; SERVER_SKEY_LEN],
}

impl SkeyReply {
    pub fn to_packet(&self) -> Packet {
        Packet::new(SKEY, Tag::ZERO, Fields::new().with("SKEY", encode_dollar_hex(&self.key)).encode())
    }
}

/// `news`: the client asks for a named document: the client configuration
/// at connection time, or a numbered item (`NAME=8` after login, on a
/// connection of its own).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewsRequest {
    ClientConfig,
    /// 0 to 9: the reply command is `new` and the digit.
    Item(u8),
}

impl NewsRequest {
    const FIELDS: &'static [&'static str] = &["NAME"];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        match required(&fields, "NAME")? {
            b"client.cfg" => Ok(NewsRequest::ClientConfig),
            &[digit @ b'0'..=b'9'] => Ok(NewsRequest::Item(digit - b'0')),
            _ => Err(MessageError::BadField("NAME")),
        }
    }
}

/// Reply to `news NAME=client.cfg`. The game (0x0087C290) keeps the body as
/// its client configuration and reads `QOS_PORT` and `QOS_LOBBY` from it,
/// both optional; then it reports the lobby connection as up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientConfigReply {
    pub fields: Fields,
}

impl ClientConfigReply {
    pub fn to_packet(&self) -> Packet {
        Packet::new(NEWS, Tag::ZERO, self.fields.encode())
    }
}

/// Where the game finds the buddy (friends and presence) server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuddyTarget {
    pub address: Ipv4Addr,
    pub port: u16,
}

/// Reply to a numbered `news` item. The lobby matches a reply to the oldest
/// pending request by header command (0x0087BF30), so the command stays
/// `news`; the item callback (0x00803660) then wants `new<digit>` in the code
/// field. An empty body means "not found" (`nfnd`), any other is read as
/// fields into the item's settings, unknown keys ignored.
///
/// Item 8 holds the online settings (read from the store at +0x7D0). After it
/// arrives the game connects to `BUDDY_SERVER`:`BUDDY_PORT` (0x00803080,
/// called from 0x0080AF50); without them it reports the servers unavailable.
///
/// The news text is not in the item: `NEWS_URL` names a page the game
/// fetches over HTTP when its news screen asks for it (UI message 0x127,
/// 0x00668C10; URL chosen by 0x00802CD0, used as a printf format, so it must
/// hold no `%`). Without it the game falls back to a dead EA address.
/// `NEWS_DATE` (a number, 0x0085F160) marks the news as new while it is at
/// least the `LAST` of the `pers` reply (0x008030E0, see [`PersReply`]).
/// Other keys read here (ETOKEN_URL, GPS_REGIONS, CHAL_SKEY, ROAD_RULES_SKEY,
/// ROAD_RULES_RESET_DATE, TELE_DISABLE, FEVER_CARRIERS, TOS_URL,
/// LIVE_NEWS_URL, LIVE_NEWS2_URL) have defaults and are not sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewsItemReply<'a> {
    pub item: u8,
    pub buddy: BuddyTarget,
    pub news: Option<&'a NewsLink>,
}

impl NewsItemReply<'_> {
    /// The item holding the online settings.
    pub const SETTINGS: u8 = 8;

    pub fn to_packet(&self) -> Packet {
        assert!(self.item <= 9, "news items are single digits");
        let code = Tag::new(&[b'n', b'e', b'w', b'0' + self.item]);
        let fields = if self.item == Self::SETTINGS {
            let fields = Fields::new()
                .with("BUDDY_SERVER", self.buddy.address.to_string())
                .with("BUDDY_PORT", self.buddy.port.to_string());
            match self.news {
                Some(news) => fields.with("NEWS_URL", news.url()).with("NEWS_DATE", news.date().to_string()),
                None => fields,
            }
        } else {
            Fields::new().with("SERVER", "paradise-server")
        };
        Packet::new(NEWS, code, fields.encode())
    }
}

/// `fget TAG=F`: the friends list (reply: [`super::friend_messages::FriendListReply`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FgetRequest {
    pub tag: String,
}

impl FgetRequest {
    const FIELDS: &'static [&'static str] = &["TAG"];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        let tag = required(&fields, "TAG")?;
        if tag.is_empty() || tag.len() > 8 || !tag.iter().all(u8::is_ascii_uppercase) {
            return Err(MessageError::BadField("TAG"));
        }
        Ok(Self { tag: String::from_utf8(tag.to_vec()).expect("ASCII") })
    }
}

/// `sele`: the client says which lobby updates it wants (games, rooms, users,
/// messages, stats, ...). The meaning of most fields is not known yet, so they
/// are kept by name. Every field is a decimal number except `MESGTYPES`,
/// which is a number at sign-in and a list of message-type letters (`GPY`)
/// in the `sele` sent on entering a game, alongside `INGAME=1` and `ASYNC`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeleRequest {
    /// Field name and its checked value, in the order of [`Self::FIELDS`].
    pub selections: Vec<(&'static str, String)>,
}

impl SeleRequest {
    const FIELDS: &'static [&'static str] = &[
        "INGAME", "MYGAME", "GAMES", "ROOMS", "USERS", "MESGS", "MESGTYPES", "STATS", "RANKS", "USERSETS", "ASYNC",
    ];
    /// Longest value: ten digits, or a short list of type letters.
    const MAX_VALUE_LEN: usize = 10;

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        let mut selections = Vec::new();
        for &key in Self::FIELDS {
            let Some(value) = fields.get(key) else { continue };
            let number = value.iter().all(u8::is_ascii_digit) && String::from_utf8_lossy(value).parse::<u32>().is_ok();
            let letters = key == "MESGTYPES" && value.iter().all(u8::is_ascii_uppercase);
            if value.is_empty() || value.len() > Self::MAX_VALUE_LEN || !(number || letters) {
                return Err(MessageError::BadField(key));
            }
            selections.push((key, String::from_utf8(value.to_vec()).expect("ASCII")));
        }
        Ok(Self { selections })
    }

    /// A numeric selection, if present.
    pub fn get(&self, key: &str) -> Option<u32> {
        self.selections.iter().find(|(k, _)| *k == key).and_then(|(_, v)| v.parse().ok())
    }
}

/// Reply to `sele`: the selections accepted, echoed back. The game
/// (0x0087D94F) reads only `MORE`, `SLOTS` and `STATS`, all optional numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeleReply {
    pub accepted: SeleRequest,
}

impl SeleReply {
    pub fn to_packet(&self) -> Packet {
        let fields = self
            .accepted
            .selections
            .iter()
            .fold(Fields::new(), |fields, (key, value)| fields.with(key, value.as_str()))
            .with("MORE", "0");
        Packet::new(SELE, Tag::ZERO, fields.encode())
    }
}

/// `acct`: the sign-up form. Only the name and the encoded password are
/// kept; the other fields are checked for form and dropped, so no e-mail
/// address, birth date or gender is held by the server.
#[derive(Clone, PartialEq, Eq)]
pub struct AcctRequest {
    /// Not yet validated as an account name: that is the account store's rule.
    pub name: Vec<u8>,
    /// `~` and the encoded password, percent-decoded.
    pub encoded_password: Vec<u8>,
}

impl std::fmt::Debug for AcctRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcctRequest").field("name", &String::from_utf8_lossy(&self.name)).finish_non_exhaustive()
    }
}

impl AcctRequest {
    const FIELDS: &'static [&'static str] = &[
        "VERS", "SKU", "SLUS", "SDKVERS", "BUILDDATE", "MAIL", "GEND", "SPAM", "BORN", "FROM", "LANG", "LOGD", "ENTL",
        "NAME", "MAC", "PASS",
    ];
    const MAX_MAIL_LEN: usize = 64;

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        let check = |key: &'static str, valid: &dyn Fn(&[u8]) -> bool| -> Result<(), MessageError> {
            let value = required(&fields, key)?;
            if valid(value) {
                Ok(())
            } else {
                Err(MessageError::BadField(key))
            }
        };
        let letters = |n: usize| move |v: &[u8]| v.len() == n && v.iter().all(u8::is_ascii_uppercase);
        check("MAIL", &|v| {
            v.len() <= Self::MAX_MAIL_LEN
                && v.iter().filter(|&&b| b == b'@').count() == 1
                && v.iter().all(|b| b.is_ascii_graphic())
                && !v.starts_with(b"@")
                && !v.ends_with(b"@")
        })?;
        check("GEND", &|v| v == b"M" || v == b"F")?;
        check("SPAM", &|v| v.len() == 2 && v.iter().all(|&b| b == b'Y' || b == b'N'))?;
        check("BORN", &|v| v.len() == 8 && v.iter().all(u8::is_ascii_digit))?;
        check("FROM", &letters(2))?;
        check("LANG", &letters(2))?;
        check("ENTL", &|v| !v.is_empty() && v.len() <= 4 && v.iter().all(u8::is_ascii_digit))?;
        check("MAC", &|v| v.len() == 13 && v[0] == b'$' && v[1..].iter().all(u8::is_ascii_hexdigit))?;
        check("LOGD", &|v| percent_decode(v).is_some())?;
        check("NAME", &|v| v.iter().all(|b| b.is_ascii_graphic()))?;
        for key in ["SKU", "SLUS", "SDKVERS", "BUILDDATE"] {
            text(&fields, key)?;
        }
        required(&fields, "VERS")?;
        let encoded_password = percent_decode(required(&fields, "PASS")?).ok_or(MessageError::BadField("PASS"))?;
        Ok(Self { name: required(&fields, "NAME")?.to_vec(), encoded_password })
    }
}

/// Reply to `acct`. Success has code zero and the name; failures have an EA
/// lobby error code and no body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcctReply {
    Created { name: String },
    /// `dupl`: the name is taken (or reserved).
    NameTaken,
    /// `bnam`: the name breaks the server's naming rules.
    BadName,
    /// `bpas`: the password could not be decoded.
    BadPassword,
}

impl AcctReply {
    pub fn to_packet(&self) -> Packet {
        match self {
            AcctReply::Created { name } => Packet::new(ACCT, Tag::ZERO, Fields::new().with("NAME", name.as_str()).encode()),
            AcctReply::NameTaken => Packet::new(ACCT, Tag::new(b"dupl"), Fields::new().encode()),
            AcctReply::BadName => Packet::new(ACCT, Tag::new(b"bnam"), Fields::new().encode()),
            AcctReply::BadPassword => Packet::new(ACCT, Tag::new(b"bpas"), Fields::new().encode()),
        }
    }
}

/// `auth`: log in. The game sends the sign-up fields again (possibly empty);
/// only the credentials are used, the rest only has to be printable text.
/// The request builder (0x007FF090) sends `NAME` and `PASS` when the player
/// typed them, and `TOKEN` instead when it has a saved "remember me" token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthRequest {
    pub credentials: Credentials,
}

/// How an `auth` proves the account. Secrets are not shown by `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub enum Credentials {
    Password {
        name: Vec<u8>,
        /// `~` and the encoded password, percent-decoded.
        encoded_password: Vec<u8>,
    },
    /// A token from an earlier `auth` reply (crate::login_tokens).
    Token(LoginToken),
    /// `TOKEN=<owner's token>-<slot>[-<name>]`: sign in as the owner's
    /// companion account for that slot (split screen), named `name` when
    /// given and free. The split-screen launcher writes this into the extra
    /// player's saved token; the reply's token replaces it with the
    /// companion's own.
    Companion { owner_token: LoginToken, slot: CompanionSlot, name: Option<AccountName> },
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Credentials::Password { name, .. } => {
                f.debug_struct("Password").field("name", &String::from_utf8_lossy(name)).finish_non_exhaustive()
            }
            Credentials::Token(token) => f.debug_tuple("Token").field(token).finish(),
            Credentials::Companion { owner_token, slot, name } => f
                .debug_struct("Companion")
                .field("owner_token", owner_token)
                .field("slot", slot)
                .field("name", &name.as_ref().map(AccountName::as_str))
                .finish(),
        }
    }
}

impl AuthRequest {
    const FIELDS: &'static [&'static str] = &[
        "VERS", "SKU", "SLUS", "SDKVERS", "BUILDDATE", "NAME", "MAIL", "GEND", "SPAM", "BORN", "FROM", "LANG", "LOGD",
        "ENTL", "MAC", "PASS", "TOKEN",
    ];
    const MAX_OTHER_LEN: usize = 128;

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        for key in Self::FIELDS.iter().filter(|k| !matches!(**k, "VERS" | "NAME" | "PASS" | "TOKEN")) {
            if let Some(value) = fields.get(key) {
                if value.len() > Self::MAX_OTHER_LEN || !value.iter().all(|b| (0x20..0x7f).contains(b)) {
                    return Err(MessageError::BadField(key));
                }
            }
        }
        if let Some(token) = fields.get("TOKEN").filter(|token| !token.is_empty()) {
            let credentials = Self::parse_token(token).ok_or(MessageError::BadField("TOKEN"))?;
            return Ok(Self { credentials });
        }
        let name = required(&fields, "NAME")?;
        if !name.iter().all(u8::is_ascii_graphic) {
            return Err(MessageError::BadField("NAME"));
        }
        let encoded_password = percent_decode(required(&fields, "PASS")?).ok_or(MessageError::BadField("PASS"))?;
        Ok(Self { credentials: Credentials::Password { name: name.to_vec(), encoded_password } })
    }

    /// A saved token, or a companion request: a token, `-`, a slot digit
    /// and optionally `-` and the companion's name.
    fn parse_token(text: &[u8]) -> Option<Credentials> {
        if text.len() <= LoginToken::TEXT_LEN {
            return LoginToken::parse(text).map(Credentials::Token);
        }
        let (token, request) = text.split_at(LoginToken::TEXT_LEN);
        let (slot, name) = match request {
            [b'-', slot] => (*slot, None),
            [b'-', slot, b'-', name @ ..] => (*slot, Some(AccountName::parse(name).ok()?)),
            _ => return None,
        };
        Some(Credentials::Companion {
            owner_token: LoginToken::parse(token)?,
            slot: CompanionSlot::new(slot.checked_sub(b'0')?)?,
            name,
        })
    }
}

/// Reply to `auth`. The game (0x0087D769) keeps `NAME`, `ADDR` and the whole
/// body; `PERSONAS` (comma-separated, up to 4 of up to 32 characters) is read
/// from it later (0x0087FFB0), and `TOKEN` (0x00803040) by the sign-in flow,
/// which hands it to the front end to save when "remember me" is ticked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthReply {
    LoggedIn { name: String, address: Option<Ipv4Addr>, personas: Vec<String>, token: Option<LoginToken> },
    /// `pass`: wrong name or password, or too many attempts. One code for all,
    /// so the reply does not tell which names exist.
    Refused,
}

impl AuthReply {
    pub fn to_packet(&self) -> Packet {
        match self {
            AuthReply::LoggedIn { name, address, personas, token } => {
                let mut fields = Fields::new().with("NAME", name.as_str());
                if let Some(address) = address {
                    fields = fields.with("ADDR", address.to_string());
                }
                let mut fields = fields.with("PERSONAS", personas.join(","));
                if let Some(token) = token {
                    fields = fields.with("TOKEN", token.to_hex());
                }
                Packet::new(AUTH, Tag::ZERO, fields.encode())
            }
            AuthReply::Refused => Packet::new(AUTH, Tag::new(b"pass"), Fields::new().encode()),
        }
    }
}

/// `pers`: pick one of the personas `auth` listed. Also carries `LOGD`, `MAC`
/// and `CDEV`, which are checked to be short printable text and dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersRequest {
    pub persona: Vec<u8>,
}

impl PersRequest {
    const FIELDS: &'static [&'static str] = &["PERS", "LOGD", "MAC", "CDEV"];
    const MAX_OTHER_LEN: usize = 128;

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        for key in ["LOGD", "MAC", "CDEV"] {
            if let Some(value) = fields.get(key) {
                if value.len() > Self::MAX_OTHER_LEN || !value.iter().all(|b| (0x20..0x7f).contains(b)) {
                    return Err(MessageError::BadField(key));
                }
            }
        }
        let persona = required(&fields, "PERS")?;
        if !persona.iter().all(u8::is_ascii_graphic) {
            return Err(MessageError::BadField("PERS"));
        }
        Ok(Self { persona: persona.to_vec() })
    }
}

/// Reply to `pers`. The game (0x0087D84A) keeps `PERS` (up to 20
/// characters), `LKEY` (up to 64) and optionally `IDLE`, which is left out so
/// the game keeps its own idle timeout.
///
/// The whole body stays in the online store (+0x350), where the game later
/// reads `LAST` (a number, 0x0085F160; absent or 0 reads as 1):
/// - `LAST == 1` means "first sign-in" (0x007FF7E0, byte +0x414 of UI message
///   0x31); the front end (0x005EBC10) then opens the EA account introduction
///   (0x005EACB0, `ONLINE_LOGIN_NUCLEUS_NEW_ACCOUNT_INTRO`/`..._EXISTING_...`),
///   the "Welcome" popup. Without `LAST` it opened after every sign-in.
/// - the news counts as new while `NEWS_DATE >= LAST` (0x008030E0, byte +0x415).
#[derive(Clone, PartialEq, Eq)]
pub struct PersReply {
    pub persona: String,
    /// `LAST`, Unix seconds; raised to [`Self::NOT_FIRST_SIGN_IN`] if lower.
    pub last_sign_in: u64,
    /// Random key for this connection's login (rule 7); never reused.
    pub lobby_key: [u8; 16],
    /// This connection's relay ticket (`crate::relay`), as `RELAY`. The game
    /// ignores the key; the port's runtime reads it from the lobby stream.
    pub relay_ticket: [u8; 16],
}

impl std::fmt::Debug for PersReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersReply").field("persona", &self.persona).finish_non_exhaustive()
    }
}

impl PersReply {
    /// The lowest `LAST` the game does not take for a first sign-in.
    pub const NOT_FIRST_SIGN_IN: u64 = 2;

    pub fn to_packet(&self) -> Packet {
        let key: String = self.lobby_key.iter().map(|b| format!("{b:02x}")).collect();
        let ticket: String = self.relay_ticket.iter().map(|b| format!("{b:02x}")).collect();
        let last = self.last_sign_in.max(Self::NOT_FIRST_SIGN_IN);
        let fields = Fields::new()
            .with("PERS", self.persona.as_str())
            .with("LKEY", key)
            .with("RELAY", ticket)
            .with("LAST", last.to_string());
        Packet::new(PERS, Tag::ZERO, fields.encode())
    }
}

/// `+who`: the logged-in user's own lobby record, pushed right after the
/// `pers` reply. The game (handler 0x00885090, parser 0x00885D70) copies it to
/// lobby +0x17E8; the online sign-in flow (state 8, 0x00654BD0) waits until
/// the user ID there (`I`) is non-zero. The other keys it reads (F, P, S, X,
/// G, AT, CL, LV, MD, R, US, HW, RP, LO, CI, ...) default when absent and are
/// not sent: in particular no address (`A`, `LA`).
///
/// `G` is the game the user is in (record +0x1B4). The game manager accepts
/// a `+mgm` only when its `IDENT` equals that value (0x00882D63), so the
/// server pushes a fresh `+who` with `G` before each `+mgm`, and with no `G`
/// once the user has left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhoPush {
    pub user_id: u32,
    pub persona: String,
    pub game: Option<u32>,
}

impl WhoPush {
    pub fn to_packet(&self) -> Packet {
        let mut fields = Fields::new().with("I", self.user_id.to_string()).with("N", self.persona.as_str());
        if let Some(game) = self.game {
            fields = fields.with("G", game.to_string());
        }
        Packet::new(WHO, Tag::ZERO, fields.encode())
    }
}

/// Longest settings text the game keeps (0x00883610 copies at most 0x7D1
/// bytes, terminator included).
pub const MAX_SETTINGS_LEN: usize = 0x7d0;

/// A user's settings body as the game sends and loads it: a field list (any
/// keys, the game owns them) of at most [`MAX_SETTINGS_LEN`] bytes of text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserSettings(Vec<u8>);

impl UserSettings {
    pub fn empty() -> Self {
        Self(vec![0])
    }

    /// Checks a stored or received body.
    pub fn parse(body: &[u8], limits: &FieldLimits) -> Result<Self, MessageError> {
        if body.len() > MAX_SETTINGS_LEN + 1 {
            return Err(MessageError::BadField("settings"));
        }
        Fields::parse(body, limits)?;
        Ok(Self(body.to_vec()))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// `usld`: the client loads its settings. The body has no fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsldRequest;

impl UsldRequest {
    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        request_fields(packet, &[], limits)?;
        Ok(Self)
    }
}

/// Reply to `usld`. With code 0 the game (0x00883610) keeps the body as the
/// settings text; anything else would mean "no settings".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsldReply {
    pub settings: UserSettings,
}

impl UsldReply {
    pub fn to_packet(&self) -> Packet {
        Packet::new(USLD, Tag::ZERO, self.settings.as_bytes().to_vec())
    }
}

/// `ussv`: the client saves its settings; the body is the settings text
/// (0x008837F0 sends the buffer the `usld` reply filled).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UssvRequest {
    pub settings: UserSettings,
}

impl UssvRequest {
    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        if packet.code != Tag::ZERO {
            return Err(MessageError::UnexpectedCode(packet.code));
        }
        Ok(Self { settings: UserSettings::parse(&packet.body, limits)? })
    }
}

/// Reply to `ussv`: code 0 is success (0x00802270).
pub fn ussv_reply() -> Packet {
    Packet::new(USSV, Tag::ZERO, vec![0])
}

/// `slst`: the client asks for the list of stats views (leaderboards).
/// `LOC` is the client's locale, percent-encoded (`%00%00%00%00` seen).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlstRequest;

impl SlstRequest {
    const FIELDS: &'static [&'static str] = &["LOC"];
    const MAX_LOC_LEN: usize = 32;

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        if let Some(loc) = fields.get("LOC") {
            if loc.len() > Self::MAX_LOC_LEN || !loc.iter().all(u8::is_ascii_graphic) {
                return Err(MessageError::BadField("LOC"));
            }
        }
        Ok(Self)
    }
}

/// `fupr`: the player's presence for friends (builder 0x008058F0), sent on
/// entering a game (`PRES=1 JOIN=1`: online, and friends may join). `PRES`
/// is the game's presence number, `JOIN` a flag. The reply is code 0
/// (0x00805230); the server passes the presence on to the player's friends
/// (`+fup`, [`super::friend_messages::PresencePush`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FuprRequest {
    pub presence: u16,
    pub joinable: bool,
}

impl FuprRequest {
    const FIELDS: &'static [&'static str] = &["PRES", "JOIN"];
    const MAX_PRESENCE_LEN: usize = 5;

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, Self::FIELDS, limits)?;
        let presence = match fields.get("PRES") {
            None => 0,
            Some(value)
                if !value.is_empty()
                    && value.len() <= Self::MAX_PRESENCE_LEN
                    && value.iter().all(u8::is_ascii_digit) =>
            {
                String::from_utf8_lossy(value).parse().map_err(|_| MessageError::BadField("PRES"))?
            }
            Some(_) => return Err(MessageError::BadField("PRES")),
        };
        let joinable = match fields.get("JOIN") {
            None | Some(b"0") => false,
            Some(b"1") => true,
            Some(_) => return Err(MessageError::BadField("JOIN")),
        };
        Ok(Self { presence, joinable })
    }

    pub fn reply(&self) -> Packet {
        Packet::new(FUPR, Tag::ZERO, vec![0])
    }
}

/// `hchk`: sent with no fields right after entering a game. The game's
/// reply handler (0x006838C0, branch 0x0068398D) reads up to eight optional
/// 4-byte values `HASH0`..`HASH7` and counts code 0 as success. What the
/// hashes are checked against is not known yet, so none are sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HchkRequest;

impl HchkRequest {
    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        request_fields(packet, &[], limits)?;
        Ok(Self)
    }

    pub fn reply(&self) -> Packet {
        Packet::new(HCHK, Tag::ZERO, vec![0])
    }
}

/// Stats requests the game's own handler (0x006838C0) answers: Road Rules
/// leaderboards (`rrlc` list, `rrgt` get, `rrup` upload), ratings (`gelo`),
/// and `evup`, `ocup`, `pent`. No stats are kept yet, so each gets code 0
/// and an empty body, which the game reads as "no entries": `rrlc`/`rrgt`
/// replies are token lists (strtok, 0x00683AA5) and empty yields none; the
/// `gelo` ratings default to 0. Uploads are not stored: results need the
/// checks of docs/ONLINE-SECURITY.md (rules 14-16) first. `rvup` (rivals
/// update, `RIVAL0=,,,,,,,,,,,,<persona>`) is sent by both players when one
/// leaves a game; rivals are not kept yet either.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatsRequest {
    pub command: Tag,
}

impl StatsRequest {
    pub const COMMANDS: [Tag; 8] = [
        Tag::new(b"rvup"),
        Tag::new(b"rrlc"),
        Tag::new(b"rrgt"),
        Tag::new(b"rrup"),
        Tag::new(b"gelo"),
        Tag::new(b"evup"),
        Tag::new(b"ocup"),
        Tag::new(b"pent"),
    ];
    /// Fields seen per command; a command not listed has not been captured
    /// yet and is accepted with any fields (still under the field limits).
    const KNOWN_FIELDS: &'static [(Tag, &'static [&'static str])] = &[(Tag::new(b"rrlc"), &["SKEY", "NUM", "IDX", "SET"])];

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        if !Self::COMMANDS.contains(&packet.command) {
            return Err(MessageError::UnexpectedCode(packet.command));
        }
        match Self::KNOWN_FIELDS.iter().find(|(command, _)| *command == packet.command) {
            Some((_, allowed)) => {
                request_fields(packet, allowed, limits)?;
            }
            None => {
                if packet.code != Tag::ZERO {
                    return Err(MessageError::UnexpectedCode(packet.code));
                }
                Fields::parse(&packet.body, limits)?;
            }
        }
        Ok(Self { command: packet.command })
    }

    pub fn reply(&self) -> Packet {
        Packet::new(self.command, Tag::ZERO, vec![0])
    }
}

/// `rent`: sent with no fields right after `slst`. The game's reply handler
/// (0x006838C0, which also takes `gelo`, `evup`, `hchk`, `ocup`, `pent` and
/// the road-rules commands `rrlc`/`rrgt`/`rrup`) reads only an optional
/// 64-bit `GFIDS` from it; its meaning is unknown, so it is left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RentRequest;

impl RentRequest {
    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        request_fields(packet, &[], limits)?;
        Ok(Self)
    }

    pub fn reply(&self) -> Packet {
        Packet::new(RENT, Tag::ZERO, vec![0])
    }
}

/// `~png` from the server: the keep-alive. The game (0x0087D405) answers
/// with a `~png` of its own carrying the same fields plus `TIME`.
pub fn keepalive_ping() -> Packet {
    Packet::new(PING, Tag::ZERO, vec![0])
}

/// The client's answer to [`keepalive_ping`]: `TIME`, a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PingReply;

impl PingReply {
    const MAX_TIME_LEN: usize = 10;

    pub fn parse(packet: &Packet, limits: &FieldLimits) -> Result<Self, MessageError> {
        let fields = request_fields(packet, &["TIME"], limits)?;
        if let Some(time) = fields.get("TIME") {
            if time.is_empty() || time.len() > Self::MAX_TIME_LEN || !time.iter().all(u8::is_ascii_digit) {
                return Err(MessageError::BadField("TIME"));
            }
        }
        Ok(Self)
    }
}

/// One stats view in the `slst` reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatsView {
    /// Up to 11 characters.
    pub id: String,
    /// Up to 95 characters.
    pub description: String,
    /// Up to 31 characters.
    pub name: String,
}

/// Reply to `slst`. The game (0x0087F630) reads `COUNT`, then `VIEW0`.. each
/// as `id,description,name`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlstReply {
    pub views: Vec<StatsView>,
}

impl SlstReply {
    pub fn to_packet(&self) -> Packet {
        let fields = self.views.iter().enumerate().fold(
            Fields::new().with("COUNT", self.views.len().to_string()),
            |fields, (i, view)| {
                assert!(
                    [&view.id, &view.description, &view.name].iter().all(|part| !part.contains(',')),
                    "commas separate a view's parts"
                );
                fields.with(&format!("VIEW{i}"), format!("{},{},{}", view.id, view.description, view.name))
            },
        );
        Packet::new(SLST, Tag::ZERO, fields.encode())
    }
}

/// `$` followed by an even number of hex digits.
pub fn decode_dollar_hex(value: &[u8]) -> Option<Vec<u8>> {
    let digits = value.strip_prefix(b"$")?;
    if digits.len() % 2 != 0 {
        return None;
    }
    digits
        .chunks(2)
        .map(|pair| {
            let high = (pair[0] as char).to_digit(16)?;
            let low = (pair[1] as char).to_digit(16)?;
            Some((high * 16 + low) as u8)
        })
        .collect()
}

pub fn encode_dollar_hex(bytes: &[u8]) -> String {
    std::iter::once('$'.to_string()).chain(bytes.iter().map(|b| format!("{b:02x}"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR_BODY: &[u8] = b"VERS=\x9b\x82\x95\x92\x8e\x8f\x95\x94un\x96\x85\x88\x89\x83\x8c\x85\x93nq\x9d\n\
SKU=PC\nSLUS=07604772/US\nSDKVERS=6.4.0.0\nBUILDDATE=\"Feb  2 2009\"\n\0";

    fn dir_packet(body: &[u8]) -> Packet {
        Packet::new(DIR, Tag::ZERO, body.to_vec())
    }

    #[test]
    fn parses_captured_tic() {
        let packet = Packet::new(TIC, Tag::ZERO, b"RC4+MD5-V2\0".to_vec());
        assert_eq!(Tic::try_from(&packet), Ok(Tic { cipher: TicCipher::Rc4Md5V2 }));
    }

    #[test]
    fn rejects_unknown_cipher() {
        let packet = Packet::new(TIC, Tag::ZERO, b"NONE\0".to_vec());
        assert_eq!(Tic::try_from(&packet), Err(MessageError::BadField("cipher")));
    }

    #[test]
    fn parses_captured_dir() {
        let request = DirRequest::parse(&dir_packet(DIR_BODY), &FieldLimits::default()).unwrap();
        assert_eq!(request.sku, "PC");
        assert_eq!(request.slus, "07604772/US");
        assert_eq!(request.sdk_version, "6.4.0.0");
        assert_eq!(request.build_date, "Feb  2 2009");
        assert_eq!(request.version.len(), 21);
    }

    #[test]
    fn dir_rejects_unknown_missing_and_non_text_fields() {
        let limits = FieldLimits::default();
        let unknown = [DIR_BODY.strip_suffix(b"\0").unwrap(), b"X=1\n\0"].concat();
        assert_eq!(DirRequest::parse(&dir_packet(&unknown), &limits), Err(MessageError::UnknownField("X".into())));
        assert_eq!(DirRequest::parse(&dir_packet(b"SKU=PC\n\0"), &limits), Err(MessageError::MissingField("VERS")));
        let binary_sku = b"VERS=1\nSKU=\x80\nSLUS=a\nSDKVERS=b\nBUILDDATE=c\n\0";
        assert_eq!(DirRequest::parse(&dir_packet(binary_sku), &limits), Err(MessageError::BadField("SKU")));
    }

    #[test]
    fn dir_rejects_nonzero_code() {
        let packet = Packet::new(DIR, Tag::new(b"err!"), DIR_BODY.to_vec());
        assert!(matches!(DirRequest::parse(&packet, &FieldLimits::default()), Err(MessageError::UnexpectedCode(_))));
    }

    #[test]
    fn encodes_dir_reply() {
        let reply = DirReply { address: Ipv4Addr::LOCALHOST, port: 10901, session: 42, mask: [0xab; 16] };
        let packet = reply.to_packet();
        assert_eq!(packet.command, DIR);
        assert_eq!(
            packet.body,
            b"ADDR=127.0.0.1\nPORT=10901\nSESS=42\nMASK=abababababababababababababababab\n\0"
        );
    }

    #[test]
    fn parses_captured_addr() {
        let packet = Packet::new(ADDR, Tag::ZERO, b"ADDR=127.0.0.1\nPORT=53805\n\0".to_vec());
        let request = AddrRequest::parse(&packet, &FieldLimits::default()).unwrap();
        assert_eq!(request, AddrRequest { address: Ipv4Addr::LOCALHOST, port: 53805 });
        let bad = Packet::new(ADDR, Tag::ZERO, b"ADDR=localhost\nPORT=1\n\0".to_vec());
        assert_eq!(AddrRequest::parse(&bad, &FieldLimits::default()), Err(MessageError::BadField("ADDR")));
    }

    #[test]
    fn parses_captured_skey() {
        let packet = Packet::new(SKEY, Tag::ZERO, b"SKEY=$5075626c6963204b6579\n\0".to_vec());
        let request = SkeyRequest::parse(&packet, &FieldLimits::default()).unwrap();
        assert_eq!(request.key, b"Public Key");
    }

    #[test]
    fn skey_rejects_bad_encodings() {
        let limits = FieldLimits::default();
        for body in [&b"SKEY=5075\n\0"[..], b"SKEY=$507\n\0", b"SKEY=$zz\n\0", b"SKEY=$\n\0", b"SKEY=^abc\n\0"] {
            let packet = Packet::new(SKEY, Tag::ZERO, body.to_vec());
            assert_eq!(SkeyRequest::parse(&packet, &limits), Err(MessageError::BadField("SKEY")), "{body:?}");
        }
        let long = format!("SKEY=${}\n\0", "00".repeat(MAX_SKEY_LEN + 1));
        let packet = Packet::new(SKEY, Tag::ZERO, long.into_bytes());
        assert_eq!(SkeyRequest::parse(&packet, &limits), Err(MessageError::BadField("SKEY")));
    }

    #[test]
    fn encodes_skey_reply() {
        let packet = SkeyReply { key: [0x0f; SERVER_SKEY_LEN] }.to_packet();
        assert_eq!(packet.body, b"SKEY=$0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f\n\0");
    }

    #[test]
    fn parses_captured_news() {
        let packet = Packet::new(NEWS, Tag::ZERO, b"NAME=client.cfg\0".to_vec());
        assert_eq!(NewsRequest::parse(&packet, &FieldLimits::default()), Ok(NewsRequest::ClientConfig));
        let other = Packet::new(NEWS, Tag::ZERO, b"NAME=other\0".to_vec());
        assert_eq!(NewsRequest::parse(&other, &FieldLimits::default()), Err(MessageError::BadField("NAME")));
    }

    #[test]
    fn encodes_empty_client_config() {
        let packet = ClientConfigReply::default().to_packet();
        assert_eq!((packet.command, packet.code, packet.body), (NEWS, Tag::ZERO, b"\0".to_vec()));
    }

    #[test]
    fn parses_captured_sele_and_echoes_it() {
        let body = b"MYGAME=1 GAMES=0 ROOMS=0 USERS=1 MESGS=1 MESGTYPES=100728964 STATS=500 RANKS=1 USERSETS=1\0";
        let request = SeleRequest::parse(&Packet::new(SELE, Tag::ZERO, body.to_vec()), &FieldLimits::default()).unwrap();
        assert_eq!(request.get("STATS"), Some(500));
        assert_eq!(request.get("MESGTYPES"), Some(100728964));
        let reply = SeleReply { accepted: request }.to_packet();
        assert_eq!(
            reply.body,
            b"MYGAME=1\nGAMES=0\nROOMS=0\nUSERS=1\nMESGS=1\nMESGTYPES=100728964\nSTATS=500\nRANKS=1\nUSERSETS=1\nMORE=0\n\0"
        );
    }

    #[test]
    fn sele_rejects_unknown_and_non_numeric_fields() {
        let limits = FieldLimits::default();
        let unknown = Packet::new(SELE, Tag::ZERO, b"GAMES=1 X=1\0".to_vec());
        assert_eq!(SeleRequest::parse(&unknown, &limits), Err(MessageError::UnknownField("X".into())));
        let text = Packet::new(SELE, Tag::ZERO, b"GAMES=yes\0".to_vec());
        assert_eq!(SeleRequest::parse(&text, &limits), Err(MessageError::BadField("GAMES")));
        let negative = Packet::new(SELE, Tag::ZERO, b"GAMES=-1\0".to_vec());
        assert_eq!(SeleRequest::parse(&negative, &limits), Err(MessageError::BadField("GAMES")));
        let letters = Packet::new(SELE, Tag::ZERO, b"GAMES=GPY\0".to_vec());
        assert_eq!(SeleRequest::parse(&letters, &limits), Err(MessageError::BadField("GAMES")), "letters only in MESGTYPES");
    }

    #[test]
    fn sele_on_entering_a_game_is_accepted() {
        let body =
            b"INGAME=1\nMESGS=1\nMESGTYPES=GPY\nUSERS=0\nGAMES=0\nMYGAME=0\nROOMS=0\nASYNC=0\nUSERSETS=0\nSTATS=0\n\0";
        let request =
            SeleRequest::parse(&Packet::new(SELE, Tag::ZERO, body.to_vec()), &FieldLimits::default()).unwrap();
        assert_eq!(request.get("INGAME"), Some(1));
        let reply = SeleReply { accepted: request }.to_packet();
        assert!(reply.body.starts_with(b"INGAME=1\nMYGAME=0\n"));
        assert!(reply.body.windows(14).any(|w| w == b"MESGTYPES=GPY\n"));
    }

    /// A sign-up shaped like the captured one, with made-up values.
    fn acct_body(name: &str) -> Vec<u8> {
        format!(
            "VERS=x\nSKU=PC\nSLUS=07604772/US\nSDKVERS=6.4.0.0\nBUILDDATE=\"Feb  2 2009\"\nMAIL=a@example.org\nGEND=M\nSPAM=NN\nBORN=19900101\nFROM=GB\nLANG=EN\nLOGD=\"LD%3d1,7,2,3a%0a\"\nENTL=1\nNAME={name}\nMAC=$8b2bb57db39b\nPASS=\"~a%22b c\"\n\0"
        )
        .into_bytes()
    }

    #[test]
    fn parses_acct_keeping_only_name_and_password() {
        let packet = Packet::new(ACCT, Tag::ZERO, acct_body("Racer"));
        let request = AcctRequest::parse(&packet, &FieldLimits::default()).unwrap();
        assert_eq!(request.name, b"Racer");
        assert_eq!(request.encoded_password, b"~a\"b c");
        assert!(!format!("{request:?}").contains('~'), "Debug must not show the password");
    }

    #[test]
    fn acct_rejects_malformed_personal_fields() {
        let limits = FieldLimits::default();
        let body = String::from_utf8(acct_body("Racer")).unwrap();
        for (from, to, key) in [
            ("MAIL=a@example.org", "MAIL=nobody", "MAIL"),
            ("GEND=M", "GEND=X", "GEND"),
            ("BORN=19900101", "BORN=1990", "BORN"),
            ("FROM=GB", "FROM=gb", "FROM"),
            ("MAC=$8b2bb57db39b", "MAC=$8b2b", "MAC"),
        ] {
            let packet = Packet::new(ACCT, Tag::ZERO, body.replace(from, to).into_bytes());
            assert_eq!(AcctRequest::parse(&packet, &limits), Err(MessageError::BadField(key)), "{key}");
        }
    }

    #[test]
    fn encodes_acct_replies() {
        let created = AcctReply::Created { name: "Racer".into() }.to_packet();
        assert_eq!((created.code, created.body.as_slice()), (Tag::ZERO, &b"NAME=Racer\n\0"[..]));
        assert_eq!(AcctReply::NameTaken.to_packet().code, Tag::new(b"dupl"));
    }

    #[test]
    fn parses_auth_and_encodes_replies() {
        let body = b"VERS=x\nSKU=PC\nNAME=Racer\nMAIL=\nGEND=M\nPASS=\"~a b\"\n\0";
        let request = AuthRequest::parse(&Packet::new(AUTH, Tag::ZERO, body.to_vec()), &FieldLimits::default()).unwrap();
        assert_eq!(
            request.credentials,
            Credentials::Password { name: b"Racer".to_vec(), encoded_password: b"~a b".to_vec() }
        );
        assert!(!format!("{request:?}").contains('~'));
        let reply =
            AuthReply::LoggedIn { name: "Racer".into(), address: Some(Ipv4Addr::LOCALHOST), personas: vec!["Racer".into()], token: None };
        assert_eq!(reply.to_packet().body, b"NAME=Racer\nADDR=127.0.0.1\nPERSONAS=Racer\n\0");
        assert_eq!(AuthReply::Refused.to_packet().code, Tag::new(b"pass"));
    }

    #[test]
    fn auth_with_a_saved_token() {
        let hex = "ab".repeat(32);
        let token = LoginToken::parse(hex.as_bytes()).unwrap();
        let body = format!("VERS=x\nTOKEN={hex}\nLOGD=x\nENTL=1\n\0");
        let request = AuthRequest::parse(&Packet::new(AUTH, Tag::ZERO, body.into_bytes()), &FieldLimits::default()).unwrap();
        assert_eq!(request.credentials, Credentials::Token(token.clone()));
        assert!(!format!("{request:?}").contains("abab"), "Debug must not show the token");
        let bad = Packet::new(AUTH, Tag::ZERO, b"TOKEN=xyz\n\0".to_vec());
        assert_eq!(AuthRequest::parse(&bad, &FieldLimits::default()), Err(MessageError::BadField("TOKEN")));
        let reply = AuthReply::LoggedIn { name: "R".into(), address: None, personas: vec!["R".into()], token: Some(token) };
        assert_eq!(reply.to_packet().body, format!("NAME=R\nPERSONAS=R\nTOKEN={hex}\n\0").into_bytes());
    }

    #[test]
    fn auth_as_a_companion() {
        let hex = "cd".repeat(32);
        let parse = |token: &str| {
            AuthRequest::parse(&Packet::new(AUTH, Tag::ZERO, format!("VERS=x\nTOKEN={token}\n\0").into_bytes()), &FieldLimits::default())
        };
        let request = parse(&format!("{hex}-3")).unwrap();
        assert_eq!(
            request.credentials,
            Credentials::Companion { owner_token: LoginToken::parse(hex.as_bytes()).unwrap(), slot: CompanionSlot::new(3).unwrap(), name: None }
        );
        assert_eq!(
            parse(&format!("{hex}-4-Sam-the_2nd")).unwrap().credentials,
            Credentials::Companion {
                owner_token: LoginToken::parse(hex.as_bytes()).unwrap(),
                slot: CompanionSlot::new(4).unwrap(),
                name: Some(AccountName::parse(b"Sam-the_2nd").unwrap()),
            }
        );
        assert!(!format!("{request:?}").contains("cdcd"), "Debug must not show the token");
        for bad in [format!("{hex}-1"), format!("{hex}-9"), format!("{hex}-x"), format!("{hex}2"), format!("{hex}--2"), "ab-2".into(),
            format!("{hex}-2-"), format!("{hex}-2-x"), format!("{hex}-2-2bad"), format!("{hex}-2-admin"), format!("{hex}-2Sam"), format!("{hex}-2-Bad!name")] {
            assert_eq!(parse(&bad), Err(MessageError::BadField("TOKEN")), "{bad}");
        }
    }

    #[test]
    fn auth_rejects_control_characters_in_other_fields() {
        let body = b"NAME=Racer\nMAIL=a\x01b\nPASS=~x\n\0";
        let packet = Packet::new(AUTH, Tag::ZERO, body.to_vec());
        assert!(AuthRequest::parse(&packet, &FieldLimits::default()).is_err());
    }

    #[test]
    fn parses_pers_and_encodes_reply() {
        let body = b"PERS=rat\nLOGD=\"LD%3d1,7,2,23%0a\"\nMAC=$575ab1add0ee\nCDEV=\n\0";
        let request = PersRequest::parse(&Packet::new(PERS, Tag::ZERO, body.to_vec()), &FieldLimits::default()).unwrap();
        assert_eq!(request.persona, b"rat");
        let reply = |last_sign_in| {
            PersReply { persona: "rat".into(), last_sign_in, lobby_key: [0xab; 16], relay_ticket: [0x01; 16] }
                .to_packet()
        };
        assert_eq!(
            reply(1_800_000_000).body,
            b"PERS=rat\nLKEY=abababababababababababababababab\nRELAY=01010101010101010101010101010101\n\
              LAST=1800000000\n\0"
        );
        // 0 and 1 would read as a first sign-in.
        for first in [0, 1] {
            assert!(String::from_utf8(reply(first).body).unwrap().contains("\nLAST=2\n"));
        }
    }

    #[test]
    fn news_items_and_friends() {
        let news = |body: &[u8]| NewsRequest::parse(&Packet::new(NEWS, Tag::ZERO, body.to_vec()), &FieldLimits::default());
        assert_eq!(news(b"NAME=8\n\0"), Ok(NewsRequest::Item(8)));
        assert!(news(b"NAME=10\n\0").is_err());
        let buddy = BuddyTarget { address: Ipv4Addr::new(127, 0, 0, 1), port: 13505 };
        let packet = NewsItemReply { item: 8, buddy, news: None }.to_packet();
        assert_eq!((packet.command, packet.code), (NEWS, Tag::new(b"new8")));
        assert_eq!(packet.body, b"BUDDY_SERVER=127.0.0.1\nBUDDY_PORT=13505\n\0");
        let link = NewsLink::new(Ipv4Addr::new(10, 0, 0, 2), 17552, 1_800_000_000);
        let packet = NewsItemReply { item: 8, buddy, news: Some(&link) }.to_packet();
        assert_eq!(
            packet.body,
            b"BUDDY_SERVER=127.0.0.1\nBUDDY_PORT=13505\nNEWS_URL=http://10.0.0.2:17552/news\nNEWS_DATE=1800000000\n\0"
        );
        let limits = FieldLimits::default();
        assert_eq!(UsldRequest::parse(&Packet::new(USLD, Tag::ZERO, vec![0]), &limits), Ok(UsldRequest));
        assert!(UsldRequest::parse(&Packet::new(USLD, Tag::ZERO, b"X=1\n\0".to_vec()), &limits).is_err());
        let saved = UssvRequest::parse(&Packet::new(USSV, Tag::ZERO, b"TELE_NABL=1\n\0".to_vec()), &limits).unwrap();
        assert_eq!(UsldReply { settings: saved.settings }.to_packet().body, b"TELE_NABL=1\n\0");
        let mut long = vec![b'A', b'='];
        long.resize(MAX_SETTINGS_LEN + 1, b'1');
        long.push(0);
        assert!(UssvRequest::parse(&Packet::new(USSV, Tag::ZERO, long), &FieldLimits { max_value_len: 4096, ..limits }).is_err());
        assert_eq!(SlstRequest::parse(&Packet::new(SLST, Tag::ZERO, b"LOC=%00%00%00%00\n\0".to_vec()), &limits), Ok(SlstRequest));
        assert_eq!(SlstReply::default().to_packet().body, b"COUNT=0\n\0");
        assert_eq!(PingReply::parse(&Packet::new(PING, Tag::ZERO, b"TIME=12\n\0".to_vec()), &limits), Ok(PingReply));
        assert!(PingReply::parse(&Packet::new(PING, Tag::ZERO, b"TIME=x\n\0".to_vec()), &limits).is_err());
        let fupr = FuprRequest::parse(&Packet::new(FUPR, Tag::ZERO, b"PRES=1\nJOIN=1\n\0".to_vec()), &limits).unwrap();
        assert_eq!(fupr, FuprRequest { presence: 1, joinable: true });
        assert_eq!(
            FuprRequest::parse(&Packet::new(FUPR, Tag::ZERO, b"PRES=2\n\0".to_vec()), &limits).unwrap().presence,
            2
        );
        assert!(FuprRequest::parse(&Packet::new(FUPR, Tag::ZERO, b"PRES=-1\n\0".to_vec()), &limits).is_err());
        assert!(FuprRequest::parse(&Packet::new(FUPR, Tag::ZERO, b"PRES=99999\n\0".to_vec()), &limits).is_err());
        assert!(FuprRequest::parse(&Packet::new(FUPR, Tag::ZERO, b"JOIN=2\n\0".to_vec()), &limits).is_err());
        let rrlc = Packet::new(Tag::new(b"rrlc"), Tag::ZERO, b"SKEY=\nNUM=10\nIDX=0\nSET=0\n\0".to_vec());
        let stats = StatsRequest::parse(&rrlc, &limits).unwrap();
        assert_eq!((stats.reply().command, stats.reply().body), (Tag::new(b"rrlc"), vec![0]));
        let odd = Packet::new(Tag::new(b"rrlc"), Tag::ZERO, b"SKEY=\nHACK=1\n\0".to_vec());
        assert!(StatsRequest::parse(&odd, &limits).is_err());
        assert!(StatsRequest::parse(&Packet::new(Tag::new(b"gelo"), Tag::ZERO, b"X=1\n\0".to_vec()), &limits).is_ok());
        let rvup = Packet::new(Tag::new(b"rvup"), Tag::ZERO, b"RIVAL0=,,,,,,,,,,,,riv\n\0".to_vec());
        assert_eq!(StatsRequest::parse(&rvup, &limits).unwrap().reply().code, Tag::ZERO, "captured when a player left");
        let rent = RentRequest::parse(&Packet::new(RENT, Tag::ZERO, vec![0]), &limits).unwrap();
        assert_eq!((rent.reply().command, rent.reply().body), (RENT, vec![0]));
        let view = StatsView { id: "1".into(), description: "Best times".into(), name: "times".into() };
        assert_eq!(SlstReply { views: vec![view] }.to_packet().body, b"COUNT=1\nVIEW0=\"1,Best times,times\"\n\0");
        let who = WhoPush { user_id: 7, persona: "rat".into(), game: None }.to_packet();
        let in_game = WhoPush { user_id: 7, persona: "rat".into(), game: Some(3) }.to_packet();
        assert_eq!(in_game.body, b"I=7\nN=rat\nG=3\n\0");
        assert_eq!((who.command, who.code, who.body.as_slice()), (WHO, Tag::ZERO, &b"I=7\nN=rat\n\0"[..]));
        let fget =
            FgetRequest::parse(&Packet::new(FGET, Tag::ZERO, b"TAG=F\n\0".to_vec()), &FieldLimits::default()).unwrap();
        assert_eq!(fget.tag, "F");
        assert!(
            FgetRequest::parse(&Packet::new(FGET, Tag::ZERO, b"TAG=f;\n\0".to_vec()), &FieldLimits::default()).is_err()
        );
    }
}
