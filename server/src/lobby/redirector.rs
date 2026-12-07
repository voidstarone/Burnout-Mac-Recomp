//! The redirector: the first lobby server the game contacts
//! (`pcburnout08.ea.com:21841`). It answers `@dir` with the address of the
//! lobby server proper and a session for it.
//!
//! Observed client order: `@tic`, then `@dir` without waiting for a reply.
//! Anything else, or either packet twice, is rejected.

use super::connection::{Rejection, Responder};
use super::fields::FieldLimits;
use super::messages::{DirReply, DirRequest, Tic, DIR, TIC};
use super::packet::Packet;
use crate::random::Entropy;
use std::net::Ipv4Addr;

/// Where `@dir` sends clients.
#[derive(Clone, Copy, Debug)]
pub struct LobbyTarget {
    pub address: Ipv4Addr,
    pub port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Start,
    TicSeen,
    Redirected,
}

/// Responder for one redirector connection.
pub struct Redirector<E: Entropy> {
    target: LobbyTarget,
    entropy: E,
    limits: FieldLimits,
    state: State,
}

impl<E: Entropy> Redirector<E> {
    pub fn new(target: LobbyTarget, entropy: E, limits: FieldLimits) -> Self {
        Self { target, entropy, limits, state: State::Start }
    }

    /// A random session number and mask for one `@dir` reply.
    fn new_session(&mut self) -> std::io::Result<(u32, [u8; 16])> {
        let mut bytes = [0u8; 20];
        self.entropy.fill(&mut bytes)?;
        let session = u32::from_be_bytes(bytes[..4].try_into().expect("4 bytes"));
        Ok((session, bytes[4..].try_into().expect("16 bytes")))
    }
}

impl<E: Entropy> Responder for Redirector<E> {
    fn respond(&mut self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
        let reject = |reason: &dyn std::fmt::Display| Rejection::new(packet.command, reason);
        match (packet.command, self.state) {
            (TIC, State::Start) => {
                Tic::try_from(packet).map_err(|e| reject(&e))?;
                self.state = State::TicSeen;
                Ok(Vec::new())
            }
            (DIR, State::Start | State::TicSeen) => {
                DirRequest::parse(packet, &self.limits).map_err(|e| reject(&e))?;
                let (session, mask) = self.new_session().map_err(|e| reject(&e))?;
                self.state = State::Redirected;
                let reply = DirReply { address: self.target.address, port: self.target.port, session, mask };
                Ok(vec![reply.to_packet()])
            }
            (TIC | DIR, _) => Err(reject(&"out of order")),
            _ => Err(reject(&"unknown command")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lobby::packet::Tag;
    use crate::random::FixedEntropy;

    fn redirector() -> Redirector<FixedEntropy> {
        let target = LobbyTarget { address: Ipv4Addr::LOCALHOST, port: 10901 };
        Redirector::new(target, FixedEntropy(1), FieldLimits::default())
    }

    fn tic() -> Packet {
        Packet::new(TIC, Tag::ZERO, b"RC4+MD5-V2\0".to_vec())
    }

    fn dir() -> Packet {
        let body = b"VERS=\x9b\x82un\nSKU=PC\nSLUS=07604772/US\nSDKVERS=6.4.0.0\nBUILDDATE=\"Feb  2 2009\"\n\0";
        Packet::new(DIR, Tag::ZERO, body.to_vec())
    }

    #[test]
    fn answers_captured_sequence() {
        let mut redirector = redirector();
        assert_eq!(redirector.respond(&tic()), Ok(vec![]));
        let replies = redirector.respond(&dir()).unwrap();
        assert_eq!(
            replies[0].body,
            b"ADDR=127.0.0.1\nPORT=10901\nSESS=16843009\nMASK=01010101010101010101010101010101\n\0"
        );
    }

    #[test]
    fn dir_without_tic_is_answered() {
        assert_eq!(redirector().respond(&dir()).unwrap().len(), 1);
    }

    #[test]
    fn rejects_repeats_and_unknown_commands() {
        let mut redirector = redirector();
        redirector.respond(&tic()).unwrap();
        assert!(redirector.respond(&tic()).is_err());
        let mut redirector = self::redirector();
        redirector.respond(&dir()).unwrap();
        assert!(redirector.respond(&dir()).is_err());
        assert!(self::redirector().respond(&Packet::new(Tag::new(b"auth"), Tag::ZERO, b"\0".to_vec())).is_err());
    }
}
