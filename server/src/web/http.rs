//! HTTP/1.1 for the website: request parsing and response writing.
//!
//! Strict and small on purpose (docs/ONLINE-SECURITY.md, rules 10 and 11).
//! The request line and headers are parsed by `httparse`; this module adds
//! the limits and refusals:
//! - head at most [`MAX_HEAD_LEN`] bytes and [`MAX_HEADERS`] headers;
//! - `GET`, `HEAD` and `POST` only; the target must be an absolute path;
//! - a body only on `POST`, only with one `Content-Length` of at most
//!   [`MAX_BODY_LEN`] bytes; `Transfer-Encoding` (chunked) is refused, so a
//!   request's length is never ambiguous (no request smuggling);
//! - header values must be visible ASCII, which rules out CR/LF games.
//!
//! Responses are built by the site and written here; header values the site
//! passes are checked for CR and LF again before they are written.

use std::fmt;
use std::io::{self, Write};

/// Largest request head (request line and headers).
pub const MAX_HEAD_LEN: usize = 8 * 1024;
/// Most headers in one request.
pub const MAX_HEADERS: usize = 40;
/// Largest request body: the site's forms are a few hundred bytes.
pub const MAX_BODY_LEN: usize = 8 * 1024;
/// Longest request target (path and query).
pub const MAX_TARGET_LEN: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Head,
    Post,
}

/// A complete request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    /// The path, without the query; starts with `/`.
    pub path: String,
    /// The query, without `?`; empty when there is none.
    pub query: String,
    /// Header names in lower case, in order received.
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Whether the client allows another request on this connection.
    pub keep_alive: bool,
}

impl Request {
    /// The first header named `name` (lower case).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// How many headers named `name` (lower case) the request has.
    pub fn header_count(&self, name: &str) -> usize {
        self.headers.iter().filter(|(n, _)| n == name).count()
    }

    /// A query parameter (`?m=sent`); its value only if it is short and
    /// made of letters, digits and `-`. The site uses the query only to pick
    /// one of its own fixed messages, never to show it.
    pub fn query_code(&self, key: &str) -> Option<&str> {
        self.query.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            (k == key && (1..=32).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                .then_some(v)
        })
    }
}

/// Why a request was refused; each maps to a status code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpError {
    BadRequest(&'static str),
    HeadTooLarge,
    BodyTooLarge,
    LengthRequired,
    MethodNotAllowed,
    NotImplemented,
    VersionNotSupported,
}

impl HttpError {
    pub fn status(self) -> u16 {
        match self {
            HttpError::BadRequest(_) => 400,
            HttpError::LengthRequired => 411,
            HttpError::BodyTooLarge => 413,
            HttpError::HeadTooLarge => 431,
            HttpError::MethodNotAllowed => 405,
            HttpError::NotImplemented => 501,
            HttpError::VersionNotSupported => 505,
        }
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::BadRequest(why) => write!(f, "bad request: {why}"),
            HttpError::HeadTooLarge => write!(f, "request head too large"),
            HttpError::BodyTooLarge => write!(f, "request body too large"),
            HttpError::LengthRequired => write!(f, "POST without Content-Length"),
            HttpError::MethodNotAllowed => write!(f, "method not allowed"),
            HttpError::NotImplemented => write!(f, "transfer coding not supported"),
            HttpError::VersionNotSupported => write!(f, "HTTP version not supported"),
        }
    }
}

impl std::error::Error for HttpError {}

/// The result of parsing the bytes received so far.
#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    /// Read more.
    Incomplete,
    /// A request, and how many bytes of the input it took.
    Complete(Request, usize),
}

fn visible_ascii(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == b' ' || b == b'\t' || (0x21..0x7f).contains(&b))
}

/// Parses one request from the start of `received`.
pub fn parse_request(received: &[u8]) -> Result<Parsed, HttpError> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    let head_len = match request.parse(received) {
        Ok(httparse::Status::Complete(len)) => len,
        Ok(httparse::Status::Partial) if received.len() >= MAX_HEAD_LEN => return Err(HttpError::HeadTooLarge),
        Ok(httparse::Status::Partial) => return Ok(Parsed::Incomplete),
        Err(httparse::Error::TooManyHeaders) => return Err(HttpError::HeadTooLarge),
        Err(_) => return Err(HttpError::BadRequest("malformed head")),
    };
    if head_len > MAX_HEAD_LEN {
        return Err(HttpError::HeadTooLarge);
    }
    // httparse also takes bare LF line ends; only CRLF is accepted here, so
    // no other parser on the path could read the head differently.
    let head = &received[..head_len];
    if head.iter().enumerate().any(|(i, &b)| b == b'\n' && (i == 0 || head[i - 1] != b'\r')) {
        return Err(HttpError::BadRequest("bare LF"));
    }
    let version = request.version.ok_or(HttpError::BadRequest("no version"))?;
    if version > 1 {
        return Err(HttpError::VersionNotSupported);
    }
    let method = match request.method.ok_or(HttpError::BadRequest("no method"))? {
        "GET" => Method::Get,
        "HEAD" => Method::Head,
        "POST" => Method::Post,
        _ => return Err(HttpError::MethodNotAllowed),
    };
    let target = request.path.ok_or(HttpError::BadRequest("no target"))?;
    if target.len() > MAX_TARGET_LEN {
        return Err(HttpError::HeadTooLarge);
    }
    if !target.starts_with('/')
        || target.starts_with("//")
        || !visible_ascii(target.as_bytes())
        || target.contains(['#', ' ', '\\'])
    {
        return Err(HttpError::BadRequest("target"));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut parsed_headers = Vec::with_capacity(request.headers.len());
    for header in request.headers.iter() {
        if !visible_ascii(header.value) {
            return Err(HttpError::BadRequest("header value"));
        }
        let value = std::str::from_utf8(header.value).map_err(|_| HttpError::BadRequest("header value"))?;
        parsed_headers.push((header.name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let mut parsed = Request {
        method,
        path: path.to_owned(),
        query: query.to_owned(),
        headers: parsed_headers,
        body: Vec::new(),
        keep_alive: version == 1,
    };
    if version == 1 && parsed.header_count("host") != 1 {
        return Err(HttpError::BadRequest("Host"));
    }
    if parsed.header_count("transfer-encoding") > 0 {
        return Err(HttpError::NotImplemented);
    }
    if let Some(connection) = parsed.header("connection") {
        let tokens = || connection.split(',').map(|t| t.trim().to_ascii_lowercase());
        if tokens().any(|t| t == "close") {
            parsed.keep_alive = false;
        } else if version == 0 && tokens().any(|t| t == "keep-alive") {
            parsed.keep_alive = true;
        }
    }
    let body_len = match (parsed.header_count("content-length"), parsed.header("content-length")) {
        (0, _) => None,
        (1, Some(value)) => {
            if value.is_empty() || value.len() > 10 || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(HttpError::BadRequest("Content-Length"));
            }
            Some(value.parse::<usize>().map_err(|_| HttpError::BadRequest("Content-Length"))?)
        }
        _ => return Err(HttpError::BadRequest("Content-Length")),
    };
    let body_len = match (method, body_len) {
        (Method::Post, None) => return Err(HttpError::LengthRequired),
        (Method::Post, Some(len)) if len > MAX_BODY_LEN => return Err(HttpError::BodyTooLarge),
        (Method::Post, Some(len)) => len,
        (_, None | Some(0)) => 0,
        (_, Some(_)) => return Err(HttpError::BadRequest("body on GET or HEAD")),
    };
    let total = head_len + body_len;
    if received.len() < total {
        return Ok(Parsed::Incomplete);
    }
    parsed.body = received[head_len..total].to_vec();
    Ok(Parsed::Complete(parsed, total))
}

/// A response the site built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        301 => "Moved Permanently",
        303 => "See Other",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        421 => "Misdirected Request",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        _ => "Status",
    }
}

impl Response {
    pub fn new(status: u16) -> Self {
        Self { status, headers: Vec::new(), body: Vec::new() }
    }

    /// An HTML page.
    pub fn html(status: u16, html: String) -> Self {
        Self::new(status).with_header("content-type", "text/html; charset=utf-8").with_body(html.into_bytes())
    }

    /// A plain-text answer.
    pub fn text(status: u16, text: &str) -> Self {
        Self::new(status).with_header("content-type", "text/plain; charset=utf-8").with_body(text.as_bytes().to_vec())
    }

    /// `303 See Other` to a path of this site (POST, then redirect, then GET).
    pub fn see_other(path: &str) -> Self {
        Self::new(303).with_header("location", path)
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub fn with_header(mut self, name: &'static str, value: &str) -> Self {
        self.set_header(name, value);
        self
    }

    /// Adds a header; `set-cookie` may appear more than once, any other
    /// header replaces an earlier one of the same name.
    pub fn set_header(&mut self, name: &'static str, value: &str) {
        if name != "set-cookie" {
            self.headers.retain(|(n, _)| *n != name);
        }
        self.headers.push((name, value.to_owned()));
    }

    pub fn has_header(&self, name: &str) -> bool {
        self.headers.iter().any(|(n, _)| *n == name)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
    }

    pub fn with_body(mut self, body: Vec<u8>) -> Self {
        self.body = body;
        self
    }

    /// Writes the response; without the body for `HEAD`.
    pub fn write_to(&self, out: &mut dyn Write, head_only: bool, keep_alive: bool) -> io::Result<()> {
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status, reason(self.status));
        for (name, value) in &self.headers {
            // Never split a response: a value with CR or LF is dropped.
            if value.contains(['\r', '\n']) {
                continue;
            }
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str(&format!("content-length: {}\r\n", self.body.len()));
        head.push_str(if keep_alive { "connection: keep-alive\r\n\r\n" } else { "connection: close\r\n\r\n" });
        let mut bytes = head.into_bytes();
        if !head_only {
            bytes.extend_from_slice(&self.body);
        }
        out.write_all(&bytes)?;
        out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete(bytes: &[u8]) -> Request {
        match parse_request(bytes) {
            Ok(Parsed::Complete(request, used)) => {
                assert_eq!(used, bytes.len());
                request
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn get_and_post() {
        let get = complete(b"GET /friends?m=sent HTTP/1.1\r\nHost: burnout.example.com\r\nCookie: a=b\r\n\r\n");
        assert_eq!((get.method, get.path.as_str(), get.query.as_str()), (Method::Get, "/friends", "m=sent"));
        assert_eq!(get.header("cookie"), Some("a=b"));
        assert_eq!(get.query_code("m"), Some("sent"));
        assert!(get.keep_alive);
        let post =
            complete(b"POST /login HTTP/1.1\r\nHost: h\r\nContent-Length: 7\r\nConnection: close\r\n\r\nname=ab");
        assert_eq!(post.body, b"name=ab");
        assert!(!post.keep_alive);
        assert!(!complete(b"GET / HTTP/1.0\r\n\r\n").keep_alive);
    }

    #[test]
    fn partial_input_asks_for_more() {
        assert_eq!(parse_request(b"GET / HTTP/1.1\r\nHost: h\r\n"), Ok(Parsed::Incomplete));
        assert_eq!(parse_request(b"POST / HTTP/1.1\r\nHost: h\r\nContent-Length: 5\r\n\r\nab"), Ok(Parsed::Incomplete));
        let two = b"GET /a HTTP/1.1\r\nHost: h\r\n\r\nGET /b HTTP/1.1\r\n";
        match parse_request(two) {
            Ok(Parsed::Complete(request, used)) => {
                assert_eq!((request.path.as_str(), used), ("/a", 28))
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn refusals() {
        let cases: &[(&[u8], HttpError)] = &[
            (b"PUT / HTTP/1.1\r\nHost: h\r\n\r\n", HttpError::MethodNotAllowed),
            (b"GET / HTTP/1.1\r\n\r\n", HttpError::BadRequest("Host")),
            (b"GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n", HttpError::BadRequest("Host")),
            (b"GET http://evil/ HTTP/1.1\r\nHost: h\r\n\r\n", HttpError::BadRequest("target")),
            (b"GET //evil/ HTTP/1.1\r\nHost: h\r\n\r\n", HttpError::BadRequest("target")),
            (b"POST / HTTP/1.1\r\nHost: h\r\n\r\n", HttpError::LengthRequired),
            (b"POST / HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n", HttpError::NotImplemented),
            (
                b"POST / HTTP/1.1\r\nHost: h\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx",
                HttpError::BadRequest("Content-Length"),
            ),
            (b"POST / HTTP/1.1\r\nHost: h\r\nContent-Length: +1\r\n\r\nx", HttpError::BadRequest("Content-Length")),
            (b"POST / HTTP/1.1\r\nHost: h\r\nContent-Length: 99999\r\n\r\n", HttpError::BodyTooLarge),
            (b"GET / HTTP/1.1\r\nHost: h\r\nContent-Length: 1\r\n\r\nx", HttpError::BadRequest("body on GET or HEAD")),
            (b"GET / HTTP/1.1\r\nHost: h\r\nX: \xff\r\n\r\n", HttpError::BadRequest("header value")),
            (b"GET / HTTP/1.1\nHost: h\r\n\r\n\0", HttpError::BadRequest("bare LF")),
        ];
        for (bytes, error) in cases {
            assert_eq!(parse_request(bytes), Err(*error), "{}", String::from_utf8_lossy(bytes));
        }
        let many: String = (0..MAX_HEADERS + 1).map(|i| format!("X-{i}: y\r\n")).collect();
        assert_eq!(
            parse_request(format!("GET / HTTP/1.1\r\nHost: h\r\n{many}\r\n").as_bytes()),
            Err(HttpError::HeadTooLarge)
        );
        let long = vec![b'a'; MAX_HEAD_LEN];
        assert_eq!(parse_request(&[b"GET /".as_slice(), &long].concat()), Err(HttpError::HeadTooLarge));
    }

    #[test]
    fn query_codes_are_plain() {
        let request = complete(b"GET /?m=%3Cscript%3E&n=ok-1 HTTP/1.1\r\nHost: h\r\n\r\n");
        assert_eq!(request.query_code("m"), None);
        assert_eq!(request.query_code("n"), Some("ok-1"));
    }

    #[test]
    fn responses_never_split() {
        let mut out = Vec::new();
        Response::text(200, "hi")
            .with_header("location", "/a\r\nSet-Cookie: x=y")
            .write_to(&mut out, false, true)
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("x=y"), "{text}");
        assert!(text.ends_with("content-length: 2\r\nconnection: keep-alive\r\n\r\nhi"));
        let mut head = Vec::new();
        Response::text(200, "hi").write_to(&mut head, true, false).unwrap();
        assert!(String::from_utf8(head).unwrap().ends_with("connection: close\r\n\r\n"));
    }
}
