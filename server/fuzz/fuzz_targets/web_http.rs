//! The website's request parser must never panic, never accept a head or
//! body over its limits, never take more bytes than it was given, and must
//! read a request the same way whether it arrives whole or cut short.
#![no_main]

use libfuzzer_sys::fuzz_target;
use paradise_server::web::form::{cookie, Form};
use paradise_server::web::http::{parse_request, Parsed, MAX_BODY_LEN, MAX_HEAD_LEN};

fuzz_target!(|data: &[u8]| {
    match parse_request(data) {
        Ok(Parsed::Complete(request, used)) => {
            assert!(used <= data.len());
            assert!(request.body.len() <= MAX_BODY_LEN);
            assert!(used - request.body.len() <= MAX_HEAD_LEN);
            assert!(request.path.starts_with('/') && !request.path.contains(['\r', '\n']));
            // The same request with trailing bytes cut off is incomplete or the same.
            if used > 0 {
                assert_eq!(parse_request(&data[..used - 1]).ok().map(|p| matches!(p, Parsed::Complete(..))), Some(false));
            }
            let _ = request.query_code("m");
            let _ = Form::parse(&request.body).map(|form| form.get("csrf").map(str::len));
            if let Some(header) = request.header("cookie") {
                let _ = cookie(header, "__Host-session");
            }
        }
        Ok(Parsed::Incomplete) => assert!(data.len() < MAX_HEAD_LEN + MAX_BODY_LEN + 1),
        Err(error) => assert!(error.status() >= 400),
    }
});
