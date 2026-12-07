//! A lobby protocol (redirector or lobby proper) as a [`StreamService`]: one
//! responder per connection, driven by [`connection::serve_timed`].

use super::connection::{self, Closed, ConnectionLimits, Direction, Responder};
use super::packet::Packet;
use crate::serving::{StreamService, TimedStream};
use std::net::{IpAddr, SocketAddr};

/// Where a lobby service reports connections and packets.
pub trait LobbyLog: Send + Sync {
    fn opened(&self, name: &str, id: u64, peer: SocketAddr);
    fn packet(&self, name: &str, id: u64, direction: Direction, packet: &Packet);
    fn closed(&self, name: &str, id: u64, peer: SocketAddr, closed: &Closed);
}

/// Makes the responder for a new connection from the given address.
pub type ResponderFactory = Box<dyn Fn(IpAddr) -> Box<dyn Responder> + Send + Sync>;

pub struct LobbyStreamService {
    name: &'static str,
    new_responder: ResponderFactory,
    limits: ConnectionLimits,
    log: std::sync::Arc<dyn LobbyLog>,
}

impl LobbyStreamService {
    pub fn new(name: &'static str, new_responder: ResponderFactory, log: std::sync::Arc<dyn LobbyLog>) -> Self {
        Self { name, new_responder, limits: ConnectionLimits::default(), log }
    }
}

impl StreamService for LobbyStreamService {
    fn serve(&self, stream: &mut dyn TimedStream, peer: SocketAddr, id: u64) {
        self.log.opened(self.name, id, peer);
        let mut responder = (self.new_responder)(peer.ip());
        let closed = connection::serve_timed(stream, &mut *responder, &self.limits, &mut |direction, packet| {
            self.log.packet(self.name, id, direction, packet)
        });
        self.log.closed(self.name, id, peer, &closed);
    }
}
