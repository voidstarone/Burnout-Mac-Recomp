//! Field bodies: whatever parses re-encodes to a body that parses to the same
//! fields, within the limits.
#![no_main]

use libfuzzer_sys::fuzz_target;
use paradise_server::lobby::fields::{FieldLimits, Fields};

fuzz_target!(|body: &[u8]| {
    let limits = FieldLimits { max_fields: 8, max_key_len: 8, max_value_len: 64 };
    if let Ok(fields) = Fields::parse(body, &limits) {
        assert!(fields.len() <= limits.max_fields);
        let again = Fields::parse(&fields.encode(), &limits).expect("encoded body parses");
        assert_eq!(again, fields);
    }
});
