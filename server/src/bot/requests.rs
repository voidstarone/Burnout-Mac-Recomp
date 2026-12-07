//! The lobby requests the game sends, rebuilt from captures so a bot sends
//! the same thing. Each function returns one packet; none touches the network.
//!
//! Values the game reports about itself (`VERS`, `SKU`, ...) are the
//! captured ones. Values that identify a real machine (`MAC`) are replaced
//! with a fixed, locally administered placeholder.

use crate::lobby::fields::Fields;
use crate::lobby::game_messages::{GDEL, GPSC, GQWK};
use crate::lobby::messages::{encode_dollar_hex, ACCT, ADDR, AUTH, FGET, NEWS, PERS, PING, RENT, SELE, SKEY, SLST, USLD};
use crate::lobby::packet::{Packet, Tag};
use std::net::Ipv4Addr;

/// `VERS` as the game sends it (obfuscated bytes, captured in `@dir`).
const VERS: &[u8] = b"\x9b\x82\x95\x92\x8e\x8f\x95\x94un\x96\x85\x88\x89\x83\x8c\x85\x93nq\x9d";
const SKU: &str = "PC";
const SLUS: &str = "07604772/US";
const SDKVERS: &str = "6.4.0.0";
const BUILDDATE: &str = "Feb  2 2009";
/// The game's client key: the constant "Public Key" (0x0085E9D0).
const CLIENT_KEY: &[u8] = b"Public Key";
/// Login details string, as captured (`LD=,7,2,1a\n`, escaped).
const LOGD: &str = "LD%3d,7,2,1a%0a";
/// Placeholder network card address: locally administered, belongs to no machine.
const MAC: &str = "$020000000001";
/// `ENTL` as captured.
const ENTL: &str = "0";

/// The player entry the game sent with `gqwk` (car and settings).
pub const QUICK_MATCH_USER_PARAMS: &str = "PASBS01?????,,,ff,,1000d,,,f40906ab";
/// The player entry the game sent with `gpsc`.
pub const CREATE_USER_PARAMS: &str = "PUSCC01?????,,20ff,,1000a,,,f40906ab";
/// Game parameters the game sent with `gpsc` for Freeburn.
const FREEBURN_PARAMS: &str = ",,,d800b87";
const FREEBURN_CUSTFLAGS: &str = "413345024";
const FREEBURN_SYSFLAGS: &str = "64";

fn request(command: Tag, fields: Fields) -> Packet {
    Packet::new(command, Tag::ZERO, fields.encode())
}

/// The fields `acct` and `auth` both start with.
fn client_identity() -> Fields {
    Fields::new()
        .with("VERS", VERS)
        .with("SKU", SKU)
        .with("SLUS", SLUS)
        .with("SDKVERS", SDKVERS)
        .with("BUILDDATE", BUILDDATE)
}

/// Escapes an encoded password (`~` and 30 characters) the way the game
/// does, so the value survives the field syntax.
pub fn escape_password(encoded: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(encoded.len() * 3);
    for &byte in encoded {
        if matches!(byte, b'"' | b'%' | b'=' | b' ') || !(0x20..0x7f).contains(&byte) {
            out.extend_from_slice(format!("%{byte:02x}").as_bytes());
        } else {
            out.push(byte);
        }
    }
    out
}

/// `addr`: the address the client sees itself on.
pub fn addr(address: Ipv4Addr, port: u16) -> Packet {
    request(ADDR, Fields::new().with("ADDR", address.to_string()).with("PORT", port.to_string()))
}

/// `skey`: the client's key.
pub fn skey() -> Packet {
    request(SKEY, Fields::new().with("SKEY", encode_dollar_hex(CLIENT_KEY)))
}

/// `news NAME=client.cfg`: ends the handshake.
pub fn client_config() -> Packet {
    request(NEWS, Fields::new().with("NAME", "client.cfg"))
}

/// `news NAME=<digit>`: a numbered news item (the game asks for 8 after login).
pub fn news_item(item: u8) -> Packet {
    request(NEWS, Fields::new().with("NAME", item.to_string()))
}

/// `sele`: what the client wants to hear about, as captured.
pub fn sele() -> Packet {
    request(
        SELE,
        Fields::new()
            .with("MYGAME", "1")
            .with("GAMES", "0")
            .with("ROOMS", "0")
            .with("USERS", "1")
            .with("MESGS", "1")
            .with("MESGTYPES", "100728964")
            .with("STATS", "500")
            .with("RANKS", "1")
            .with("USERSETS", "1"),
    )
}

/// `acct`: sign up. The form fields hold placeholders; the server checks
/// their form and keeps none of them.
pub fn acct(name: &str, escaped_password: &[u8]) -> Packet {
    request(
        ACCT,
        client_identity()
            .with("NAME", name)
            .with("MAIL", "bot@example.invalid")
            .with("GEND", "M")
            .with("SPAM", "NN")
            .with("BORN", "19800101")
            .with("FROM", "US")
            .with("LANG", "EN")
            .with("LOGD", LOGD)
            .with("ENTL", ENTL)
            .with("MAC", MAC)
            .with("PASS", escaped_password.to_vec()),
    )
}

/// `auth`: sign in with name and password.
pub fn auth(name: &str, escaped_password: &[u8]) -> Packet {
    request(
        AUTH,
        client_identity()
            .with("NAME", name)
            .with("LOGD", LOGD)
            .with("ENTL", ENTL)
            .with("MAC", MAC)
            .with("PASS", escaped_password.to_vec()),
    )
}

/// `pers`: pick a persona.
pub fn pers(persona: &str) -> Packet {
    request(PERS, Fields::new().with("PERS", persona).with("LOGD", LOGD).with("MAC", MAC).with("CDEV", ""))
}

/// `fget TAG=F`: the friends list.
pub fn friends() -> Packet {
    request(FGET, Fields::new().with("TAG", "F"))
}

/// `usld`: load the user's settings.
pub fn usld() -> Packet {
    request(USLD, Fields::new())
}

/// `slst`: the stats views, as captured.
pub fn slst() -> Packet {
    request(SLST, Fields::new().with("LOC", "%00%00%00%00"))
}

/// `rent`.
pub fn rent() -> Packet {
    request(RENT, Fields::new())
}

/// The answer to the server's keep-alive `~png`.
pub fn ping_reply(time: u64) -> Packet {
    request(PING, Fields::new().with("TIME", time.to_string()))
}

/// `gqwk`: quick match into Freeburn, with the captured search criteria.
pub fn quick_match() -> Packet {
    request(
        GQWK,
        Fields::new()
            .with("GS0", "0")
            .with("GS1", "0")
            .with("GS2", "2")
            .with("GS3", "1")
            .with("GS4", "7")
            .with("GS5", "0")
            .with("FORCE_LEAVE", "1")
            .with("USERPARAMS", QUICK_MATCH_USER_PARAMS)
            .with("USERFLAGS", "0")
            .with("GPS", "1"),
    )
}

/// `gpsc`: create a Freeburn game, as the game does after `nfnd`.
pub fn create_game(name: &str) -> Packet {
    request(
        GPSC,
        Fields::new()
            .with("NAME", name)
            .with("PASS", "")
            .with("PARAMS", FREEBURN_PARAMS)
            .with("MINSIZE", "2")
            .with("MAXSIZE", "9")
            .with("CUSTFLAGS", FREEBURN_CUSTFLAGS)
            .with("SYSFLAGS", FREEBURN_SYSFLAGS)
            .with("PRIV", "0")
            .with("SEED", "0")
            .with("FORCE_LEAVE", "1")
            .with("USERPARAMS", CREATE_USER_PARAMS)
            .with("USERFLAGS", "0"),
    )
}

/// `gdel`: leave the game, as the game does when quitting Freeburn.
pub fn leave() -> Packet {
    request(GDEL, Fields::new().with("SET", "0").with("FORCE", "1"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lobby::fields::FieldLimits;
    use crate::lobby::game_messages::{GdelRequest, GpscRequest, GqwkRequest};
    use crate::lobby::messages::{
        AcctRequest, AddrRequest, AuthRequest, Credentials, FgetRequest, NewsRequest, PersRequest, PingReply,
        SeleRequest, SkeyRequest, SlstRequest, UsldRequest,
    };
    use crate::lobby::password;

    const SERVER_KEY: [u8; 16] = [0x5a; 16];

    fn escaped(text: &[u8]) -> Vec<u8> {
        escape_password(&password::encode(&SERVER_KEY, text, b"padding with \"=% odd bytes").unwrap())
    }

    #[test]
    fn server_accepts_every_request() {
        let limits = FieldLimits::default();
        AddrRequest::parse(&addr(Ipv4Addr::LOCALHOST, 5000), &limits).unwrap();
        assert_eq!(SkeyRequest::parse(&skey(), &limits).unwrap().key, CLIENT_KEY);
        assert_eq!(NewsRequest::parse(&client_config(), &limits).unwrap(), NewsRequest::ClientConfig);
        assert_eq!(NewsRequest::parse(&news_item(8), &limits).unwrap(), NewsRequest::Item(8));
        SeleRequest::parse(&sele(), &limits).unwrap();
        AcctRequest::parse(&acct("bot1", &escaped(b"hunter2")), &limits).unwrap();
        PersRequest::parse(&pers("bot1"), &limits).unwrap();
        FgetRequest::parse(&friends(), &limits).unwrap();
        UsldRequest::parse(&usld(), &limits).unwrap();
        SlstRequest::parse(&slst(), &limits).unwrap();
        PingReply::parse(&ping_reply(1234), &limits).unwrap();
        GqwkRequest::parse(&quick_match(), &limits).unwrap();
        GpscRequest::parse(&create_game("bot1"), &limits).unwrap();
        GdelRequest::parse(&leave(), &limits).unwrap();
    }

    #[test]
    fn password_survives_escaping() {
        let request = AuthRequest::parse(&auth("bot1", &escaped(b"pa ss\"w=rd%")), &FieldLimits::default()).unwrap();
        let Credentials::Password { name, encoded_password } = request.credentials else { panic!("password login") };
        assert_eq!(name, b"bot1");
        assert_eq!(password::decode(&SERVER_KEY, &encoded_password).unwrap().as_bytes(), b"pa ss\"w=rd%");
    }
}
