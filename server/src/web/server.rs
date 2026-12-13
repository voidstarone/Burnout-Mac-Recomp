//! The website's connections: HTTPS on 443 ([`WebService`]) and the plain
//! HTTP port 80 ([`RedirectService`]), which only redirects to HTTPS and
//! answers Let's Encrypt's HTTP-01 challenges for certbot's webroot mode.
//!
//! Limits (docs/ONLINE-SECURITY.md, rule 11): each request must arrive
//! within [`REQUEST_DEADLINE`] (no slow-loris), a connection serves at most
//! [`MAX_REQUESTS_PER_CONNECTION`], and the listener caps connections in all
//! and per address. Every response gets the security headers.

use super::http::{parse_request, HttpError, Method, Parsed, Request, Response};
use super::site::Site;
use crate::serving::{StreamService, TimedStream};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Time allowed between two reads.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Time allowed for one whole request, from the first wait for it.
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(20);
pub const MAX_REQUESTS_PER_CONNECTION: usize = 100;

/// Content Security Policy: this site's own script and style only, no
/// inline code, no framing, forms post only here.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; \
manifest-src 'self'; worker-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";

/// Adds the headers every HTTPS response carries.
pub fn secure(mut response: Response) -> Response {
    response.set_header("content-security-policy", CSP);
    response.set_header("strict-transport-security", "max-age=63072000; includeSubDomains");
    response.set_header("x-content-type-options", "nosniff");
    response.set_header("x-frame-options", "DENY");
    // Not no-referrer: Firefox then sends `Origin: null` on form posts, and
    // the CSRF origin check refuses them. same-origin still sends nothing to
    // other sites.
    response.set_header("referrer-policy", "same-origin");
    response.set_header("cross-origin-opener-policy", "same-origin");
    response.set_header("cross-origin-resource-policy", "same-origin");
    response.set_header("permissions-policy", "camera=(), microphone=(), geolocation=(), payment=(), usb=()");
    if !response.has_header("cache-control") {
        // Pages show account data: never stored by the browser or a proxy.
        response.set_header("cache-control", "no-store");
    }
    response
}

/// Reads the next request; `Ok(None)` when the client closed or went quiet.
fn read_request(stream: &mut dyn TimedStream, buffer: &mut Vec<u8>) -> Result<Option<Request>, HttpError> {
    let started = Instant::now();
    // Every socket read below fails once the deadline passes, even inside a
    // TLS record the client is trickling in.
    stream.set_deadline(Some(started + REQUEST_DEADLINE));
    loop {
        match parse_request(buffer)? {
            Parsed::Complete(request, used) => {
                buffer.drain(..used);
                return Ok(Some(request));
            }
            Parsed::Incomplete => {}
        }
        if started.elapsed() > REQUEST_DEADLINE {
            return Ok(None);
        }
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return Ok(None),
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    }
}

/// Logs one request: method, path (never the query or any header) and status.
fn log(name: &str, id: u64, peer: IpAddr, request: &Request, status: u16) {
    let method = match request.method {
        Method::Get => "GET",
        Method::Head => "HEAD",
        Method::Post => "POST",
    };
    let path: String = request.path.chars().take(80).collect();
    println!("[{name} {id}] {peer} {method} {path} {status}");
}

/// Serves requests on one connection with `answer` until it ends.
fn serve_requests(
    name: &str,
    stream: &mut dyn TimedStream,
    peer: SocketAddr,
    id: u64,
    keep_alive_allowed: bool,
    answer: &dyn Fn(&Request) -> Response,
) {
    if stream.set_timeouts(Some(READ_TIMEOUT), Some(READ_TIMEOUT)).is_err() {
        return;
    }
    let mut buffer = Vec::new();
    for served in 1..=MAX_REQUESTS_PER_CONNECTION {
        let request = match read_request(stream, &mut buffer) {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(error) => {
                println!("[{name} {id}] {}: {error}", peer.ip());
                let response = secure(Response::text(error.status(), "Bad request.\n"));
                let _ = response.write_to(stream, false, false);
                return;
            }
        };
        // Writing the response gets its own time.
        stream.set_deadline(Some(Instant::now() + REQUEST_DEADLINE));
        let response = answer(&request);
        log(name, id, peer.ip(), &request, response.status);
        let keep_alive = keep_alive_allowed && request.keep_alive && served < MAX_REQUESTS_PER_CONNECTION;
        if response.write_to(stream, request.method == Method::Head, keep_alive).is_err() || !keep_alive {
            return;
        }
    }
}

/// The website over HTTPS (the TLS listener hands it the decrypted stream).
pub struct WebService {
    site: Arc<Site>,
}

impl WebService {
    pub fn new(site: Arc<Site>) -> Self {
        Self { site }
    }
}

impl StreamService for WebService {
    fn serve(&self, stream: &mut dyn TimedStream, peer: SocketAddr, id: u64) {
        serve_requests("web", stream, peer, id, true, &|request| secure(self.site.handle(request, peer.ip())));
    }
}

/// Plain HTTP: ACME challenges from `webroot`, everything else redirected
/// to the same path on the HTTPS origin (never to the `Host` the client
/// sent: no open redirect).
pub struct RedirectService {
    origin: String,
    webroot: Option<PathBuf>,
}

const ACME_PREFIX: &str = "/.well-known/acme-challenge/";

impl RedirectService {
    pub fn new(origin: &str, webroot: Option<PathBuf>) -> Self {
        Self { origin: origin.to_owned(), webroot }
    }

    fn challenge(&self, token: &str) -> Response {
        let valid = (1..=128).contains(&token.len())
            && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let file =
            self.webroot.as_ref().filter(|_| valid).map(|root| root.join(".well-known/acme-challenge").join(token));
        match file.and_then(|path| crate::private_file::read_limited(&path, 1024).ok().flatten()) {
            Some(text) => Response::text(200, &text).with_header("cache-control", "no-store"),
            None => Response::text(404, "Not found.\n"),
        }
    }

    pub fn answer(&self, request: &Request) -> Response {
        if let Some(token) = request.path.strip_prefix(ACME_PREFIX) {
            return self.challenge(token);
        }
        let mut location = format!("{}{}", self.origin, request.path);
        if !request.query.is_empty() {
            location.push('?');
            location.push_str(&request.query);
        }
        Response::new(301).with_header("location", &location).with_header("cache-control", "no-store")
    }
}

impl StreamService for RedirectService {
    fn serve(&self, stream: &mut dyn TimedStream, peer: SocketAddr, id: u64) {
        serve_requests("http", stream, peer, id, false, &|request| {
            let mut response = self.answer(request);
            response.set_header("x-content-type-options", "nosniff");
            response
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(path: &str) -> Request {
        match parse_request(format!("GET {path} HTTP/1.1\r\nHost: evil.example\r\n\r\n").as_bytes()) {
            Ok(Parsed::Complete(request, _)) => request,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn redirects_to_the_configured_origin_only() {
        let service = RedirectService::new("https://burnout.example.com", None);
        let response = service.answer(&get("/friends?m=x"));
        assert_eq!(response.status, 301);
        assert_eq!(response.header("location"), Some("https://burnout.example.com/friends?m=x"));
    }

    #[test]
    fn acme_challenges_come_from_the_webroot_only() {
        let root = std::env::temp_dir().join(format!("paradise-acme-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".well-known/acme-challenge")).unwrap();
        std::fs::write(root.join(".well-known/acme-challenge/tok-EN_1"), "tok-EN_1.thumb").unwrap();
        std::fs::write(root.join("secret"), "no").unwrap();
        let service = RedirectService::new("https://h", Some(root.clone()));
        let found = service.answer(&get("/.well-known/acme-challenge/tok-EN_1"));
        assert_eq!((found.status, found.body.as_slice()), (200, b"tok-EN_1.thumb".as_slice()));
        assert_eq!(service.answer(&get("/.well-known/acme-challenge/..%2F..%2Fsecret")).status, 404);
        assert_eq!(service.answer(&get("/.well-known/acme-challenge/../../secret")).status, 404);
        assert_eq!(service.answer(&get("/.well-known/acme-challenge/")).status, 404);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn security_headers() {
        let response = secure(Response::text(200, "x"));
        for header in
            ["content-security-policy", "strict-transport-security", "x-frame-options", "x-content-type-options"]
        {
            assert!(response.has_header(header), "{header}");
        }
        assert_eq!(response.header("cache-control"), Some("no-store"));
        assert_eq!(response.header("referrer-policy"), Some("same-origin"));
        assert!(!CSP.contains("unsafe"));
    }
}
