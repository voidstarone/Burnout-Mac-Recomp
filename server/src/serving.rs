//! Byte-stream services and the listeners that feed them.
//!
//! The same service (redirector, lobby, QoS HTTP) runs over a plain TCP
//! connection in local development and over a TLS 1.3 connection from the
//! public tunnel (`crate::tunnel`). Services see only [`TimedStream`], so
//! they do not depend on which transport carries them.

use crate::limits::{AddressLimiter, ConnectionLimiter};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// A connected byte stream whose blocking reads and writes can time out.
pub trait TimedStream: Read + Write {
    /// Time allowed for each read and each write.
    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> io::Result<()>;
    /// A moment after which every read and write fails (`TimedOut`), however
    /// slowly the client trickles bytes; `None` lifts it. Streams that cannot
    /// keep one ignore it.
    fn set_deadline(&mut self, _deadline: Option<Instant>) {}
}

impl TimedStream for TcpStream {
    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(read)?;
        self.set_write_timeout(write)
    }
}

/// A TCP stream with per-operation timeouts and an overall deadline.
///
/// Each socket read or write may wait at most the smaller of its timeout and
/// the time left before the deadline. That bounds a whole TLS record or
/// handshake too: rustls reads the socket in a loop until a record is
/// complete, so a per-read timeout alone would let a client that sends one
/// byte every few seconds hold the connection for hours (slow-loris).
pub struct DeadlineStream {
    tcp: TcpStream,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
    deadline: Option<Instant>,
}

impl DeadlineStream {
    pub fn new(tcp: TcpStream) -> Self {
        Self { tcp, read_timeout: None, write_timeout: None, deadline: None }
    }

    /// The timeout for the next operation, or `TimedOut` past the deadline.
    fn limit(&self, timeout: Option<Duration>) -> io::Result<Option<Duration>> {
        let Some(deadline) = self.deadline else {
            return Ok(timeout);
        };
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "connection deadline passed"));
        }
        Ok(Some(timeout.map_or(left, |timeout| timeout.min(left))))
    }
}

impl Read for DeadlineStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let timeout = self.limit(self.read_timeout)?;
        self.tcp.set_read_timeout(timeout)?;
        self.tcp.read(buffer)
    }
}

impl Write for DeadlineStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let timeout = self.limit(self.write_timeout)?;
        self.tcp.set_write_timeout(timeout)?;
        self.tcp.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

impl TimedStream for DeadlineStream {
    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> io::Result<()> {
        self.read_timeout = read;
        self.write_timeout = write;
        Ok(())
    }

    fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }
}

impl<C, D> TimedStream for rustls::StreamOwned<C, DeadlineStream>
where
    C: std::ops::DerefMut<Target = rustls::ConnectionCommon<D>>,
    D: rustls::SideData,
{
    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> io::Result<()> {
        self.sock.set_timeouts(read, write)
    }

    fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.sock.set_deadline(deadline);
    }
}

/// Time a TLS client gets to finish the handshake (and, for the tunnel, to
/// send its header); the service sets its own deadlines after that.
pub const TLS_HANDSHAKE_DEADLINE: Duration = Duration::from_secs(10);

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
            let stream = match stream {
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
                service.serve(&mut DeadlineStream::new(stream), peer, id);
                drop((slot, address_slot));
            });
        }
    })
}

/// Accepts TLS connections on `listener`; each is handed, on its own thread,
/// to `service`, which sees the decrypted stream (the handshake completes
/// on its first read, within the timeouts it sets). The connection ends
/// with a TLS close_notify.
pub fn spawn_tls_listener(
    name: &'static str,
    listener: TcpListener,
    config: Arc<ServerConfig>,
    service: Arc<dyn StreamService>,
    limits: ListenerLimits,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        for (id, stream) in (1u64..).zip(listener.incoming()) {
            let tcp = match stream {
                Ok(tcp) => tcp,
                Err(e) => {
                    eprintln!("[{name}] accept failed: {e}");
                    continue;
                }
            };
            let Ok(peer) = tcp.peer_addr() else { continue };
            let Some(slot) = limits.total.claim() else {
                eprintln!("[{name}] connection from {peer} refused: limit of {} open connections", limits.total.max());
                continue;
            };
            let Some(address_slot) = limits.per_address.claim(peer.ip()) else {
                eprintln!("[{name}] connection from {peer} refused: limit per address");
                continue;
            };
            let config = Arc::clone(&config);
            let service = Arc::clone(&service);
            thread::spawn(move || {
                match ServerConnection::new(config) {
                    Ok(connection) => {
                        let mut socket = DeadlineStream::new(tcp);
                        socket.set_deadline(Some(Instant::now() + TLS_HANDSHAKE_DEADLINE));
                        let _ = socket.set_timeouts(Some(TLS_HANDSHAKE_DEADLINE), Some(TLS_HANDSHAKE_DEADLINE));
                        let mut stream = StreamOwned::new(connection, socket);
                        // Finish the handshake within the deadline before the service
                        // starts. One `complete_io` may return after any progress.
                        while stream.conn.is_handshaking() {
                            let outcome = match stream.conn.complete_io(&mut stream.sock) {
                                Ok((0, 0)) => Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
                                other => other,
                            };
                            if let Err(e) = outcome {
                                eprintln!("[{name} {id}] {peer}: TLS handshake: {e}");
                                drop((slot, address_slot));
                                return;
                            }
                        }
                        service.serve(&mut stream, peer, id);
                        // The close_notify gets a moment of its own.
                        stream.sock.set_deadline(Some(Instant::now() + Duration::from_secs(2)));
                        stream.conn.send_close_notify();
                        let _ = stream.conn.complete_io(&mut stream.sock);
                    }
                    Err(e) => eprintln!("[{name} {id}] {peer}: {e}"),
                }
                drop((slot, address_slot));
            });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn a_trickling_client_is_cut_off_at_the_deadline() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let client = thread::spawn(move || {
            let mut tcp = TcpStream::connect(address).unwrap();
            // One byte every 50 ms: each read succeeds well within its timeout.
            for _ in 0..40 {
                if tcp.write_all(b"x").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let (tcp, _) = listener.accept().unwrap();
        let mut stream = DeadlineStream::new(tcp);
        stream.set_timeouts(Some(Duration::from_secs(5)), Some(Duration::from_secs(5))).unwrap();
        let started = Instant::now();
        stream.set_deadline(Some(started + Duration::from_millis(300)));
        let mut buffer = [0u8; 100];
        let error = stream.read_exact(&mut buffer).expect_err("deadline");
        assert!(matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock), "{error:?}");
        assert!(started.elapsed() < Duration::from_millis(900), "{:?}", started.elapsed());
        stream.set_deadline(None);
        drop(stream);
        let _ = client.join();
    }
}
