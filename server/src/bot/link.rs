//! The bot's lobby connection: packets in and out over a byte stream.

use crate::lobby::packet::{FrameDecoder, Packet};
use std::io::{self, Read, Write};

/// Largest packet the bot accepts from the server.
const MAX_PACKET_LEN: usize = 16 * 1024;

/// Sends and receives lobby packets. [`crate::bot::Bot`] needs only this, so
/// tests can drive it without a network.
pub trait LobbyLink {
    fn send(&mut self, packet: &Packet) -> io::Result<()>;

    /// The next packet, or `None` when none arrived within the link's wait.
    fn receive(&mut self) -> io::Result<Option<Packet>>;
}

/// A [`LobbyLink`] over a stream. Give a `TcpStream` a read timeout: it is
/// how long [`receive`](LobbyLink::receive) waits before returning `None`.
pub struct StreamLink<S> {
    stream: S,
    decoder: FrameDecoder,
}

impl<S: Read + Write> StreamLink<S> {
    pub fn new(stream: S) -> Self {
        Self { stream, decoder: FrameDecoder::new(MAX_PACKET_LEN) }
    }
}

impl<S: Read + Write> LobbyLink for StreamLink<S> {
    fn send(&mut self, packet: &Packet) -> io::Result<()> {
        let bytes = packet.encode().map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        self.stream.write_all(&bytes)
    }

    fn receive(&mut self) -> io::Result<Option<Packet>> {
        let mut buffer = [0u8; 4096];
        loop {
            if let Some(packet) = self.decoder.next_packet().map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))? {
                return Ok(Some(packet));
            }
            let wanted = self.decoder.wanted().min(buffer.len());
            match self.stream.read(&mut buffer[..wanted]) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "server closed the connection")),
                Ok(read) => {
                    self.decoder.push(&buffer[..read]);
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Ok(None),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lobby::packet::Tag;
    use std::io::Cursor;

    /// Reads from a fixed buffer, records writes.
    struct Pipe {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for Pipe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.output.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn round_trips_packets_and_reports_close() {
        let packet = Packet::new(Tag::new(b"~png"), Tag::ZERO, vec![0]);
        let wire = [packet.encode().unwrap(), packet.encode().unwrap()].concat();
        let mut link = StreamLink::new(Pipe { input: Cursor::new(wire), output: Vec::new() });
        assert_eq!(link.receive().unwrap(), Some(packet.clone()));
        assert_eq!(link.receive().unwrap(), Some(packet.clone()));
        assert_eq!(link.receive().unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        link.send(&packet).unwrap();
        assert_eq!(link.stream.output, packet.encode().unwrap());
    }
}
