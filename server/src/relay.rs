//! UDP relay for game traffic between players (docs/ONLINE-SECURITY.md,
//! rule 5): players never learn each other's network addresses.
//!
//! Each player is known to the others only by a virtual address in
//! 100.64.0.0/10 ([`virtual_address`]), which is what `+mgm` lists. The port's
//! runtime sends every UDP datagram the game addresses to that range to this
//! relay instead, wrapped with the player's relay ticket (handed out in the
//! `pers` reply, bound to that lobby connection and dropped with it):
//!
//! ```text
//! client -> relay: "PRY1" ticket[16] src_port[2] dst_addr[4] dst_port[2] payload
//! relay -> client: "PRY1" src_addr[4] src_port[2] payload
//! ```
//!
//! (ports and addresses big-endian). The relay forwards only between players
//! of the same game, to the UDP endpoint each player last sent from; a
//! player that has not sent anything yet cannot be reached, and the game's
//! own retries cover that. Datagrams with an unknown ticket, for a player
//! outside the sender's game, or above the rate limit are dropped silently.
//!
//! The datagrams are not encrypted: like the lobby connection, this is the
//! development transport, for loopback and private networks only, until the
//! tunnel of rule 1 carries it.

use crate::accounts::UserId;
use crate::games::GameDirectory;
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAGIC: &[u8; 4] = b"PRY1";
pub const TICKET_LEN: usize = 16;
/// Client header: magic, ticket, source port, destination address and port.
pub const CLIENT_HEADER_LEN: usize = 4 + TICKET_LEN + 2 + 4 + 2;
/// Relay header: magic, source address and port.
pub const RELAY_HEADER_LEN: usize = 4 + 4 + 2;
/// Largest game payload relayed; the game's datagrams are well below this.
pub const MAX_PAYLOAD: usize = 1400;

/// A relay ticket: 128 random bits.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ticket(pub [u8; TICKET_LEN]);

impl std::fmt::Debug for Ticket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ticket(..)")
    }
}

/// The address the other players see for `user`: 100.64.0.0/10 plus the
/// user ID (user IDs are below 2^22 in practice; higher bits are cut).
pub fn virtual_address(user: UserId) -> Ipv4Addr {
    Ipv4Addr::from(0x6440_0000 | (user.get() & 0x003f_ffff))
}

/// Limits per ticket.
#[derive(Clone, Copy, Debug)]
pub struct RelayLimits {
    /// Most datagrams per sender in one window.
    pub max_datagrams: u32,
    pub window: Duration,
}

impl Default for RelayLimits {
    fn default() -> Self {
        // The game sends tens of packets a second to each peer; eight peers
        // at 60 a second fits easily.
        Self { max_datagrams: 1000, window: Duration::from_secs(1) }
    }
}

struct Holder {
    user: UserId,
    endpoint: Option<SocketAddr>,
    window_start: Instant,
    sent: u32,
}

/// A datagram to send, and where.
#[derive(Debug, PartialEq, Eq)]
pub struct Forward {
    pub to: SocketAddr,
    /// Virtual addresses of the sending and receiving players.
    pub from_address: Ipv4Addr,
    pub to_address: Ipv4Addr,
    pub datagram: Vec<u8>,
}

/// Why a datagram was dropped. Counted, not logged one by one (rule 13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropped {
    Malformed,
    UnknownTicket,
    RateLimited,
    NotInSameGame,
    PeerNotReachable,
}

/// The relay's state: tickets, endpoints, and the games they may talk in.
pub struct Relay {
    games: Arc<GameDirectory>,
    limits: RelayLimits,
    holders: Mutex<HashMap<Ticket, Holder>>,
}

impl Relay {
    pub fn new(games: Arc<GameDirectory>, limits: RelayLimits) -> Self {
        Self { games, limits, holders: Mutex::new(HashMap::new()) }
    }

    fn holders(&self) -> std::sync::MutexGuard<'_, HashMap<Ticket, Holder>> {
        self.holders.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Makes `ticket` valid for `user`, replacing the user's older tickets.
    pub fn issue(&self, ticket: Ticket, user: UserId) {
        let mut holders = self.holders();
        holders.retain(|_, holder| holder.user != user);
        holders.insert(ticket, Holder { user, endpoint: None, window_start: Instant::now(), sent: 0 });
    }

    /// Ends `ticket` (its lobby connection closed).
    pub fn revoke(&self, ticket: Ticket) {
        self.holders().remove(&ticket);
    }

    /// Handles one datagram from `from`.
    pub fn handle(&self, from: SocketAddr, datagram: &[u8]) -> Result<Forward, Dropped> {
        if datagram.len() < CLIENT_HEADER_LEN || datagram.len() > CLIENT_HEADER_LEN + MAX_PAYLOAD || &datagram[..4] != MAGIC {
            return Err(Dropped::Malformed);
        }
        let ticket = Ticket(datagram[4..4 + TICKET_LEN].try_into().expect("length checked"));
        let rest = &datagram[4 + TICKET_LEN..];
        let src_port = &rest[0..2];
        let dst_addr = Ipv4Addr::new(rest[2], rest[3], rest[4], rest[5]);
        // rest[6..8], the destination port, is the game's own port on every
        // peer; the receiving runtime hands the datagram to the socket that
        // talks to the relay, so it is not needed here.
        let payload = &rest[8..];
        let mut holders = self.holders();
        let holder = holders.get_mut(&ticket).ok_or(Dropped::UnknownTicket)?;
        if holder.window_start.elapsed() >= self.limits.window {
            holder.window_start = Instant::now();
            holder.sent = 0;
        }
        holder.sent += 1;
        if holder.sent > self.limits.max_datagrams {
            return Err(Dropped::RateLimited);
        }
        holder.endpoint = Some(from);
        let sender = holder.user;
        let game = self.games.game_of(sender).ok_or(Dropped::NotInSameGame)?;
        let target = game
            .players
            .iter()
            .find(|p| p.user_id != sender && virtual_address(p.user_id) == dst_addr)
            .ok_or(Dropped::NotInSameGame)?
            .user_id;
        let to = holders
            .values()
            .find(|h| h.user == target)
            .and_then(|h| h.endpoint)
            .ok_or(Dropped::PeerNotReachable)?;
        let mut out = Vec::with_capacity(RELAY_HEADER_LEN + payload.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&virtual_address(sender).octets());
        out.extend_from_slice(src_port);
        out.extend_from_slice(payload);
        Ok(Forward { to, from_address: virtual_address(sender), to_address: dst_addr, datagram: out })
    }
}

/// Serves the relay on `socket` until it fails. Drops are counted and
/// printed once a minute at most.
/// With `recording`, every forwarded payload is also written to disk
/// (`crate::relay_recording`).
pub fn spawn(
    socket: std::net::UdpSocket,
    relay: Arc<Relay>,
    mut recording: Option<crate::relay_recording::RelayRecording>,
    log: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buffer = vec![0u8; CLIENT_HEADER_LEN + MAX_PAYLOAD + 1];
        let mut dropped: HashMap<&'static str, u64> = HashMap::new();
        let mut last_report = Instant::now();
        loop {
            let (length, from) = match socket.recv_from(&mut buffer) {
                Ok(received) => received,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    log(&format!("receive failed: {e}"));
                    // A UDP socket reports ICMP errors of earlier sends here; carry on.
                    continue;
                }
            };
            match relay.handle(from, &buffer[..length]) {
                Ok(forward) => {
                    let _ = socket.send_to(&forward.datagram, forward.to);
                    if let Some(active) = &mut recording {
                        let payload = &forward.datagram[RELAY_HEADER_LEN..];
                        match active.record(forward.from_address, forward.to_address, payload) {
                            Ok(true) => {}
                            Ok(false) => {
                                log("recording limit reached; recording stopped");
                                recording = None;
                            }
                            Err(e) => {
                                log(&format!("recording failed, stopped: {e}"));
                                recording = None;
                            }
                        }
                    }
                }
                Err(reason) => {
                    *dropped.entry(match reason {
                        Dropped::Malformed => "malformed",
                        Dropped::UnknownTicket => "unknown ticket",
                        Dropped::RateLimited => "rate limited",
                        Dropped::NotInSameGame => "not in the same game",
                        Dropped::PeerNotReachable => "peer not reachable yet",
                    }).or_default() += 1;
                }
            }
            if !dropped.is_empty() && last_report.elapsed() >= Duration::from_secs(60) {
                log(&format!("dropped in the last minute: {dropped:?}"));
                dropped.clear();
                last_report = Instant::now();
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::{GameSettings, Player};

    fn user(id: u32) -> UserId {
        UserId::new(id).unwrap()
    }

    fn player(id: u32) -> Player {
        Player {
            user_id: user(id),
            persona: format!("p{id}"),
            address: Ipv4Addr::LOCALHOST,
            local_address: Ipv4Addr::LOCALHOST,
            params: Vec::new(),
            flags: 0,
        }
    }

    fn settings() -> GameSettings {
        GameSettings {
            name: "g".into(),
            params: Vec::new(),
            min_size: 2,
            max_size: 9,
            custom_flags: 0,
            system_flags: 0,
            private: false,
            seed: 0,
            password: Vec::new(),
        }
    }

    fn datagram(ticket: u8, src_port: u16, to: Ipv4Addr, payload: &[u8]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&[ticket; TICKET_LEN]);
        out.extend_from_slice(&src_port.to_be_bytes());
        out.extend_from_slice(&to.octets());
        out.extend_from_slice(&7673u16.to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn endpoint(port: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], port))
    }

    #[test]
    fn forwards_between_players_of_one_game_without_their_addresses() {
        let games = Arc::new(GameDirectory::default());
        games.create(player(1), settings()).unwrap();
        games.quick_join(player(2)).unwrap();
        let relay = Relay::new(games, RelayLimits::default());
        relay.issue(Ticket([1; TICKET_LEN]), user(1));
        relay.issue(Ticket([2; TICKET_LEN]), user(2));
        let two = virtual_address(user(2));
        let one = virtual_address(user(1));
        assert_eq!(relay.handle(endpoint(5001), &datagram(1, 7673, two, b"hi")), Err(Dropped::PeerNotReachable));
        let back = relay.handle(endpoint(5002), &datagram(2, 7673, one, b"yo")).unwrap();
        assert_eq!(back.to, endpoint(5001));
        assert_eq!(back.datagram, [&MAGIC[..], &two.octets(), &7673u16.to_be_bytes(), b"yo"].concat());
        let there = relay.handle(endpoint(5001), &datagram(1, 7673, two, b"hi")).unwrap();
        assert_eq!(there.to, endpoint(5002));
        assert!(there.datagram.ends_with(b"hi"));
    }

    #[test]
    fn drops_strangers_unknown_tickets_and_floods() {
        let games = Arc::new(GameDirectory::default());
        games.create(player(1), settings()).unwrap();
        games.create(player(3), settings()).unwrap();
        let relay = Relay::new(games, RelayLimits { max_datagrams: 2, window: Duration::from_secs(60) });
        relay.issue(Ticket([1; TICKET_LEN]), user(1));
        relay.issue(Ticket([3; TICKET_LEN]), user(3));
        let three = virtual_address(user(3));
        assert_eq!(relay.handle(endpoint(1), &datagram(9, 1, three, b"x")), Err(Dropped::UnknownTicket));
        assert_eq!(relay.handle(endpoint(1), &datagram(1, 1, three, b"x")), Err(Dropped::NotInSameGame));
        assert_eq!(relay.handle(endpoint(1), b"PRY1short"), Err(Dropped::Malformed));
        assert_eq!(relay.handle(endpoint(1), &datagram(1, 1, three, b"x")), Err(Dropped::NotInSameGame));
        assert_eq!(relay.handle(endpoint(1), &datagram(1, 1, three, b"x")), Err(Dropped::RateLimited));
        relay.revoke(Ticket([3; TICKET_LEN]));
        assert_eq!(relay.handle(endpoint(1), &datagram(3, 1, three, b"x")), Err(Dropped::UnknownTicket));
    }

    #[test]
    fn a_new_ticket_replaces_the_old_one() {
        let relay = Relay::new(Arc::new(GameDirectory::default()), RelayLimits::default());
        relay.issue(Ticket([1; TICKET_LEN]), user(1));
        relay.issue(Ticket([4; TICKET_LEN]), user(1));
        let any = virtual_address(user(2));
        assert_eq!(relay.handle(endpoint(1), &datagram(1, 1, any, b"x")), Err(Dropped::UnknownTicket));
        assert_eq!(relay.handle(endpoint(1), &datagram(4, 1, any, b"x")), Err(Dropped::NotInSameGame));
    }

    #[test]
    fn virtual_addresses_are_in_the_shared_range() {
        assert_eq!(virtual_address(user(1)), Ipv4Addr::new(100, 64, 0, 1));
        assert_eq!(virtual_address(user(0x0001_0203)), Ipv4Addr::new(100, 65, 2, 3));
    }
}
