//! `KEY=value` packet bodies.
//!
//! Most lobby bodies are `KEY=value` fields ended by one NUL byte. Fields are
//! separated by one newline or one space: `@dir` uses newlines, `sele` spaces
//! (`MYGAME=1 GAMES=0 ...`). One separator after the last field is optional
//! (`news` has none, `@dir` has a newline). A value containing spaces is
//! wrapped in double quotes (`BUILDDATE="Feb  2 2009"`). Values are bytes, not
//! UTF-8: the game's `VERS` value is obfuscated into bytes above 0x7f.
//!
//! The parser is strict (docs/ONLINE-SECURITY.md, rule 10): anything outside
//! this grammar, duplicate keys and bodies over the limits are rejected, never
//! repaired.
//!
//! ```text
//! body  = [field *(SEP field) [SEP]] NUL   ; SEP: "\n" or " "
//! field = key "=" value
//! key   = 1*KEY_CHAR                    ; A-Z 0-9 _ -
//! value = *PLAIN | DQUOTE *PLAIN DQUOTE ; PLAIN: 0x20..=0xff except DEL and '"'
//! ```

use std::fmt;

/// Limits on a parsed body.
#[derive(Clone, Copy, Debug)]
pub struct FieldLimits {
    pub max_fields: usize,
    pub max_key_len: usize,
    pub max_value_len: usize,
}

impl Default for FieldLimits {
    fn default() -> Self {
        Self { max_fields: 64, max_key_len: 32, max_value_len: 1024 }
    }
}

/// Why a body is not a valid field list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldError {
    MissingTerminator,
    DataAfterTerminator,
    MissingEquals { line: usize },
    BadKey { line: usize },
    KeyTooLong { line: usize },
    BadValue { line: usize },
    ValueTooLong { line: usize },
    DuplicateKey { line: usize },
    TooManyFields,
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FieldError::MissingTerminator => write!(f, "body is not NUL-terminated"),
            FieldError::DataAfterTerminator => write!(f, "data after the body's NUL terminator"),
            FieldError::MissingEquals { line } => write!(f, "field {line} has no '='"),
            FieldError::BadKey { line } => write!(f, "field {line} has an invalid key"),
            FieldError::KeyTooLong { line } => write!(f, "field {line} key is too long"),
            FieldError::BadValue { line } => write!(f, "field {line} has an invalid value"),
            FieldError::ValueTooLong { line } => write!(f, "field {line} value is too long"),
            FieldError::DuplicateKey { line } => write!(f, "field {line} repeats an earlier key"),
            FieldError::TooManyFields => write!(f, "too many fields"),
        }
    }
}

impl std::error::Error for FieldError {}

/// An ordered list of fields with unique keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    entries: Vec<(String, Vec<u8>)>,
}

impl Fields {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses a body under `limits`.
    pub fn parse(body: &[u8], limits: &FieldLimits) -> Result<Self, FieldError> {
        let (&terminator, text) = body.split_last().ok_or(FieldError::MissingTerminator)?;
        if terminator != 0 {
            return Err(FieldError::MissingTerminator);
        }
        if text.contains(&0) {
            return Err(FieldError::DataAfterTerminator);
        }
        if text.is_empty() {
            return Ok(Self::new());
        }
        let mut fields = Self::new();
        for (index, line) in split_fields(text).enumerate() {
            let number = index + 1;
            if number > limits.max_fields {
                return Err(FieldError::TooManyFields);
            }
            let (key, value) = parse_line(line, number, limits)?;
            if fields.get(&key).is_some() {
                return Err(FieldError::DuplicateKey { line: number });
            }
            fields.entries.push((key, value));
        }
        Ok(fields)
    }

    /// Adds a field. Panics on an invalid key or value or a repeated key:
    /// fields built by the server are fixed by its code, so that is a bug, not input.
    pub fn with(mut self, key: &str, value: impl Into<Vec<u8>>) -> Self {
        let value = value.into();
        assert!(is_valid_key(key.as_bytes()), "invalid lobby key {key:?}");
        assert!(value.iter().all(|&b| is_plain(b)), "invalid lobby value for {key}");
        assert!(self.get(key).is_none(), "repeated lobby key {key}");
        self.entries.push((key.to_owned(), value));
        self
    }

    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_slice())
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Wire form: each field on its own line, values with spaces quoted, NUL at the end.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (key, value) in &self.entries {
            out.extend_from_slice(key.as_bytes());
            out.push(b'=');
            let quote = value.contains(&b' ');
            if quote {
                out.push(b'"');
            }
            out.extend_from_slice(value);
            if quote {
                out.push(b'"');
            }
            out.push(b'\n');
        }
        out.push(0);
        out
    }
}

/// Splits at separators outside double quotes; drops one trailing separator.
/// Unbalanced quotes are left in the last field for [`parse_line`] to reject.
fn split_fields(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let text = match text {
        [rest @ .., b'\n' | b' '] => rest,
        _ => text,
    };
    let mut quoted = false;
    text.split(move |&b| {
        if b == b'"' {
            quoted = !quoted;
        }
        !quoted && (b == b'\n' || b == b' ')
    })
}

fn parse_line(line: &[u8], number: usize, limits: &FieldLimits) -> Result<(String, Vec<u8>), FieldError> {
    let equals = line.iter().position(|&b| b == b'=').ok_or(FieldError::MissingEquals { line: number })?;
    let (key, value) = (&line[..equals], &line[equals + 1..]);
    if key.len() > limits.max_key_len {
        return Err(FieldError::KeyTooLong { line: number });
    }
    if !is_valid_key(key) {
        return Err(FieldError::BadKey { line: number });
    }
    let value = match value {
        [b'"', inner @ .., b'"'] => inner,
        _ => value,
    };
    if value.len() > limits.max_value_len {
        return Err(FieldError::ValueTooLong { line: number });
    }
    if !value.iter().all(|&b| is_plain(b)) {
        return Err(FieldError::BadValue { line: number });
    }
    let key = String::from_utf8(key.to_vec()).expect("keys are ASCII");
    Ok((key, value.to_vec()))
}

/// Undoes the game's `%xx` escaping of field values (it escapes characters
/// such as `=` and `"`, e.g. `LOGD="LD%3d1,..."`). `None` when a `%` is not
/// followed by two hex digits.
pub fn percent_decode(value: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(value.len());
    let mut bytes = value.iter();
    while let Some(&byte) = bytes.next() {
        if byte != b'%' {
            out.push(byte);
            continue;
        }
        let high = (*bytes.next()? as char).to_digit(16)?;
        let low = (*bytes.next()? as char).to_digit(16)?;
        out.push((high * 16 + low) as u8);
    }
    Some(out)
}

fn is_valid_key(key: &[u8]) -> bool {
    !key.is_empty() && key.iter().all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn is_plain(byte: u8) -> bool {
    byte >= 0x20 && byte != 0x7f && byte != b'"'
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The game's `@dir` body, as captured.
    pub const DIR_BODY: &[u8] = b"VERS=\x9b\x82\x95\x92\x8e\x8f\x95\x94un\x96\x85\x88\x89\x83\x8c\x85\x93nq\x9d\n\
SKU=PC\nSLUS=07604772/US\nSDKVERS=6.4.0.0\nBUILDDATE=\"Feb  2 2009\"\n\0";

    fn parse(body: &[u8]) -> Result<Fields, FieldError> {
        Fields::parse(body, &FieldLimits::default())
    }

    #[test]
    fn parses_captured_dir_body() {
        let fields = parse(DIR_BODY).unwrap();
        assert_eq!(fields.keys().collect::<Vec<_>>(), ["VERS", "SKU", "SLUS", "SDKVERS", "BUILDDATE"]);
        assert_eq!(fields.get("SKU"), Some(&b"PC"[..]));
        assert_eq!(fields.get("BUILDDATE"), Some(&b"Feb  2 2009"[..]));
        assert_eq!(fields.get("VERS").unwrap().len(), 21);
    }

    #[test]
    fn encode_round_trips_captured_body() {
        assert_eq!(parse(DIR_BODY).unwrap().encode(), DIR_BODY);
    }

    #[test]
    fn last_newline_is_optional() {
        // The game's `news` request, as captured.
        let fields = parse(b"NAME=client.cfg\0").unwrap();
        assert_eq!(fields.get("NAME"), Some(&b"client.cfg"[..]));
        assert_eq!(fields, parse(b"NAME=client.cfg\n\0").unwrap());
        assert_eq!(parse(b"\n\0"), Err(FieldError::MissingEquals { line: 1 }));
    }

    #[test]
    fn space_separated_fields() {
        // The game's `sele` request, as captured.
        let body = b"MYGAME=1 GAMES=0 ROOMS=0 USERS=1 MESGS=1 MESGTYPES=100728964 STATS=500 RANKS=1 USERSETS=1\0";
        let fields = parse(body).unwrap();
        assert_eq!(fields.len(), 9);
        assert_eq!(fields.get("MESGTYPES"), Some(&b"100728964"[..]));
        assert_eq!(parse(b"A=\"x y\" B=2\0").unwrap().get("A"), Some(&b"x y"[..]));
        assert_eq!(parse(b"A=1  B=2\0"), Err(FieldError::MissingEquals { line: 2 }));
        assert_eq!(parse(b"A=1 \0").unwrap().len(), 1);
        assert_eq!(parse(b"A=\"x y B=2\0"), Err(FieldError::BadValue { line: 1 }));
    }

    #[test]
    fn empty_body_is_only_a_terminator() {
        assert!(parse(b"\0").unwrap().is_empty());
        assert_eq!(parse(b""), Err(FieldError::MissingTerminator));
    }

    #[test]
    fn rejects_malformed_bodies() {
        assert_eq!(parse(b"A=1\n"), Err(FieldError::MissingTerminator));
        assert_eq!(parse(b"A=1\n\0B=2\n\0"), Err(FieldError::DataAfterTerminator));
        assert_eq!(parse(b"A\n\0"), Err(FieldError::MissingEquals { line: 1 }));
        assert_eq!(parse(b"A=1\n\n\0"), Err(FieldError::MissingEquals { line: 2 }));
        assert_eq!(parse(b"a=1\n\0"), Err(FieldError::BadKey { line: 1 }));
        assert_eq!(parse(b"=1\n\0"), Err(FieldError::BadKey { line: 1 }));
        assert_eq!(parse(b"A=\x01\n\0"), Err(FieldError::BadValue { line: 1 }));
        assert_eq!(parse(b"A=\"x\n\0"), Err(FieldError::BadValue { line: 1 }));
        assert_eq!(parse(b"A=a\"b\"c\n\0"), Err(FieldError::BadValue { line: 1 }));
        assert_eq!(parse(b"A=1\r\n\0"), Err(FieldError::BadValue { line: 1 }));
        assert_eq!(parse(b"A=1\nA=2\n\0"), Err(FieldError::DuplicateKey { line: 2 }));
    }

    #[test]
    fn enforces_limits() {
        let limits = FieldLimits { max_fields: 2, max_key_len: 3, max_value_len: 4 };
        assert!(Fields::parse(b"ABC=1234\nB=\"1234\"\n\0", &limits).is_ok());
        assert_eq!(Fields::parse(b"A=1\nB=2\nC=3\n\0", &limits), Err(FieldError::TooManyFields));
        assert_eq!(Fields::parse(b"ABCD=1\n\0", &limits), Err(FieldError::KeyTooLong { line: 1 }));
        assert_eq!(Fields::parse(b"A=12345\n\0", &limits), Err(FieldError::ValueTooLong { line: 1 }));
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode(b"LD%3d1,7%0a").unwrap(), b"LD=1,7\n");
        assert_eq!(percent_decode(b"plain").unwrap(), b"plain");
        assert_eq!(percent_decode(b"%2"), None);
        assert_eq!(percent_decode(b"%zz"), None);
    }

    #[test]
    fn builder_quotes_values_with_spaces() {
        let fields = Fields::new().with("ADDR", "127.0.0.1").with("NAME", "two words");
        assert_eq!(fields.encode(), b"ADDR=127.0.0.1\nNAME=\"two words\"\n\0");
    }

    #[test]
    #[should_panic(expected = "repeated lobby key")]
    fn builder_refuses_repeated_key() {
        let _ = Fields::new().with("A", "1").with("A", "2");
    }
}
