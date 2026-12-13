//! Sending one Web Push message to one browser (RFC 8030): the payload is
//! encrypted for the browser (RFC 8291, `aes128gcm`, by `web-push-native`),
//! signed for the push service (VAPID, RFC 8292) and POSTed to the
//! subscription's endpoint.

use super::subscriptions::{EndpointPolicy, Subscription};
use super::vapid::{json_escape, VapidKey};
use crate::clock::WallClock;
use std::sync::Arc;
use std::time::Duration;
use web_push_native::WebPushBuilder;

/// Time a push service gets to answer.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// A push service that answers slower than this is skipped, so that one
/// dead host cannot hold up everyone's notifications for long.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// What the push service made of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    Delivered,
    /// 404 or 410: the subscription is gone for good and must be removed.
    Gone,
    /// Anything else; the subscription stays.
    Failed(String),
}

/// A notification as the service worker (`sw.js`) shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushMessage {
    pub title: String,
    pub body: String,
    /// A path on the website, opened when the notification is clicked.
    pub path: String,
    /// Replaces an undelivered message with the same topic (RFC 8030,
    /// section 5.4): up to 32 characters of base64url's alphabet.
    pub topic: Option<String>,
    /// How long the push service keeps it for an offline browser.
    pub ttl: Duration,
}

impl PushMessage {
    /// The JSON the service worker reads.
    pub fn payload(&self) -> String {
        format!(
            r#"{{"title":"{}","body":"{}","url":"{}","tag":"{}"}}"#,
            json_escape(&self.title),
            json_escape(&self.body),
            json_escape(&self.path),
            json_escape(self.topic.as_deref().unwrap_or("paradise"))
        )
    }
}

fn topic_ok(topic: &str) -> bool {
    (1..=32).contains(&topic.len()) && topic.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Carries a finished push request to the push service.
pub trait PushTransport: Send + Sync {
    /// The response's status code.
    fn post(&self, request: http::Request<Vec<u8>>) -> Result<u16, String>;
}

/// HTTPS through `ureq` (rustls, the Mozilla root store). Redirects are not
/// followed and no proxy from the environment is used: the request goes to
/// the checked endpoint and nowhere else. Host names that resolve to the
/// server's own network are refused too ([`PublicOnly`]), in case a name
/// under a push service's domain is ever pointed somewhere it should not.
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    /// Sends to public addresses only.
    pub fn public_only() -> Self {
        Self::with_resolver(PublicOnly { allow_private: false })
    }

    /// Also sends to private and loopback addresses: for a local mock push
    /// service while testing, never in production.
    pub fn allowing_private() -> Self {
        Self::with_resolver(PublicOnly { allow_private: true })
    }

    fn with_resolver(resolver: PublicOnly) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .user_agent("paradise-server")
            .build();
        let connector = ureq::unversioned::transport::DefaultConnector::new();
        Self { agent: ureq::Agent::with_parts(config, connector, resolver) }
    }
}

/// The system resolver, keeping only addresses on the public internet.
#[derive(Debug)]
struct PublicOnly {
    allow_private: bool,
}

impl ureq::unversioned::resolver::Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let all = ureq::unversioned::resolver::DefaultResolver::default().resolve(uri, config, timeout)?;
        let mut kept = self.empty();
        for address in all.iter().filter(|address| self.allow_private || is_public(address.ip())) {
            kept.push(*address);
        }
        if kept.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(kept)
    }
}

/// Whether `ip` is an ordinary internet address: not loopback, private,
/// link-local, shared (CGNAT), documentation, multicast or reserved.
fn is_public(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(v4.is_unspecified()
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_multicast()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && v4.octets()[2] == 0)
                || (a == 198 && (18..20).contains(&b)))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            !(v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
                || first == 0x2001 && v6.segments()[1] == 0x0db8
                || first == 0x0064 && v6.segments()[1] == 0xff9b
                || first == 0x2002)
        }
    }
}

impl PushTransport for UreqTransport {
    fn post(&self, request: http::Request<Vec<u8>>) -> Result<u16, String> {
        self.agent.run(request).map(|response| response.status().as_u16()).map_err(|e| e.to_string())
    }
}

/// Encrypts, signs and sends push messages.
pub struct PushSender {
    vapid: Arc<VapidKey>,
    /// VAPID contact: the website's origin.
    subject: String,
    policy: EndpointPolicy,
    transport: Box<dyn PushTransport>,
    wall_clock: Arc<dyn WallClock>,
}

impl PushSender {
    pub fn new(
        vapid: Arc<VapidKey>,
        subject: String,
        policy: EndpointPolicy,
        transport: Box<dyn PushTransport>,
        wall_clock: Arc<dyn WallClock>,
    ) -> Self {
        Self { vapid, subject, policy, transport, wall_clock }
    }

    /// The HTTP request for `message` to `subscription`.
    pub fn request(
        &self,
        subscription: &Subscription,
        message: &PushMessage,
    ) -> Result<http::Request<Vec<u8>>, String> {
        if !self.policy.allows(subscription.endpoint()) {
            return Err("endpoint no longer allowed".to_owned());
        }
        let endpoint: http::Uri = subscription.endpoint().parse().map_err(|_| "bad endpoint".to_owned())?;
        let browser_key =
            p256::PublicKey::from_sec1_bytes(subscription.p256dh()).map_err(|_| "bad browser key".to_owned())?;
        let mut request = WebPushBuilder::new(endpoint.clone(), browser_key, *subscription.auth())
            .with_valid_duration(message.ttl)
            .build(message.payload())
            .map_err(|e| format!("encryption failed: {e}"))?;
        let authorization = self.vapid.authorization(&endpoint, self.wall_clock.unix_seconds(), &self.subject)?;
        let headers = request.headers_mut();
        let value = |text: &str| http::HeaderValue::from_str(text).map_err(|_| "bad header".to_owned());
        headers.insert(http::header::AUTHORIZATION, value(&authorization)?);
        headers.insert("urgency", value("normal")?);
        if let Some(topic) = message.topic.as_deref().filter(|topic| topic_ok(topic)) {
            headers.insert("topic", value(topic)?);
        }
        Ok(request)
    }

    pub fn send(&self, subscription: &Subscription, message: &PushMessage) -> Delivery {
        let request = match self.request(subscription, message) {
            Ok(request) => request,
            Err(e) => return Delivery::Failed(e),
        };
        match self.transport.post(request) {
            Ok(200..=202) => Delivery::Delivered,
            Ok(404 | 410) => Delivery::Gone,
            Ok(status) => Delivery::Failed(format!("status {status}")),
            Err(e) => Delivery::Failed(e),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::push::subscriptions::tests::{subscription, AUTH};
    use crate::random::FixedEntropy;
    use base64ct::{Base64UrlUnpadded, Encoding};
    use std::sync::Mutex;

    /// The browser's private key matching `subscriptions::tests::P256DH`
    /// (RFC 8291, appendix A).
    const BROWSER_PRIVATE: &str = "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94";

    pub struct FixedClock;

    impl WallClock for FixedClock {
        fn unix_seconds(&self) -> u64 {
            1_800_000_000
        }
    }

    /// Requests a test transport received.
    pub type Sent = Arc<Mutex<Vec<http::Request<Vec<u8>>>>>;

    /// Records requests and answers with a fixed status.
    pub struct Recording {
        pub status: u16,
        pub requests: Sent,
    }

    impl PushTransport for Recording {
        fn post(&self, request: http::Request<Vec<u8>>) -> Result<u16, String> {
            self.requests.lock().unwrap().push(request);
            Ok(self.status)
        }
    }

    pub fn sender(status: u16) -> (PushSender, Sent) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let vapid = Arc::new(VapidKey::generate(&mut FixedEntropy(3)).unwrap());
        let transport = Box::new(Recording { status, requests: requests.clone() });
        let sender = PushSender::new(
            vapid,
            "https://burnout.example.com".into(),
            EndpointPolicy::public(),
            transport,
            Arc::new(FixedClock),
        );
        (sender, requests)
    }

    pub fn message() -> PushMessage {
        PushMessage {
            title: "Rat is playing".into(),
            body: "Signed in to Paradise City".into(),
            path: "/friends".into(),
            topic: Some("online-7".into()),
            ttl: Duration::from_secs(600),
        }
    }

    #[test]
    fn request_is_encrypted_for_the_browser_and_signed() {
        let (sender, requests) = sender(201);
        let target = subscription("https://fcm.googleapis.com/fcm/send/abc");
        assert_eq!(sender.send(&target, &message()), Delivery::Delivered);
        let request = requests.lock().unwrap().pop().unwrap();
        assert_eq!(request.method(), http::Method::POST);
        assert_eq!(request.uri(), "https://fcm.googleapis.com/fcm/send/abc");
        let header = |name: &str| request.headers().get(name).unwrap().to_str().unwrap().to_owned();
        assert_eq!(header("content-encoding"), "aes128gcm");
        assert_eq!(header("ttl"), "600");
        assert_eq!(header("topic"), "online-7");
        assert!(header("authorization").starts_with("vapid t="));
        let secret = p256::SecretKey::from_slice(&Base64UrlUnpadded::decode_vec(BROWSER_PRIVATE).unwrap()).unwrap();
        let auth: [u8; 16] = Base64UrlUnpadded::decode_vec(AUTH).unwrap().try_into().unwrap();
        let plain =
            web_push_native::decrypt(request.body().clone(), &secret, &auth).expect("the browser can decrypt it");
        assert_eq!(
            String::from_utf8(plain).unwrap(),
            r#"{"title":"Rat is playing","body":"Signed in to Paradise City","url":"/friends","tag":"online-7"}"#
        );
    }

    #[test]
    fn gone_and_failed() {
        let target = subscription("https://fcm.googleapis.com/fcm/send/abc");
        assert_eq!(sender(404).0.send(&target, &message()), Delivery::Gone);
        assert_eq!(sender(410).0.send(&target, &message()), Delivery::Gone);
        assert_eq!(sender(500).0.send(&target, &message()), Delivery::Failed("status 500".into()));
        let mut bad_topic = message();
        bad_topic.topic = Some("not a topic!".into());
        let (sender, requests) = sender(201);
        sender.send(&target, &bad_topic);
        assert!(requests.lock().unwrap()[0].headers().get("topic").is_none());
    }

    #[test]
    fn only_public_addresses_are_sent_to() {
        for public in ["142.250.180.10", "17.57.144.10", "2a00:1450:4009:81f::200a"] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
        for private in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.254",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "192.0.0.8",
            "198.18.0.1",
            "240.0.0.1",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "2002:c0a8:101::1",
            "2001:db8::1",
        ] {
            assert!(!is_public(private.parse().unwrap()), "{private}");
        }
    }
}
