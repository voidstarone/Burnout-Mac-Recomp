//! Password decoding: any value under any key either fails or yields a
//! password that encodes back to a value decoding to the same password.
#![no_main]

use libfuzzer_sys::fuzz_target;
use paradise_server::lobby::password::{decode, encode, MAX_PASSWORD_LEN};

fuzz_target!(|input: (Vec<u8>, Vec<u8>)| {
    let (key, value) = input;
    if let Ok(password) = decode(&key, &value) {
        assert!(!password.as_bytes().is_empty() && password.as_bytes().len() <= MAX_PASSWORD_LEN);
        let again = encode(&key, password.as_bytes(), b"fuzz").expect("decoded passwords are encodable");
        assert_eq!(decode(&key, &again).expect("re-encoded decodes").as_bytes(), password.as_bytes());
    }
});
