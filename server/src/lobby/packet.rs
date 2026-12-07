//! Lobby packet framing.
//!
//! Every packet is a 12-byte header followed by a body:
//!
//! ```text
//! offset 0  command  4 bytes, e.g. "@dir"
//! offset 4  code     4 bytes, zero in requests; a status in some replies
//! offset 8  length   u32 big-endian, header included
//! offset 12 body     length - 12 bytes
//! ```
//!
//! [`FrameDecoder`] cuts a byte stream into packets. It never buffers more than
//! one maximum-size packet: a header announcing a longer packet is rejected
//! before its body is read (docs/ONLINE-SECURITY.md, rule 10).

use std::fmt;

/// Size of the packet header.
pub const HEADER_LEN: usize = 12;

/// A four-byte command or code, as sent on the wire.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tag(pub [u8; 4]);

impl Tag {
    /// The all-zero code that requests and successful replies carry.
    pub const ZERO: Tag = Tag([0; 4]);

    pub const fn new(bytes: &[u8; 4]) -> Self {
        Tag(*bytes)
    }
}

impl fmt::Debug for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for Tag {
    /// Printable bytes as text, anything else as `\xNN`, so a tag from the
    /// network can be logged without writing control characters.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for &byte in &self.0 {
            if byte.is_ascii_graphic() {
                write!(f, "{}", byte as char)?;
            } else {
                write!(f, "\\x{byte:02x}")?;
            }
        }
        Ok(())
    }
}

/// One lobby packet. The body is kept as bytes; [`crate::lobby::fields`]
/// parses the `KEY=value` form most commands use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub command: Tag,
    pub code: Tag,
    pub body: Vec<u8>,
}

impl Packet {
    pub fn new(command: Tag, code: Tag, body: Vec<u8>) -> Self {
        Self { command, code, body }
    }

    /// Wire form of the packet. Fails only when the body cannot be described
    /// by the 32-bit length field.
    pub fn encode(&self) -> Result<Vec<u8>, FrameError> {
        let total = HEADER_LEN
            .checked_add(self.body.len())
            .and_then(|total| u32::try_from(total).ok())
            .ok_or(FrameError::TooLong { announced: u64::MAX, limit: u32::MAX as usize })?;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&self.command.0);
        out.extend_from_slice(&self.code.0);
        out.extend_from_slice(&total.to_be_bytes());
        out.extend_from_slice(&self.body);
        Ok(out)
    }
}

/// Why a byte stream is not valid lobby framing. Any of these ends the connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The length field is smaller than the header itself.
    TooShort { announced: u64 },
    /// The length field is over the decoder's limit.
    TooLong { announced: u64, limit: usize },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::TooShort { announced } => write!(f, "packet length {announced} is shorter than its header"),
            FrameError::TooLong { announced, limit } => write!(f, "packet length {announced} is over the limit of {limit}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Cuts a byte stream into packets, holding at most one packet's bytes.
pub struct FrameDecoder {
    max_packet_len: usize,
    buffer: Vec<u8>,
}

impl FrameDecoder {
    /// `max_packet_len` counts the header; it is raised to the header size if smaller.
    pub fn new(max_packet_len: usize) -> Self {
        Self { max_packet_len: max_packet_len.max(HEADER_LEN), buffer: Vec::new() }
    }

    /// How many more bytes the decoder can take before it must yield a packet.
    /// Read at most this much from the network so the buffer stays bounded.
    pub fn wanted(&self) -> usize {
        match self.announced_len() {
            Some(Ok(total)) => total - self.buffer.len(),
            _ => HEADER_LEN - self.buffer.len().min(HEADER_LEN),
        }
    }

    /// Adds bytes from the stream. Takes at most [`wanted`](Self::wanted)
    /// bytes and returns how many it took, so the caller keeps the rest for the
    /// next call; this bounds the buffer even when the caller hands it a large slice.
    pub fn push(&mut self, data: &[u8]) -> usize {
        let take = data.len().min(self.wanted());
        self.buffer.extend_from_slice(&data[..take]);
        take
    }

    /// The next complete packet, if one is buffered.
    pub fn next_packet(&mut self) -> Result<Option<Packet>, FrameError> {
        let total = match self.announced_len() {
            None => return Ok(None),
            Some(result) => result?,
        };
        if self.buffer.len() < total {
            return Ok(None);
        }
        let body = self.buffer.split_off(HEADER_LEN);
        let header = std::mem::take(&mut self.buffer);
        Ok(Some(Packet {
            command: Tag(header[0..4].try_into().expect("4 bytes")),
            code: Tag(header[4..8].try_into().expect("4 bytes")),
            body,
        }))
    }

    /// True when no partial packet is buffered.
    pub fn is_idle(&self) -> bool {
        self.buffer.is_empty()
    }

    /// The packet length from a buffered header, checked against the limits.
    fn announced_len(&self) -> Option<Result<usize, FrameError>> {
        let field: [u8; 4] = self.buffer.get(8..HEADER_LEN)?.try_into().ok()?;
        let announced = u32::from_be_bytes(field);
        Some(match usize::try_from(announced) {
            Ok(total) if total < HEADER_LEN => Err(FrameError::TooShort { announced: announced.into() }),
            Ok(total) if total <= self.max_packet_len => Ok(total),
            _ => Err(FrameError::TooLong { announced: announced.into(), limit: self.max_packet_len }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The game's first packet, as captured.
    const TIC: &[u8] = b"@tic\0\0\0\0\0\0\0\x17RC4+MD5-V2\0";

    fn decode_all(decoder: &mut FrameDecoder, mut data: &[u8]) -> Result<Vec<Packet>, FrameError> {
        let mut packets = Vec::new();
        loop {
            let taken = decoder.push(data);
            data = &data[taken..];
            match decoder.next_packet()? {
                Some(packet) => packets.push(packet),
                None if data.is_empty() || taken == 0 => return Ok(packets),
                None => {}
            }
        }
    }

    #[test]
    fn decodes_captured_tic() {
        let mut decoder = FrameDecoder::new(1024);
        let packets = decode_all(&mut decoder, TIC).unwrap();
        assert_eq!(packets, vec![Packet::new(Tag::new(b"@tic"), Tag::ZERO, b"RC4+MD5-V2\0".to_vec())]);
        assert!(decoder.is_idle());
    }

    #[test]
    fn encode_round_trips() {
        let packet = Packet::new(Tag::new(b"@tic"), Tag::ZERO, b"RC4+MD5-V2\0".to_vec());
        assert_eq!(packet.encode().unwrap(), TIC);
    }

    #[test]
    fn decodes_byte_by_byte_and_back_to_back() {
        let stream = [TIC, TIC].concat();
        let mut decoder = FrameDecoder::new(1024);
        let mut packets = Vec::new();
        for byte in &stream {
            assert_eq!(decoder.push(std::slice::from_ref(byte)), 1);
            if let Some(packet) = decoder.next_packet().unwrap() {
                packets.push(packet);
            }
        }
        assert_eq!(packets.len(), 2);
    }

    #[test]
    fn push_never_takes_past_the_current_packet() {
        let stream = [TIC, TIC].concat();
        let mut decoder = FrameDecoder::new(1024);
        assert_eq!(decoder.push(&stream), HEADER_LEN);
        assert_eq!(decoder.push(&stream[HEADER_LEN..]), TIC.len() - HEADER_LEN);
        assert!(decoder.next_packet().unwrap().is_some());
    }

    #[test]
    fn rejects_length_shorter_than_header() {
        let mut decoder = FrameDecoder::new(1024);
        decoder.push(b"@tic\0\0\0\0\0\0\0\x0b");
        assert_eq!(decoder.next_packet(), Err(FrameError::TooShort { announced: 11 }));
    }

    #[test]
    fn rejects_oversized_packet_before_reading_its_body() {
        let mut decoder = FrameDecoder::new(64);
        decoder.push(b"@dir\0\0\0\0\xff\xff\xff\xff");
        assert_eq!(decoder.next_packet(), Err(FrameError::TooLong { announced: 0xffff_ffff, limit: 64 }));
    }

    #[test]
    fn header_only_packet_has_empty_body() {
        let mut decoder = FrameDecoder::new(64);
        decoder.push(b"ping\0\0\0\0\0\0\0\x0c");
        assert_eq!(decoder.next_packet().unwrap().unwrap().body, b"");
    }

    #[test]
    fn tag_display_escapes_control_bytes() {
        assert_eq!(Tag::new(b"@d\x00\n").to_string(), "@d\\x00\\x0a");
    }
}
