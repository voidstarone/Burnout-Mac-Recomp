//! One lobby TCP connection: frames packets, hands each to a [`Responder`],
//! writes its replies.
//!
//! The connection is closed, never left waiting, on any framing error, a
//! rejected packet, an idle timeout or too many packets in a window
//! (docs/ONLINE-SECURITY.md, rules 10 and 11). While the client is quiet the
//! responder's keep-alive, if it has one, is sent every keep-alive interval;
//! a client that answers nothing for the idle timeout is dropped.

use super::packet::{FrameDecoder, FrameError, Packet, Tag};
use crate::serving::TimedStream;
use std::fmt;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

/// Decides what to send back for each packet of one connection.
pub trait Responder {
    /// Replies to send, in order. An error closes the connection.
    fn respond(&mut self, packet: &Packet) -> Result<Vec<Packet>, Rejection>;

    /// Sent when the client has been quiet for a keep-alive interval; `None`
    /// sends nothing.
    fn keepalive(&self) -> Option<Packet> {
        None
    }

    /// Packets other connections queued for this one (pushes such as `+mgm`),
    /// sent between the client's packets. Polled every `push_poll`.
    fn pushes(&mut self) -> Vec<Packet> {
        Vec::new()
    }
}

/// Why a responder refused a packet. Logged as a security event, so it
/// carries no packet contents (rule 13).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejection {
    pub command: Tag,
    pub reason: String,
}

impl Rejection {
    pub fn new(command: Tag, reason: impl fmt::Display) -> Self {
        Self { command, reason: reason.to_string() }
    }
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} rejected: {}", self.command, self.reason)
    }
}

/// Limits for one connection.
#[derive(Clone, Copy, Debug)]
pub struct ConnectionLimits {
    /// Largest packet, header included.
    pub max_packet_len: usize,
    /// Most packets accepted in one `packet_window`.
    pub max_packets: u32,
    pub packet_window: Duration,
    /// Longest the client may send nothing.
    pub idle_timeout: Duration,
    /// How long the client is quiet before the keep-alive goes out; shorter
    /// than `idle_timeout` so the reply arrives in time.
    pub keepalive_interval: Duration,
    /// How often queued pushes are looked for while the client is quiet.
    pub push_poll: Duration,
}

impl Default for ConnectionLimits {
    fn default() -> Self {
        Self {
            max_packet_len: 4096,
            max_packets: 256,
            packet_window: Duration::from_secs(60),
            idle_timeout: Duration::from_secs(60),
            keepalive_interval: Duration::from_secs(20),
            push_poll: Duration::from_millis(100),
        }
    }
}

/// How a connection ended.
#[derive(Debug)]
pub enum Closed {
    /// The peer closed between packets.
    ByPeer,
    /// The peer closed in the middle of a packet.
    Truncated,
    Framing(FrameError),
    Rejected(Rejection),
    PacketLimit,
    Io(io::Error),
}

impl fmt::Display for Closed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Closed::ByPeer => write!(f, "closed by peer"),
            Closed::Truncated => write!(f, "closed by peer in the middle of a packet"),
            Closed::Framing(error) => write!(f, "framing error: {error}"),
            Closed::Rejected(rejection) => rejection.fmt(f),
            Closed::PacketLimit => write!(f, "packet limit reached"),
            Closed::Io(error) if is_timeout(error) => write!(f, "idle timeout"),
            Closed::Io(error) => write!(f, "i/o error: {error}"),
        }
    }
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

/// Runs one connection until it ends. `stream` must already have its read
/// timeout set to `limits.push_poll` (see [`serve_timed`]). `observe` sees
/// every packet in and out, for logging.
pub fn serve<S: Read + Write + ?Sized>(
    stream: &mut S,
    responder: &mut dyn Responder,
    limits: &ConnectionLimits,
    observe: &mut dyn FnMut(Direction, &Packet),
) -> Closed {
    let mut decoder = FrameDecoder::new(limits.max_packet_len);
    let mut buffer = vec![0u8; limits.max_packet_len.max(super::packet::HEADER_LEN)];
    let mut packets = 0u32;
    let mut window_start = Instant::now();
    let mut last_heard = Instant::now();
    let mut quiet_since = Instant::now();
    let send = |stream: &mut S, observe: &mut dyn FnMut(Direction, &Packet), packet: &Packet| {
        observe(Direction::Out, packet);
        stream.write_all(&packet.encode().expect("server packets are small"))
    };
    loop {
        // Pushes go out only between packets, never inside one being read.
        if decoder.is_idle() {
            for push in responder.pushes() {
                if let Err(e) = send(stream, observe, &push) {
                    return Closed::Io(e);
                }
            }
        }
        let wanted = decoder.wanted().min(buffer.len());
        let read = match stream.read(&mut buffer[..wanted]) {
            Ok(0) if decoder.is_idle() => return Closed::ByPeer,
            Ok(0) => return Closed::Truncated,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if is_timeout(&e) && last_heard.elapsed() < limits.idle_timeout => {
                if quiet_since.elapsed() >= limits.keepalive_interval {
                    quiet_since = Instant::now();
                    if let Some(keepalive) = responder.keepalive().filter(|_| decoder.is_idle()) {
                        if let Err(e) = send(stream, observe, &keepalive) {
                            return Closed::Io(e);
                        }
                    }
                }
                continue;
            }
            Err(e) if is_timeout(&e) => return Closed::Io(io::ErrorKind::TimedOut.into()),
            Err(e) => return Closed::Io(e),
        };
        last_heard = Instant::now();
        quiet_since = last_heard;
        let taken = decoder.push(&buffer[..read]);
        debug_assert_eq!(taken, read, "read only what the decoder wants");
        let packet = match decoder.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => continue,
            Err(e) => return Closed::Framing(e),
        };
        if window_start.elapsed() >= limits.packet_window {
            window_start = Instant::now();
            packets = 0;
        }
        packets += 1;
        if packets > limits.max_packets {
            return Closed::PacketLimit;
        }
        observe(Direction::In, &packet);
        let replies = match responder.respond(&packet) {
            Ok(replies) => replies,
            Err(rejection) => return Closed::Rejected(rejection),
        };
        for reply in &replies {
            if let Err(e) = send(stream, observe, reply) {
                return Closed::Io(e);
            }
        }
    }
}

/// Runs one connection (plain TCP or the TLS tunnel), setting its timeouts first.
pub fn serve_timed(
    stream: &mut dyn TimedStream,
    responder: &mut dyn Responder,
    limits: &ConnectionLimits,
    observe: &mut dyn FnMut(Direction, &Packet),
) -> Closed {
    let poll = limits.push_poll.min(limits.keepalive_interval).max(Duration::from_millis(1));
    if let Err(e) = stream.set_timeouts(Some(poll), Some(limits.idle_timeout)) {
        return Closed::Io(e);
    }
    serve(stream, responder, limits, observe)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    In,
    Out,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A stream that reads from a fixed input and records what is written.
    /// A read at one of `timeouts_at` input positions first fails with a
    /// timeout, once.
    struct Script {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
        timeouts_at: Vec<u64>,
    }

    impl Read for Script {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let at = self.input.position();
            if let Some(i) = self.timeouts_at.iter().position(|&t| t == at) {
                self.timeouts_at.remove(i);
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.input.read(buf)
        }
    }

    impl Write for Script {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.output.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Echoes `ping` packets and rejects anything else; keeps alive with `kale`.
    struct Echo;

    impl Responder for Echo {
        fn respond(&mut self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
            if packet.command == Tag::new(b"ping") {
                Ok(vec![packet.clone()])
            } else {
                Err(Rejection::new(packet.command, "not ping"))
            }
        }

        fn keepalive(&self) -> Option<Packet> {
            Some(Packet::new(Tag::new(b"kale"), Tag::ZERO, vec![0]))
        }
    }

    fn run_with_timeouts(input: &[u8], timeouts_at: Vec<u64>, limits: ConnectionLimits) -> (Closed, Vec<u8>) {
        let mut stream = Script { input: Cursor::new(input.to_vec()), output: Vec::new(), timeouts_at };
        let closed = serve(&mut stream, &mut Echo, &limits, &mut |_, _| {});
        (closed, stream.output)
    }

    fn run(input: &[u8], limits: ConnectionLimits) -> (Closed, Vec<u8>) {
        run_with_timeouts(input, Vec::new(), limits)
    }

    const KALE: &[u8] = b"kale\0\0\0\0\0\0\0\x0d\0";

    #[test]
    fn quiet_client_gets_keepalive_between_packets_only() {
        // Timeouts before the first packet, in the middle of the second, and after it.
        let limits = ConnectionLimits { keepalive_interval: Duration::ZERO, ..ConnectionLimits::default() };
        let (closed, output) = run_with_timeouts(&[PING, PING].concat(), vec![0, 18, 26], limits);
        assert!(matches!(closed, Closed::ByPeer));
        assert_eq!(output, [KALE, PING, PING, KALE].concat());
    }

    #[test]
    fn silent_client_is_dropped_after_the_idle_timeout() {
        let limits = ConnectionLimits { idle_timeout: Duration::ZERO, ..ConnectionLimits::default() };
        let (closed, output) = run_with_timeouts(PING, vec![0], limits);
        assert!(matches!(closed, Closed::Io(ref e) if is_timeout(e)));
        assert!(output.is_empty());
    }

    const PING: &[u8] = b"ping\0\0\0\0\0\0\0\x0dx";

    #[test]
    fn keepalive_waits_for_the_interval() {
        let (_, output) = run_with_timeouts(PING, vec![0, 0, 0], ConnectionLimits::default());
        assert_eq!(output, PING, "polls shorter than the interval send nothing");
    }

    /// Echoes like [`Echo`] and has one push queued.
    struct Pusher(Vec<Packet>);

    impl Responder for Pusher {
        fn respond(&mut self, packet: &Packet) -> Result<Vec<Packet>, Rejection> {
            Echo.respond(packet)
        }

        fn pushes(&mut self) -> Vec<Packet> {
            std::mem::take(&mut self.0)
        }
    }

    #[test]
    fn queued_pushes_go_out_between_packets() {
        let push = Packet::new(Tag::new(b"+mgm"), Tag::ZERO, vec![0]);
        let mut stream = Script { input: Cursor::new(PING.to_vec()), output: Vec::new(), timeouts_at: vec![5] };
        let mut responder = Pusher(vec![push.clone()]);
        serve(&mut stream, &mut responder, &ConnectionLimits::default(), &mut |_, _| {});
        assert_eq!(stream.output, [push.encode().unwrap().as_slice(), PING].concat());
    }

    #[test]
    fn replies_to_each_packet_then_sees_peer_close() {
        let (closed, output) = run(&[PING, PING].concat(), ConnectionLimits::default());
        assert!(matches!(closed, Closed::ByPeer));
        assert_eq!(output, [PING, PING].concat());
    }

    #[test]
    fn rejection_closes_without_reply() {
        let (closed, output) = run(b"pong\0\0\0\0\0\0\0\x0c", ConnectionLimits::default());
        assert!(matches!(closed, Closed::Rejected(_)));
        assert!(output.is_empty());
    }

    #[test]
    fn truncated_packet_is_reported() {
        let (closed, _) = run(&PING[..5], ConnectionLimits::default());
        assert!(matches!(closed, Closed::Truncated));
    }

    #[test]
    fn packet_limit_closes() {
        let limits = ConnectionLimits { max_packets: 1, ..ConnectionLimits::default() };
        let (closed, output) = run(&[PING, PING].concat(), limits);
        assert!(matches!(closed, Closed::PacketLimit));
        assert_eq!(output, PING);
    }

    #[test]
    fn oversized_packet_closes() {
        let limits = ConnectionLimits { max_packet_len: 12, ..ConnectionLimits::default() };
        let (closed, _) = run(PING, limits);
        assert!(matches!(closed, Closed::Framing(FrameError::TooLong { .. })));
    }
}
