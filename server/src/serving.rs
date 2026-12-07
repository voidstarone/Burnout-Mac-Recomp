//! Byte-stream services and the listeners that feed them.
//!
//! The same service (redirector, lobby, QoS HTTP) runs over a plain TCP
//! connection in local development and over a TLS 1.3 connection from the
//! public tunnel (`crate::tunnel`). Services see only [`TimedStream`], so
//! they do not depend on which transport carries them.

use crate::limits::{AddressLimiter, ConnectionLimiter};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// A connected byte stream whose blocking reads and writes can time out.
pub trait TimedStream: Read + Write {
    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> io::Result<()>;
}

impl TimedStream for TcpStream {
    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(read)?;
        self.set_write_timeout(write)
    }
}

impl<C, D> TimedStream for rustls::StreamOwned<C, TcpStream>
where
    C: std::ops::DerefMut<Target = rustls::ConnectionCommon<D>>,
    D: rustls::SideData,
{
    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> io::Result<()> {
        self.sock.set_timeouts(read, write)
    }
}

/// Serves one connection of a protocol until it ends.
pub trait StreamService: Send + Sync {
    /// `id` numbers connections for the log; `peer` is the client's address.
    fn serve(&self, stream: &mut dyn TimedStream, peer: SocketAddr, id: u64);
}

/// Caps shared by every connection a listener accepts (rule 11).
#[derive(Clone)]
pub struct ListenerLimits {
    pub total: Arc<ConnectionLimiter>,
    pub per_address: Arc<AddressLimiter>,
}

impl ListenerLimits {
    pub fn new(total: usize, per_address: usize) -> Self {
        Self { total: ConnectionLimiter::new(total), per_address: AddressLimiter::new(per_address) }
    }
}

/// Accepts plain TCP connections on `listener`, each served by `service` on
/// its own thread. For local development and the loopback side of a proxy;
/// the public server uses `crate::tunnel` instead.
pub fn spawn_plain_listener(
    name: &'static str,
    listener: TcpListener,
    service: Arc<dyn StreamService>,
    limits: ListenerLimits,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        for (id, stream) in (1u64..).zip(listener.incoming()) {
            let mut stream = match stream {
                Ok(stream) => stream,
                Err(e) => {
                    eprintln!("[{name}] accept failed: {e}");
                    continue;
                }
            };
            let Ok(peer) = stream.peer_addr() else { continue };
            let Some(slot) = limits.total.claim() else {
                eprintln!("[{name}] connection from {peer} refused: limit of {} open connections", limits.total.max());
                continue;
            };
            let Some(address_slot) = limits.per_address.claim(peer.ip()) else {
                eprintln!("[{name}] connection from {peer} refused: limit per address");
                continue;
            };
            let service = Arc::clone(&service);
            thread::spawn(move || {
                service.serve(&mut stream, peer, id);
                drop((slot, address_slot));
            });
        }
    })
}
