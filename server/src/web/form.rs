//! Form bodies (`application/x-www-form-urlencoded`) and cookies, with
//! limits: few fields, short names and values, each name once.

use std::fmt;

/// Most fields in one form; the largest of the site's has 5.
pub const MAX_FIELDS: usize = 12;
/// Longest field name.
pub const MAX_NAME_LEN: usize = 32;
/// Longest field value (a push endpoint URL is the longest the site takes).
pub const MAX_VALUE_LEN: usize = 2048;
/// Longest cookie header looked at.
pub const MAX_COOKIE_HEADER_LEN: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormError {
    TooManyFields,
    TooLong,
    Duplicate,
    NotText,
}

impl fmt::Display for FormError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormError::TooManyFields => write!(f, "too many form fields"),
            FormError::TooLong => write!(f, "form field too long"),
            FormError::Duplicate => write!(f, "form field given twice"),
            FormError::NotText => write!(f, "form field is not UTF-8 text"),
        }
    }
}

impl std::error::Error for FormError {}

/// A parsed form. Values keep any characters; each page checks the fields
/// it reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Form {
    fields: Vec<(String, String)>,
}

impl Form {
    pub fn parse(body: &[u8]) -> Result<Self, FormError> {
        let mut fields: Vec<(String, String)> = Vec::new();
        for pair in body.split(|&b| b == b'&').filter(|pair| !pair.is_empty()) {
            if fields.len() >= MAX_FIELDS {
                return Err(FormError::TooManyFields);
            }
            // Percent-encoding at most triples a field; refuse before decoding.
            if pair.len() > 3 * (MAX_NAME_LEN + MAX_VALUE_LEN) + 1 {
                return Err(FormError::TooLong);
            }
            let (name, value) = form_urlencoded::parse(pair).next().ok_or(FormError::NotText)?;
            if name.len() > MAX_NAME_LEN || value.len() > MAX_VALUE_LEN {
                return Err(FormError::TooLong);
            }
            if name.contains('\u{fffd}') || value.contains('\u{fffd}') {
                return Err(FormError::NotText);
            }
            if fields.iter().any(|(n, _)| *n == name) {
                return Err(FormError::Duplicate);
            }
            fields.push((name.into_owned(), value.into_owned()));
        }
        Ok(Self { fields })
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

/// The value of the cookie `name` in a `Cookie` header, the first if
/// there are several.
pub fn cookie<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    if header.len() > MAX_COOKIE_HEADER_LEN {
        return None;
    }
    header.split(';').find_map(|pair| {
        let (n, v) = pair.trim().split_once('=')?;
        (n == name).then_some(v.trim_matches('"'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_decoded_once_each() {
        let form = Form::parse(b"name=Rat&password=a%26b+c&csrf=x").unwrap();
        assert_eq!(form.get("name"), Some("Rat"));
        assert_eq!(form.get("password"), Some("a&b c"));
        assert_eq!(form.get("missing"), None);
        assert_eq!(Form::parse(b"a=1&a=2"), Err(FormError::Duplicate));
        assert_eq!(Form::parse(b"a=%FF"), Err(FormError::NotText));
        assert_eq!(Form::parse(&[b"a=".as_slice(), &vec![b'x'; MAX_VALUE_LEN + 1]].concat()), Err(FormError::TooLong));
        let many: Vec<u8> = (0..=MAX_FIELDS).map(|i| format!("f{i}=1&")).collect::<String>().into_bytes();
        assert_eq!(Form::parse(&many), Err(FormError::TooManyFields));
        assert_eq!(Form::parse(b""), Ok(Form::default()));
    }

    #[test]
    fn cookies() {
        let header = "theme=dark; __Host-session=abc; __Host-session=evil";
        assert_eq!(cookie(header, "__Host-session"), Some("abc"));
        assert_eq!(cookie(header, "session"), None);
        assert_eq!(cookie(&"a".repeat(MAX_COOKIE_HEADER_LEN + 1), "a"), None);
    }
}
