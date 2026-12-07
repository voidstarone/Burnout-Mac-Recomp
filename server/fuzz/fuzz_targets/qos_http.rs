//! The QoS HTTP request parser must never panic, and must never accept a head
//! longer than the limit.
#![no_main]

use libfuzzer_sys::fuzz_target;
use paradise_server::qos::http::{parse_request, MAX_HEAD_LEN};

fuzz_target!(|data: &[u8]| {
    if let Ok(request) = parse_request(data) {
        let end = data.windows(4).position(|w| w == b"\r\n\r\n").expect("a parsed head ends with CRLF CRLF");
        assert!(end + 4 <= MAX_HEAD_LEN);
        let _ = (request.get("vers"), request.number("frid"));
    }
});
