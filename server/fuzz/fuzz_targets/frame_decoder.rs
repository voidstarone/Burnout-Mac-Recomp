//! Framing: any byte stream, fed in chunks of any size, either yields packets
//! that re-encode to the bytes consumed or a framing error; the buffer never
//! grows past one maximum-size packet.
#![no_main]

use libfuzzer_sys::fuzz_target;
use paradise_server::lobby::packet::FrameDecoder;

const MAX_PACKET: usize = 512;

fuzz_target!(|input: (Vec<u8>, Vec<u8>)| {
    let (data, chunk_sizes) = input;
    let mut decoder = FrameDecoder::new(MAX_PACKET);
    let mut rest = data.as_slice();
    let mut consumed = Vec::new();
    let mut sizes = chunk_sizes.iter().map(|&s| s as usize + 1).cycle();
    while !rest.is_empty() {
        let chunk = sizes.next().unwrap_or(rest.len()).min(rest.len());
        let taken = decoder.push(&rest[..chunk]);
        assert!(taken <= chunk);
        consumed.extend_from_slice(&rest[..taken]);
        rest = &rest[taken..];
        match decoder.next_packet() {
            Ok(Some(packet)) => {
                let bytes = packet.encode().expect("small packet");
                assert!(bytes.len() <= MAX_PACKET);
                assert_eq!(bytes, consumed);
                consumed.clear();
            }
            Ok(None) => assert!(taken > 0 || rest.is_empty()),
            Err(_) => return,
        }
    }
});
