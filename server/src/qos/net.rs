//! Sockets for the QoS service: the HTTP listener and the UDP ports.

use super::http::{self, HttpError, QosHttpRequest, QosPath};
use super::service::{self, QosService, Ticket, MAX_PROBE_LEN};
use crate::news::News;
use crate::random::Entropy;
use crate::serving::{StreamService, TimedStream};
use std::io;
use std::net::{IpAddr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// Time a client gets to send its request head.
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);

/// The answer to one parsed request.
fn answer<E: Entropy + Send>(
    service: &QosService<E>,
    news: Option<&News>,
    peer: IpAddr,
    request: &QosHttpRequest,
) -> Vec<u8> {
    let ports = service.ports();
    let body = match request.path {
        QosPath::News => {
            return match news {
                Some(news) => http::text_response(&news.page()),
                None => http::error_response(&HttpError::NotFound),
            }
        }
        QosPath::Qos => service.start_probes(peer).map(|t| service::qos_xml(t, ports)),
        QosPath::Firewall => service.start_firewall(peer).map(|t| service::firewall_xml(t, ports)),
        QosPath::Firetype => {
            let (Some(request_id), Some(secret)) = (request.number("frid"), request.number("fsec")) else {
                return http::error_response(&HttpError::Malformed("frid and fsec are required"));
            };
            let reported = match (request.get("fiip").and_then(|ip| ip.parse().ok()), request.number("fipt")) {
                (Some(ip), Some(port)) => u16::try_from(port).ok().map(|port| SocketAddr::V4(SocketAddrV4::new(ip, port))),
                _ => None,
            };
            match service.firetype(peer, Ticket { request_id, secret }, reported) {
                Some(firetype) => Ok(service::firetype_xml(firetype)),
                None => return http::error_response(&HttpError::NotFound),
            }
        }
    };
    match body {
        Ok(body) => http::xml_response(&body),
        Err(e) => {
            eprintln!("[qos] {e}");
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
        }
    }
}

/// Reads one request head, answers it and closes the connection.
fn serve_http<E: Entropy + Send>(
    stream: &mut dyn TimedStream,
    peer: IpAddr,
    service: &QosService<E>,
    news: Option<&News>,
    log: &dyn Fn(&str),
    log_replies: bool,
) -> io::Result<()> {
    stream.set_timeouts(Some(HTTP_TIMEOUT), Some(HTTP_TIMEOUT))?;
    let mut received = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    let parsed = loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        // Never keep more than the limit: the parser reports TooLong at it.
        let room = http::MAX_HEAD_LEN.saturating_sub(received.len());
        received.extend_from_slice(&chunk[..n.min(room)]);
        match http::parse_request(&received) {
            Err(HttpError::Incomplete) => continue,
            other => break other,
        }
    };
    let response = match &parsed {
        Ok(request) => {
            log(&format!("{:?} {}", request.path, request_line(&received)));
            let response = answer(service, news, peer, request);
            if log_replies {
                // Development log: the ticket in the reply, to match against probes.
                let text = String::from_utf8_lossy(&response);
                let body = text.split_once("\r\n\r\n").map_or("", |(_, body)| body);
                log(&format!("  -> {}", body.split_whitespace().collect::<String>()));
            }
            response
        }
        Err(e) => {
            log(&format!("rejected: {e}"));
            http::error_response(e)
        }
    };
    stream.write_all(&response)?;
    stream.flush()
}

/// The request line, for the development log.
fn request_line(received: &[u8]) -> String {
    let line = received.split(|&b| b == b'\r').next().unwrap_or_default();
    String::from_utf8_lossy(line).into_owned()
}

/// The QoS HTTP service (`/qos/qos`, `/qos/firewall`, `/qos/firetype`) and
/// the news page: one request per connection.
pub struct QosHttpService<E: Entropy + Send> {
    service: Arc<QosService<E>>,
    news: Option<News>,
    log: Arc<dyn Fn(&str) + Send + Sync>,
    /// Log each reply body (with its ticket): local development only.
    log_replies: bool,
}

impl<E: Entropy + Send> QosHttpService<E> {
    pub fn new(service: Arc<QosService<E>>, log: Arc<dyn Fn(&str) + Send + Sync>, log_replies: bool) -> Self {
        Self { service, news: None, log, log_replies }
    }

    /// Serves `news` at [`crate::news::NEWS_PATH`] too.
    pub fn with_news(mut self, news: News) -> Self {
        self.news = Some(news);
        self
    }
}

impl<E: Entropy + Send + Sync> StreamService for QosHttpService<E> {
    fn serve(&self, stream: &mut dyn TimedStream, peer: SocketAddr, _id: u64) {
        if let Err(e) = serve_http(stream, peer.ip(), &self.service, self.news.as_ref(), &*self.log, self.log_replies) {
            (self.log)(&format!("connection error: {e}"));
        }
    }
}

/// The latency-probe port: answers the probes the service accepts.
/// Unanswered probes are logged (bytes in hex, development only), at most
/// [`MAX_LOGGED_PROBES`] of them.
pub fn spawn_probe_responder<E: Entropy + Send + 'static>(
    socket: UdpSocket,
    service: Arc<QosService<E>>,
    log: Arc<dyn Fn(&str) + Send + Sync>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut buffer = [0u8; MAX_PROBE_LEN];
        let mut logged = 0;
        let mut answered = 0;
        loop {
            let Ok((length, from)) = socket.recv_from(&mut buffer) else { continue };
            match service.answer_probe(from, &buffer[..length]) {
                Some(reply) => {
                    let sent = socket.send_to(&reply, from);
                    if answered < MAX_LOGGED_PROBES {
                        answered += 1;
                        log(&format!("probe from {from} answered: {sent:?}"));
                    }
                }
                None if logged < MAX_LOGGED_PROBES => {
                    logged += 1;
                    let hex: String = buffer[..length.min(64)].iter().map(|b| format!("{b:02x}")).collect();
                    log(&format!("probe not answered from {from}: {length} bytes {hex}"));
                }
                None => {}
            }
        }
    })
}

const MAX_LOGGED_PROBES: u32 = 8;

/// A firewall-test port: records probes, answers nothing.
pub fn spawn_firewall_listener<E: Entropy + Send + 'static>(
    socket: UdpSocket,
    service: Arc<QosService<E>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut buffer = [0u8; 64];
        loop {
            let Ok((length, from)) = socket.recv_from(&mut buffer) else { continue };
            service.record_firewall_probe(from, &buffer[..length]);
        }
    })
}
