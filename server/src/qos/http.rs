//! The little HTTP the game's QoS client speaks: one `GET` per connection,
//! answered with a small XML document, then the connection is closed.
//!
//! The same service serves the news page (crate::news), fetched by the
//! game's ProtoHttp client.
//!
//! Strict on purpose (docs/ONLINE-SECURITY.md, rules 2 and 3): the request
//! head has a size limit, only `GET` of the three QoS paths and the news page
//! is accepted, and the query may hold only known keys, each once, with a
//! short value.

use std::fmt;

/// Largest request head (request line and headers) read from a client.
pub const MAX_HEAD_LEN: usize = 2048;
const MAX_HEADERS: usize = 16;
const MAX_QUERY_PAIRS: usize = 12;
const MAX_VALUE_LEN: usize = 32;
/// Query keys the game's QoS client sends (0x00874220).
const QUERY_KEYS: &[&str] = &["vers", "qtyp", "frid", "fsec", "fiip", "fipt", "prpt", "nint"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QosPath {
    /// `/qos/qos`: latency and bandwidth probes.
    Qos,
    /// `/qos/firewall`: start the firewall (NAT) test.
    Firewall,
    /// `/qos/firetype`: the firewall test's result.
    Firetype,
    /// [`crate::news::NEWS_PATH`]: the news text, wrapped for the game.
    News,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QosHttpRequest {
    pub path: QosPath,
    query: Vec<(&'static str, String)>,
}

impl QosHttpRequest {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str())
    }

    /// A query value as a number, if present and decimal.
    pub fn number(&self, key: &str) -> Option<u32> {
        self.get(key).and_then(|v| v.parse().ok())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    /// The head is not complete yet: read more.
    Incomplete,
    TooLong,
    Malformed(&'static str),
    NotFound,
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::Incomplete => write!(f, "request head incomplete"),
            HttpError::TooLong => write!(f, "request head longer than {MAX_HEAD_LEN} bytes"),
            HttpError::Malformed(what) => write!(f, "malformed request: {what}"),
            HttpError::NotFound => write!(f, "unknown path"),
        }
    }
}

impl std::error::Error for HttpError {}

/// Parses a request head from the bytes received so far.
pub fn parse_request(received: &[u8]) -> Result<QosHttpRequest, HttpError> {
    let end = match received.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(end) => end,
        None if received.len() >= MAX_HEAD_LEN => return Err(HttpError::TooLong),
        None => return Err(HttpError::Incomplete),
    };
    if end + 4 > MAX_HEAD_LEN {
        return Err(HttpError::TooLong);
    }
    let head = std::str::from_utf8(&received[..end]).map_err(|_| HttpError::Malformed("not text"))?;
    if !head.bytes().all(|b| b == b'\r' || b == b'\n' || (0x20..0x7f).contains(&b)) {
        return Err(HttpError::Malformed("control or non-ASCII characters"));
    }
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or(HttpError::Malformed("no request line"))?;
    let headers = lines.count();
    if headers > MAX_HEADERS {
        return Err(HttpError::Malformed("too many headers"));
    }
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(HttpError::Malformed("request line"));
    };
    if method != "GET" {
        return Err(HttpError::Malformed("method is not GET"));
    }
    if version != "HTTP/1.0" && version != "HTTP/1.1" {
        return Err(HttpError::Malformed("HTTP version"));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = match path {
        "/qos/qos" => QosPath::Qos,
        "/qos/firewall" => QosPath::Firewall,
        "/qos/firetype" => QosPath::Firetype,
        crate::news::NEWS_PATH => QosPath::News,
        _ => return Err(HttpError::NotFound),
    };
    Ok(QosHttpRequest { path, query: parse_query(query)? })
}

fn parse_query(query: &str) -> Result<Vec<(&'static str, String)>, HttpError> {
    let mut pairs: Vec<(&'static str, String)> = Vec::new();
    if query.is_empty() {
        return Ok(pairs);
    }
    for pair in query.split('&') {
        if pairs.len() == MAX_QUERY_PAIRS {
            return Err(HttpError::Malformed("too many query parameters"));
        }
        let (key, value) = pair.split_once('=').ok_or(HttpError::Malformed("query pair without '='"))?;
        let key = QUERY_KEYS.iter().find(|k| **k == key).ok_or(HttpError::Malformed("unknown query key"))?;
        if pairs.iter().any(|(k, _)| k == key) {
            return Err(HttpError::Malformed("repeated query key"));
        }
        if value.len() > MAX_VALUE_LEN || !value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
            return Err(HttpError::Malformed("query value"));
        }
        pairs.push((key, value.to_owned()));
    }
    Ok(pairs)
}

/// A complete response: status 200, XML body, connection closed after it.
pub fn xml_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// A complete response: status 200, a UTF-8 text body, connection closed after it.
pub fn text_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// A complete error response with an empty body.
pub fn error_response(error: &HttpError) -> Vec<u8> {
    let status = match error {
        HttpError::NotFound => "404 Not Found",
        HttpError::TooLong => "431 Request Header Fields Too Large",
        _ => "400 Bad Request",
    };
    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_game_requests() {
        let request = parse_request(b"GET /qos/firetype?vers=1&frid=7&fsec=9&fiip=192.168.1.2&fipt=3659 HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        assert_eq!(request.path, QosPath::Firetype);
        assert_eq!((request.number("frid"), request.get("fiip")), (Some(7), Some("192.168.1.2")));
        assert_eq!(parse_request(b"GET /qos/qos?vers=1&qtyp=2 HTTP/1.0\r\n\r\n").unwrap().path, QosPath::Qos);
        let news = b"GET /news HTTP/1.1\r\nHost: 10.0.0.2:17552\r\nAccept: */*\r\nUser-Agent: ProtoHttp 1.0/DS 6.4.0.0 (PC)\r\n\r\n";
        assert_eq!(parse_request(news).unwrap().path, QosPath::News);
        assert!(matches!(parse_request(b"GET /news?x=1 HTTP/1.1\r\n\r\n"), Err(HttpError::Malformed(_))));
    }

    #[test]
    fn rejects_everything_else() {
        assert_eq!(parse_request(b"GET /qos/qos HTTP/1.1\r\n"), Err(HttpError::Incomplete));
        assert_eq!(parse_request(b"GET /etc/passwd HTTP/1.1\r\n\r\n"), Err(HttpError::NotFound));
        for bad in [
            &b"POST /qos/qos HTTP/1.1\r\n\r\n"[..],
            b"GET /qos/qos?evil=1 HTTP/1.1\r\n\r\n",
            b"GET /qos/qos?vers=1&vers=2 HTTP/1.1\r\n\r\n",
            b"GET /qos/qos?vers=%00 HTTP/1.1\r\n\r\n",
            b"GET /qos/qos HTTP/2\r\n\r\n",
            b"GET /qos/qos HTTP/1.1\r\nX: \x01\r\n\r\n",
        ] {
            assert!(matches!(parse_request(bad), Err(HttpError::Malformed(_))), "{}", String::from_utf8_lossy(bad));
        }
        assert_eq!(parse_request(&vec![b'a'; MAX_HEAD_LEN]), Err(HttpError::TooLong));
    }

    #[test]
    fn responses_carry_the_length() {
        let response = String::from_utf8(xml_response("<qos></qos>")).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n") && response.contains("Content-Length: 11\r\n"));
        assert!(response.ends_with("\r\n\r\n<qos></qos>"));
        let page = String::from_utf8(text_response("%}é%{")).unwrap();
        assert!(page.contains("Content-Length: 6\r\n") && page.ends_with("\r\n\r\n%}é%{"), "length in bytes");
    }
}
