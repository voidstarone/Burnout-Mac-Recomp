//! The QoS service: what the game's QoS client (0x00874220 onwards) asks
//! over HTTP, and the UDP probes that go with it.
//!
//! - `/qos/qos` hands out a request id and secret and the UDP port to probe.
//!   The client sends 20-byte probes carrying both and times the replies; see
//!   [`QosService::answer_probe`] for the reply.
//! - `/qos/firewall` hands out a request id and secret and two UDP addresses.
//!   The client sends each an 8-byte probe (id and secret, big-endian), then
//!   asks `/qos/firetype` with its own idea of its address (`fiip`, `fipt`).
//!   Comparing that with where the probes came from tells whether a NAT is in
//!   the way. With one server address both probes go to the same host, so a
//!   NAT that maps per destination cannot be told apart.
//!
//! UDP is only ever answered for an address that asked over HTTP moments
//! before, a bounded number of times: the server must not become a reflector
//! that anyone can point at a third party (rule 11).

use crate::clock::Clock;
use crate::random::Entropy;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a handed-out request id stays usable.
pub const REQUEST_LIFETIME: Duration = Duration::from_secs(60);
/// Most live request ids; beyond it the oldest is dropped.
const MAX_REQUESTS: usize = 4096;
/// Probes the latency test asks for.
pub const NUM_PROBES: u32 = 4;
/// Most probe replies per ticket: about ten pings, then the bandwidth
/// probes, with room for resends.
const MAX_PROBE_REPLIES: u32 = 64;
/// Length of a latency ping from the game (0x008745D0): five big-endian
/// words, probe id, request id, secret, a flags word, and the send time.
pub const PING_LEN: usize = 20;
/// Length of a ping reply (read at 0x00874CA7): probe id, 0 (the reply kind:
/// below 2 means "ping"), two unused words, the ping's send time, the client's
/// address and port as the server sees them, and the length of an optional
/// text (none). Must not be [`PING_LEN`]: the client takes a 20-byte
/// datagram for a ping from another player (0x00874AD5).
pub const PING_REPLY_LEN: usize = 30;
/// Bandwidth probe size handed to the client (0x008747A0 sends exactly this
/// many bytes). Distinct from [`PING_LEN`] so the two can be told apart.
pub const PROBE_SIZE: u32 = 64;
/// Length of a bandwidth-probe reply (read at 0x00874ED0): probe id, request
/// id, secret, probes received so far (the client is done when this reaches
/// `numprobes`), the probe's fifth word, and the client's address and port.
pub const PROBE_REPLY_LEN: usize = 28;
/// Receive buffer for the probe port; longer datagrams are cut and refused.
pub const MAX_PROBE_LEN: usize = 1200;
/// Firewall probes remembered per request.
const MAX_FIREWALL_SOURCES: usize = 4;

/// The firewall test's verdict, as sent in `<firetype>`.
///
/// The game treats 0 as "test failed" (0x00874F80); the meaning of the other
/// values has not been confirmed from the game yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Firetype {
    /// No probe arrived: UDP from the client is blocked.
    Blocked = 0,
    /// Probes arrived from the address the client reports: no NAT.
    Open = 1,
    /// Probes arrived, from a translated address.
    Nat = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Qos,
    Firewall,
}

struct Request {
    kind: Kind,
    secret: u32,
    peer: IpAddr,
    created: Instant,
    replies_left: u32,
    probes_received: u32,
    firewall_sources: Vec<SocketAddr>,
}

/// A request id and secret handed to a client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub request_id: u32,
    pub secret: u32,
}

/// Where the UDP side listens; sent to clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QosPorts {
    pub address: Ipv4Addr,
    pub probe: u16,
    pub firewall: [u16; 2],
}

pub struct QosService<E: Entropy + Send> {
    ports: QosPorts,
    entropy: Mutex<E>,
    clock: Box<dyn Clock>,
    requests: Mutex<HashMap<u32, Request>>,
}

impl<E: Entropy + Send> QosService<E> {
    pub fn new(ports: QosPorts, entropy: E, clock: impl Clock + 'static) -> Self {
        Self { ports, entropy: Mutex::new(entropy), clock: Box::new(clock), requests: Mutex::new(HashMap::new()) }
    }

    pub fn ports(&self) -> QosPorts {
        self.ports
    }

    fn issue(&self, kind: Kind, peer: IpAddr) -> std::io::Result<Ticket> {
        let now = self.clock.now();
        let mut requests = self.requests.lock().unwrap_or_else(|e| e.into_inner());
        requests.retain(|_, r| now.duration_since(r.created) < REQUEST_LIFETIME);
        if requests.len() >= MAX_REQUESTS {
            if let Some(oldest) = requests.iter().min_by_key(|(_, r)| r.created).map(|(id, _)| *id) {
                requests.remove(&oldest);
            }
        }
        let mut entropy = self.entropy.lock().unwrap_or_else(|e| e.into_inner());
        let mut attempts = 0;
        let ticket = loop {
            attempts += 1;
            if attempts > 16 {
                return Err(std::io::Error::other("no unused request id found"));
            }
            let mut bytes = [0u8; 8];
            entropy.fill(&mut bytes)?;
            // Kept below 2^31: the client may read them as signed decimals.
            let request_id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) & 0x7fff_ffff;
            let secret = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) & 0x7fff_ffff;
            if request_id != 0 && secret != 0 && !requests.contains_key(&request_id) {
                break Ticket { request_id, secret };
            }
        };
        let replies_left = if kind == Kind::Qos { MAX_PROBE_REPLIES } else { 0 };
        let request = Request {
            kind,
            secret: ticket.secret,
            peer,
            created: now,
            replies_left,
            probes_received: 0,
            firewall_sources: Vec::new(),
        };
        requests.insert(ticket.request_id, request);
        Ok(ticket)
    }

    /// `/qos/qos`: a ticket for the latency test.
    pub fn start_probes(&self, peer: IpAddr) -> std::io::Result<Ticket> {
        self.issue(Kind::Qos, peer)
    }

    /// `/qos/firewall`: a ticket for the firewall test.
    pub fn start_firewall(&self, peer: IpAddr) -> std::io::Result<Ticket> {
        self.issue(Kind::Firewall, peer)
    }

    /// A datagram on the probe port: the reply to send, if any.
    ///
    /// Pings ([`PING_LEN`] bytes) and bandwidth probes ([`PROBE_SIZE`] bytes)
    /// both start with the probe id, request id and secret. Either is
    /// answered only when id and secret match a live latency ticket of the
    /// sending address, at most a bounded number of times per ticket.
    pub fn answer_probe(&self, from: SocketAddr, probe: &[u8]) -> Option<Vec<u8>> {
        if probe.len() != PING_LEN && probe.len() != PROBE_SIZE as usize {
            return None;
        }
        let word = |i: usize| u32::from_be_bytes([probe[4 * i], probe[4 * i + 1], probe[4 * i + 2], probe[4 * i + 3]]);
        let (probe_id, request_id, secret, fifth) = (word(0), word(1), word(2), word(4));
        let SocketAddr::V4(from_v4) = from else { return None };
        let now = self.clock.now();
        let mut requests = self.requests.lock().unwrap_or_else(|e| e.into_inner());
        let request = requests.get_mut(&request_id)?;
        if request.kind != Kind::Qos
            || request.secret != secret
            || request.peer != from.ip()
            || request.replies_left == 0
            || now.duration_since(request.created) >= REQUEST_LIFETIME
        {
            return None;
        }
        request.replies_left -= 1;
        let address = u32::from(*from_v4.ip()).to_be_bytes();
        let port = from_v4.port().to_be_bytes();
        let mut reply = Vec::with_capacity(PING_REPLY_LEN);
        reply.extend_from_slice(&probe_id.to_be_bytes());
        if probe.len() == PING_LEN {
            reply.extend_from_slice(&[0u8; 12]);
            reply.extend_from_slice(&fifth.to_be_bytes());
            reply.extend_from_slice(&address);
            reply.extend_from_slice(&port);
            reply.extend_from_slice(&0u32.to_be_bytes());
        } else {
            request.probes_received = (request.probes_received + 1).min(NUM_PROBES);
            for value in [request_id, secret, request.probes_received, fifth] {
                reply.extend_from_slice(&value.to_be_bytes());
            }
            reply.extend_from_slice(&address);
            reply.extend_from_slice(&port);
            reply.extend_from_slice(&[0u8; 2]);
        }
        Some(reply)
    }

    /// A datagram on a firewall port: recorded when it is a valid probe from
    /// the address that asked for the test. Never answered.
    pub fn record_firewall_probe(&self, from: SocketAddr, datagram: &[u8]) {
        let Ok(probe) = <[u8; 8]>::try_from(datagram) else {
            return;
        };
        let request_id = u32::from_be_bytes([probe[0], probe[1], probe[2], probe[3]]);
        let secret = u32::from_be_bytes([probe[4], probe[5], probe[6], probe[7]]);
        let now = self.clock.now();
        let mut requests = self.requests.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(request) = requests.get_mut(&request_id) {
            if request.kind == Kind::Firewall
                && request.secret == secret
                && request.peer == from.ip()
                && now.duration_since(request.created) < REQUEST_LIFETIME
                && request.firewall_sources.len() < MAX_FIREWALL_SOURCES
                && !request.firewall_sources.contains(&from)
            {
                request.firewall_sources.push(from);
            }
        }
    }

    /// `/qos/firetype`: the verdict for a firewall ticket, or `None` when the
    /// ticket is unknown, expired, someone else's or the secret is wrong.
    /// Each ticket gives one verdict.
    pub fn firetype(&self, peer: IpAddr, ticket: Ticket, reported: Option<SocketAddr>) -> Option<Firetype> {
        let now = self.clock.now();
        let mut requests = self.requests.lock().unwrap_or_else(|e| e.into_inner());
        let request = requests.get(&ticket.request_id)?;
        if request.kind != Kind::Firewall
            || request.secret != ticket.secret
            || request.peer != peer
            || now.duration_since(request.created) >= REQUEST_LIFETIME
        {
            return None;
        }
        let request = requests.remove(&ticket.request_id)?;
        Some(match request.firewall_sources.first() {
            None => Firetype::Blocked,
            Some(_) if reported.is_some_and(|r| request.firewall_sources.contains(&r)) => Firetype::Open,
            Some(_) => Firetype::Nat,
        })
    }
}

/// `<qos>` reply (parsed at 0x008744C9): every field the client checks.
pub fn qos_xml(ticket: Ticket, ports: QosPorts) -> String {
    format!(
        "<qos>\n<numprobes>{NUM_PROBES}</numprobes>\n<probesize>{PROBE_SIZE}</probesize>\n<qosport>{}</qosport>\n\
         <requestid>{}</requestid>\n<reqsecret>{}</reqsecret>\n</qos>\n",
        ports.probe, ticket.request_id, ticket.secret
    )
}

/// `<firewall>` reply (parsed at 0x00874340).
pub fn firewall_xml(ticket: Ticket, ports: QosPorts) -> String {
    format!(
        "<firewall>\n<ipone>{0}</ipone>\n<iptwo>{0}</iptwo>\n<portone>{1}</portone>\n<porttwo>{2}</porttwo>\n\
         <requestid>{3}</requestid>\n<reqsecret>{4}</reqsecret>\n</firewall>\n",
        ports.address, ports.firewall[0], ports.firewall[1], ticket.request_id, ticket.secret
    )
}

/// `<firetype>` reply (parsed at 0x0087445C).
pub fn firetype_xml(firetype: Firetype) -> String {
    format!("<firetype>\n<firetype>{}</firetype>\n</firetype>\n", firetype as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::FixedEntropy;
    use std::sync::Arc;

    #[derive(Clone)]
    struct ManualClock(Arc<Mutex<Instant>>);

    impl Clock for ManualClock {
        fn now(&self) -> Instant {
            *self.0.lock().unwrap()
        }
    }

    const PORTS: QosPorts = QosPorts { address: Ipv4Addr::LOCALHOST, probe: 17553, firewall: [17554, 17555] };
    const CLIENT: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));

    fn service() -> (QosService<FixedEntropy>, ManualClock) {
        let clock = ManualClock(Arc::new(Mutex::new(Instant::now())));
        (QosService::new(PORTS, FixedEntropy(0x11), clock.clone()), clock)
    }

    fn probe(ticket: Ticket) -> Vec<u8> {
        [ticket.request_id.to_be_bytes(), ticket.secret.to_be_bytes()].concat()
    }

    fn ping(ticket: Ticket, probe_id: u32) -> Vec<u8> {
        [probe_id, ticket.request_id, ticket.secret, 0, 0x1234].iter().flat_map(|w| w.to_be_bytes()).collect()
    }

    fn bandwidth_probe(ticket: Ticket, probe_id: u32, index: u32) -> Vec<u8> {
        let mut probe: Vec<u8> =
            [probe_id, ticket.request_id, ticket.secret, index, NUM_PROBES].iter().flat_map(|w| w.to_be_bytes()).collect();
        probe.resize(PROBE_SIZE as usize, 0);
        probe
    }

    fn word(reply: &[u8], i: usize) -> u32 {
        u32::from_be_bytes(reply[4 * i..4 * i + 4].try_into().unwrap())
    }

    #[test]
    fn answers_pings_on_the_ping_path() {
        let (service, _) = service();
        let client = SocketAddr::new(CLIENT, 5000);
        let ticket = service.start_probes(CLIENT).unwrap();
        let reply = service.answer_probe(client, &ping(ticket, 7)).unwrap();
        assert_eq!(reply.len(), PING_REPLY_LEN);
        assert_ne!(PING_REPLY_LEN, PING_LEN);
        assert_eq!((word(&reply, 0), word(&reply, 1), word(&reply, 4)), (7, 0, 0x1234), "kind below 2, time echoed");
        assert_eq!(word(&reply, 5), u32::from(Ipv4Addr::new(10, 0, 0, 2)));
        assert_eq!((&reply[24..26], &reply[26..30]), (&5000u16.to_be_bytes()[..], &[0u8; 4][..]));
    }

    #[test]
    fn answers_bandwidth_probes_and_counts_them() {
        let (service, _) = service();
        let client = SocketAddr::new(CLIENT, 5000);
        let ticket = service.start_probes(CLIENT).unwrap();
        for index in 0..NUM_PROBES {
            let reply = service.answer_probe(client, &bandwidth_probe(ticket, 9, index)).unwrap();
            assert_eq!(reply.len(), PROBE_REPLY_LEN);
            assert_eq!((word(&reply, 0), word(&reply, 1), word(&reply, 2)), (9, ticket.request_id, ticket.secret));
            assert_eq!((word(&reply, 3), word(&reply, 4)), (index + 1, NUM_PROBES));
        }
    }

    #[test]
    fn refuses_bad_probes_and_bounds_replies() {
        let (service, clock) = service();
        let client = SocketAddr::new(CLIENT, 5000);
        let stranger = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 9)), 5000);
        let ticket = service.start_probes(CLIENT).unwrap();
        assert!(service.answer_probe(stranger, &ping(ticket, 1)).is_none(), "other address");
        let wrong = Ticket { secret: ticket.secret ^ 1, ..ticket };
        assert!(service.answer_probe(client, &ping(wrong, 1)).is_none(), "wrong secret");
        assert!(service.answer_probe(client, &ping(ticket, 1)[..19]).is_none(), "odd length");
        let mut answered = 0;
        while service.answer_probe(client, &ping(ticket, 1)).is_some() {
            answered += 1;
        }
        assert_eq!(answered, MAX_PROBE_REPLIES);
        let ticket = service.start_probes(CLIENT).unwrap_or(ticket);
        *clock.0.lock().unwrap() += REQUEST_LIFETIME;
        assert!(service.answer_probe(client, &ping(ticket, 1)).is_none(), "expired");
    }

    #[test]
    fn firewall_verdicts() {
        let (service, _) = service();
        let mapped = SocketAddr::new(CLIENT, 40000);
        let reported = SocketAddr::new(CLIENT, 3659);

        let ticket = service.start_firewall(CLIENT).unwrap();
        assert_eq!(service.firetype(CLIENT, ticket, Some(reported)), Some(Firetype::Blocked));
        assert_eq!(service.firetype(CLIENT, ticket, Some(reported)), None, "one verdict per ticket");

        let ticket = service.start_firewall(CLIENT).unwrap();
        service.record_firewall_probe(reported, &probe(ticket));
        assert_eq!(service.firetype(CLIENT, ticket, Some(reported)), Some(Firetype::Open));

        let ticket = service.start_firewall(CLIENT).unwrap();
        service.record_firewall_probe(mapped, &probe(ticket));
        assert_eq!(service.firetype(CLIENT, ticket, Some(reported)), Some(Firetype::Nat));
    }

    #[test]
    fn firewall_tickets_are_checked() {
        let (service, _) = service();
        let ticket = service.start_firewall(CLIENT).unwrap();
        let wrong_secret = Ticket { secret: ticket.secret ^ 1, ..ticket };
        let other = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 9));
        service.record_firewall_probe(SocketAddr::new(other, 1), &probe(ticket));
        service.record_firewall_probe(SocketAddr::new(CLIENT, 1), &probe(wrong_secret));
        service.record_firewall_probe(SocketAddr::new(CLIENT, 1), &probe(ticket)[..7]);
        assert_eq!(service.firetype(other, ticket, None), None);
        assert_eq!(service.firetype(CLIENT, wrong_secret, None), None);
        assert_eq!(service.firetype(CLIENT, ticket, None), Some(Firetype::Blocked), "bad probes were ignored");
    }

    #[test]
    fn xml_has_what_the_client_reads() {
        let ticket = Ticket { request_id: 5, secret: 6 };
        let qos = qos_xml(ticket, PORTS);
        for part in ["<numprobes>4<", "<probesize>64<", "<qosport>17553<", "<requestid>5<", "<reqsecret>6<"] {
            assert!(qos.contains(part), "{qos}");
        }
        let firewall = firewall_xml(ticket, PORTS);
        assert!(firewall.contains("<ipone>127.0.0.1</ipone>") && firewall.contains("<porttwo>17555</porttwo>"));
        assert_eq!(firetype_xml(Firetype::Open), "<firetype>\n<firetype>1</firetype>\n</firetype>\n");
    }
}
