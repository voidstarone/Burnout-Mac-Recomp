//! Sockets for the QoS service: the HTTP listener and the UDP ports.

use super::http::{self, HttpError, QosHttpRequest, QosPath};
use super::service::{self, QosService, Ticket, MAX_PROBE_LEN};
use crate::limits::ConnectionLimiter;
use crate::random::Entropy;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// Time a client gets to send its request head.
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HTTP_CONNECTIONS: usize = 16;

/// The answer to one parsed request.
fn answer<E: Entropy + Send>(service: &QosService<E>, peer: IpAddr, request: &QosHttpRequest) -> Vec<u8> {
    let ports = service.ports();
    let body = match request.path {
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
fn serve_http<E: Entropy + Send>(stream: &mut TcpStream, service: &QosService<E>, log: &dyn Fn(&str)) -> io::Result<()> {
    stream.set_read_timeout(Some(HTTP_TIMEOUT))?;
    stream.set_write_timeout(Some(HTTP_TIMEOUT))?;
    let peer = stream.peer_addr()?.ip();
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
            let response = answer(service, peer, request);
            // Development log: the ticket in the reply, to match against probes.
            let text = String::from_utf8_lossy(&response);
            let body = text.split_once("\r\n\r\n").map_or("", |(_, body)| body);
            log(&format!("  -> {}", body.split_whitespace().collect::<String>()));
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

pub fn spawn_http<E: Entropy + Send + 'static>(
    listener: TcpListener,
    service: Arc<QosService<E>>,
    log: Arc<dyn Fn(&str) + Send + Sync>,
) -> thread::JoinHandle<()> {
    let limiter = ConnectionLimiter::new(MAX_HTTP_CONNECTIONS);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let Some(slot) = limiter.claim() else { continue };
            let service = Arc::clone(&service);
            let log = Arc::clone(&log);
            thread::spawn(move || {
                if let Err(e) = serve_http(&mut stream, &service, &*log) {
                    log(&format!("connection error: {e}"));
                }
                drop(slot);
            });
        }
    })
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
