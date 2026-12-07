//! The bot's side of the UDP relay (`crate::relay`): wraps and unwraps
//! `PRY1` datagrams. The bot does not speak the game's peer protocol; it
//! registers its endpoint so the relay can reach it, and reports what the
//! real players send it.

use crate::relay::{CLIENT_HEADER_LEN, MAGIC, MAX_PAYLOAD, RELAY_HEADER_LEN, TICKET_LEN};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

/// Peer port the game uses on every player (the relay forwards it as is).
pub const GAME_PEER_PORT: u16 = 7673;

/// One game datagram a peer sent this bot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerDatagram {
    /// The sender's virtual address (100.64.0.0/10).
    pub from: Ipv4Addr,
    pub from_port: u16,
    pub payload: Vec<u8>,
}

/// Builds a client datagram: header, then `payload`.
pub fn wrap(ticket: &[u8; TICKET_LEN], src_port: u16, dst: Ipv4Addr, dst_port: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(CLIENT_HEADER_LEN + payload.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(ticket);
    out.extend_from_slice(&src_port.to_be_bytes());
    out.extend_from_slice(&dst.octets());
    out.extend_from_slice(&dst_port.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// Reads a relay datagram; `None` if it is not one.
pub fn unwrap(datagram: &[u8]) -> Option<PeerDatagram> {
    if datagram.len() < RELAY_HEADER_LEN || &datagram[..4] != MAGIC {
        return None;
    }
    Some(PeerDatagram {
        from: Ipv4Addr::new(datagram[4], datagram[5], datagram[6], datagram[7]),
        from_port: u16::from_be_bytes([datagram[8], datagram[9]]),
        payload: datagram[RELAY_HEADER_LEN..].to_vec(),
    })
}

/// A UDP socket talking to the relay with one ticket.
pub struct RelayClient {
    socket: UdpSocket,
    relay: SocketAddr,
    ticket: [u8; TICKET_LEN],
}

impl RelayClient {
    /// Binds a local port and sets the socket to return at once when idle.
    pub fn new(relay: SocketAddr, ticket: [u8; TICKET_LEN]) -> io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_nonblocking(true)?;
        Ok(Self { socket, relay, ticket })
    }

    /// Tells the relay where this bot is without sending anything to a
    /// player: an empty datagram to 0.0.0.0, which the relay records the
    /// sender of and then drops.
    pub fn register(&self) -> io::Result<()> {
        self.send(Ipv4Addr::UNSPECIFIED, 0, &[])
    }

    /// Sends `payload` to the player at virtual address `to`.
    pub fn send(&self, to: Ipv4Addr, to_port: u16, payload: &[u8]) -> io::Result<()> {
        if payload.len() > MAX_PAYLOAD {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "payload over the relay limit"));
        }
        self.socket.send_to(&wrap(&self.ticket, GAME_PEER_PORT, to, to_port, payload), self.relay).map(|_| ())
    }

    /// Every datagram waiting now; anything that is not from the relay is skipped.
    pub fn drain(&self) -> io::Result<Vec<PeerDatagram>> {
        let mut buffer = vec![0u8; RELAY_HEADER_LEN + MAX_PAYLOAD + 1];
        let mut out = Vec::new();
        loop {
            match self.socket.recv_from(&mut buffer) {
                Ok((length, from)) if from == self.relay => out.extend(unwrap(&buffer[..length])),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(out),
                Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::ConnectionReset) => {}
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::UserId;
    use crate::games::{GameDirectory, GameSettings, Player};
    use crate::relay::{virtual_address, Relay, RelayLimits, Ticket};
    use std::sync::Arc;

    fn player(id: u32) -> Player {
        Player {
            user_id: UserId::new(id).unwrap(),
            persona: format!("p{id}"),
            address: Ipv4Addr::LOCALHOST,
            local_address: Ipv4Addr::LOCALHOST,
            params: Vec::new(),
            flags: 0,
        }
    }

    #[test]
    fn registering_reaches_no_one_but_makes_the_bot_reachable() {
        let games = Arc::new(GameDirectory::default());
        let settings = GameSettings {
            name: "g".into(),
            params: Vec::new(),
            min_size: 2,
            max_size: 9,
            custom_flags: 0,
            system_flags: 0,
            private: false,
            seed: 0,
            password: Vec::new(),
        };
        games.create(player(1), settings).unwrap();
        games.quick_join(player(2)).unwrap();
        let relay = Relay::new(Arc::clone(&games), RelayLimits::default());
        let (game_ticket, bot_ticket) = ([1u8; TICKET_LEN], [2u8; TICKET_LEN]);
        relay.issue(Ticket(game_ticket), UserId::new(1).unwrap());
        relay.issue(Ticket(bot_ticket), UserId::new(2).unwrap());
        let bot_at: SocketAddr = "127.0.0.1:4000".parse().unwrap();

        let to_bot = wrap(&game_ticket, GAME_PEER_PORT, virtual_address(UserId::new(2).unwrap()), GAME_PEER_PORT, b"hi");
        assert!(relay.handle("127.0.0.1:5000".parse().unwrap(), &to_bot).is_err(), "bot not reachable yet");
        let register = wrap(&bot_ticket, GAME_PEER_PORT, Ipv4Addr::UNSPECIFIED, 0, &[]);
        assert!(relay.handle(bot_at, &register).is_err(), "registering is delivered to no one");
        let forward = relay.handle("127.0.0.1:5000".parse().unwrap(), &to_bot).unwrap();
        assert_eq!(forward.to, bot_at);
        let received = unwrap(&forward.datagram).unwrap();
        assert_eq!(received.from, virtual_address(UserId::new(1).unwrap()));
        assert_eq!((received.from_port, received.payload.as_slice()), (GAME_PEER_PORT, &b"hi"[..]));
    }

    #[test]
    fn unwrap_rejects_short_and_foreign_datagrams() {
        assert_eq!(unwrap(b"PRY1\x64\x40\x00"), None);
        assert_eq!(unwrap(b"XXXX\x64\x40\x00\x01\x1d\xf9"), None);
    }
}
