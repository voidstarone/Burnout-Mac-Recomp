//! Online server for the Burnout Paradise port.
//!
//! Run the port with `PORT_ONLINE_SERVER=127.0.0.1 PORT_TRACE_NET=1`; every EA
//! host name then resolves here and the game's ProtoSSL connects in plaintext.
//!
//! Commands:
//! - `capture`: record every byte on the given ports, answer nothing;
//! - `serve`: run the server: redirector, lobby, QoS and the game-traffic
//!   relay. Accounts are kept in `--accounts FILE`, friends lists in
//!   `--friends FILE` (beside the accounts by default). `--news TEXT` is the
//!   news the game shows after sign-in. Two transports:
//!   - local development (default): plain TCP on each service's own port,
//!     every packet printed (password fields never). Clients must name a
//!     loopback or private-network address (docs/ONLINE-SECURITY.md, rule 2).
//!   - public (`--tls-cert`, `--tls-key`): every TCP service behind one TLS 1.3
//!     port (`tunnel.rs`, default 21841); the log names commands, never
//!     packet contents (rule 13). `--public-address` is the address players
//!     reach, handed out in `@dir`, QoS and game lists, when the server binds
//!     0.0.0.0 or sits behind NAT. Deployment: docs/ONLINE-SERVER.md.
//! - `serve --web-origin https://HOST` (with `--tls-cert`): also the website
//!   (crate::web) on `--web-port` (443) with the same TLS certificate, and
//!   plain HTTP on `--web-redirect-port` (80, `0` for none), which redirects
//!   to HTTPS and answers ACME HTTP-01 challenges from `--acme-webroot`.
//!   Friends who turned notifications on get a Web Push message when a
//!   friend signs in (crate::push); the VAPID key is made on first start.
//! - `add-account NAME`: create an account in `--accounts FILE`, with the
//!   password read from the first line of standard input (never from the
//!   command line, where other users and shell history could see it). Stop
//!   the server first: it does not reread the file.
//!
//! Security rules for everything in this crate: docs/ONLINE-SECURITY.md.

#![forbid(unsafe_code)]

use paradise_server::accounts::{AccountName, AccountStore, MemoryAccounts};
use paradise_server::capture;
use paradise_server::clock::{SystemWallClock, WallClock};
use paradise_server::friends::MemoryFriends;
use paradise_server::hexdump::hexdump;
use paradise_server::lobby::connection::{Closed, Direction};
use paradise_server::lobby::fields::{FieldLimits, Fields};
use paradise_server::lobby::friend_activity::FriendActivity;
use paradise_server::lobby::friend_service::FriendService;
use paradise_server::lobby::game_messages::ServerSeat;
use paradise_server::lobby::messages::BuddyTarget;
use paradise_server::lobby::packet::Packet;
use paradise_server::lobby::packet::Tag;
use paradise_server::lobby::password::Password;
use paradise_server::lobby::redirector::{LobbyTarget, Redirector};
use paradise_server::lobby::service::{LobbyLog, LobbyStreamService};
use paradise_server::lobby::session::{LobbyServices, LobbySession};
use paradise_server::login_tokens::{LoginTokenStore, MemoryLoginTokens};
use paradise_server::news::{News, NewsLink};
use paradise_server::push::sender::{PushSender, UreqTransport};
use paradise_server::push::subscriptions::{EndpointPolicy, MemoryPushStore, PushStore};
use paradise_server::push::vapid::VapidKey;
use paradise_server::push::FriendNotifier;
use paradise_server::qos::net as qos_net;
use paradise_server::qos::net::QosHttpService;
use paradise_server::qos::service::{QosPorts, QosService};
use paradise_server::random::OsEntropy;
use paradise_server::recovery_codes::MemoryRecoveryCodes;
use paradise_server::relay::{Relay, RelayLimits};
use paradise_server::serving::spawn_tls_listener;
use paradise_server::serving::{spawn_plain_listener, ListenerLimits, StreamService, TimedStream};
use paradise_server::signups::{SignupLimit, SignupPolicy};
use paradise_server::login_guard::LoginGuard;
use paradise_server::throttle::{LoginThrottle, SystemClock, ThrottlePolicy};
use paradise_server::tunnel::{self, ReloadingCertificate, TunnelRoutes};
use paradise_server::web::server::{RedirectService, WebService};
use paradise_server::web::site::{PushFeature, Site, SiteServices, MAX_SESSIONS_PER_USER, SESSION_LIFETIME_SECS};
use std::net::UdpSocket;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

const USAGE: &str = "usage:
  paradise-server capture [--tcp PORT]... [--udp PORT]... [--bind ADDR] [--out DIR]
  paradise-server serve [--bind ADDR] [--public-address ADDR] [--redirector-port PORT] [--lobby-port PORT]
                        [--accounts FILE] [--login-tokens FILE] [--friends FILE] [--news TEXT]
                        [--captures DIR] [--relay-dump DIR]
                        [--tls-cert CHAIN.pem --tls-key KEY.pem [--tls-port PORT]
                         [--web-origin https://HOST[:PORT] [--web-port PORT] [--web-redirect-port PORT]
                          [--acme-webroot DIR] [--web-sessions FILE] [--push-subscriptions FILE]
                          [--vapid-key FILE] [--push-test-endpoint URL-PREFIX]]]
  paradise-server add-account NAME [--accounts FILE]   (password on standard input)";

/// Port the game's redirector host name is contacted on.
const REDIRECTOR_PORT: u16 = 21841;
/// Lobby port handed out by `@dir` until the lobby server proper exists.
const DEFAULT_LOBBY_PORT: u16 = 10901;
/// QoS HTTP port: the game's default when `client.cfg` names none (0x0087C303).
/// Buddy (friends and presence) server port, sent in news item 8. Only
/// recorded for now (`capture`): its protocol is not known yet.
const BUDDY_PORT: u16 = 13505;
const QOS_HTTP_PORT: u16 = 17552;
/// QoS UDP ports: latency probes, then the two firewall-test ports.
const QOS_PROBE_PORT: u16 = 17553;
const QOS_FIREWALL_PORTS: [u16; 2] = [17554, 17555];
/// UDP port of the game-traffic relay (rule 5); the runtime sends there.
const RELAY_PORT: u16 = 17560;
/// User ID of the server's own participant in each game; above any account's.
const SERVER_SEAT_USER_ID: u32 = 0x7fff_0000;
/// Account file used when `--accounts` is not given.
const DEFAULT_ACCOUNTS: &str = "accounts.txt";
/// Login token file used when `--login-tokens` is not given, beside the accounts.
const DEFAULT_LOGIN_TOKENS: &str = "login-tokens.txt";
/// Friends file used when `--friends` is not given, beside the accounts.
const DEFAULT_FRIENDS: &str = "friends.txt";
/// The news shown after sign-in unless `--news` says otherwise.
const DEFAULT_NEWS: &str = "communism will win";
/// The public TLS port: the port of EA's own (SSL) redirector.
const DEFAULT_TLS_PORT: u16 = 21841;
/// The website's HTTPS and HTTP ports.
const DEFAULT_WEB_PORT: u16 = 443;
const DEFAULT_WEB_REDIRECT_PORT: u16 = 80;
/// Files of the website, beside the accounts unless given.
const DEFAULT_WEB_SESSIONS: &str = "web-sessions.txt";
const DEFAULT_RECOVERY_CODES: &str = "recovery-codes.txt";
const DEFAULT_PUSH_SUBSCRIPTIONS: &str = "push-subscriptions.txt";
const DEFAULT_VAPID_KEY: &str = "vapid-key.txt";
const DEFAULT_ACME_WEBROOT: &str = "acme";
/// Open website connections, in all and per address.
const MAX_WEB_CONNECTIONS: usize = 512;
const MAX_WEB_CONNECTIONS_PER_ADDRESS: usize = 16;

struct CaptureArgs {
    tcp: Vec<u16>,
    udp: Vec<u16>,
    bind: IpAddr,
    out: PathBuf,
}

struct ServeArgs {
    bind: Ipv4Addr,
    redirector_port: u16,
    lobby_port: u16,
    accounts: PathBuf,
    /// "Remember me" login tokens (hashes only); next to the accounts file
    /// unless given.
    login_tokens: Option<PathBuf>,
    /// Friends lists; next to the accounts file unless given.
    friends: Option<PathBuf>,
    /// The news text.
    news: String,
    /// Where the buddy-port recordings go.
    captures: PathBuf,
    /// Where to record relayed game traffic; off when `None`.
    relay_dump: Option<PathBuf>,
    /// The address players reach the server at, when it differs from `bind`.
    public_address: Option<Ipv4Addr>,
    /// Public transport; `None` serves plain TCP for local development.
    tls: Option<TlsArgs>,
    /// The website; needs `tls`.
    web: Option<WebArgs>,
}

struct WebArgs {
    origin: String,
    port: u16,
    /// 0: no plain HTTP port.
    redirect_port: u16,
    acme_webroot: Option<PathBuf>,
    sessions: Option<PathBuf>,
    push_subscriptions: Option<PathBuf>,
    vapid_key: Option<PathBuf>,
    push_test_endpoint: Option<String>,
}

struct TlsArgs {
    chain: PathBuf,
    key: PathBuf,
    port: u16,
}

impl ServeArgs {
    /// The address handed out to clients.
    fn public_address(&self) -> Ipv4Addr {
        self.public_address.unwrap_or(self.bind)
    }
}

struct AddAccountArgs {
    name: String,
    accounts: PathBuf,
}

/// Splits `--flag value` pairs, calling `apply` for each.
fn parse_flags(
    mut args: impl Iterator<Item = String>,
    mut apply: impl FnMut(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        apply(&flag, &value)?;
    }
    Ok(())
}

fn parse<T: std::str::FromStr>(what: &str, value: &str) -> Result<T, String> {
    value.parse().map_err(|_| format!("bad {what} '{value}'"))
}

fn parse_capture_args(args: impl Iterator<Item = String>) -> Result<CaptureArgs, String> {
    let mut parsed = CaptureArgs {
        tcp: Vec::new(),
        udp: Vec::new(),
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        out: PathBuf::from("captures"),
    };
    parse_flags(args, |flag, value| {
        match flag {
            "--tcp" => parsed.tcp.push(parse("port", value)?),
            "--udp" => parsed.udp.push(parse("port", value)?),
            "--bind" => parsed.bind = parse("address", value)?,
            "--out" => parsed.out = PathBuf::from(value),
            _ => return Err(format!("unknown option '{flag}'")),
        }
        Ok(())
    })?;
    if parsed.tcp.is_empty() && parsed.udp.is_empty() {
        return Err("give at least one --tcp or --udp port".into());
    }
    Ok(parsed)
}

fn parse_serve_args(args: impl Iterator<Item = String>) -> Result<ServeArgs, String> {
    let mut parsed = ServeArgs {
        bind: Ipv4Addr::LOCALHOST,
        redirector_port: REDIRECTOR_PORT,
        lobby_port: DEFAULT_LOBBY_PORT,
        accounts: PathBuf::from(DEFAULT_ACCOUNTS),
        login_tokens: None,
        friends: None,
        news: DEFAULT_NEWS.to_owned(),
        captures: PathBuf::from("captures"),
        relay_dump: None,
        public_address: None,
        tls: None,
        web: None,
    };
    let (mut tls_cert, mut tls_key, mut tls_port) = (None, None, DEFAULT_TLS_PORT);
    let mut web = WebArgs {
        origin: String::new(),
        port: DEFAULT_WEB_PORT,
        redirect_port: DEFAULT_WEB_REDIRECT_PORT,
        acme_webroot: None,
        sessions: None,
        push_subscriptions: None,
        vapid_key: None,
        push_test_endpoint: None,
    };
    parse_flags(args, |flag, value| {
        match flag {
            "--bind" => parsed.bind = parse("IPv4 address", value)?,
            "--redirector-port" => parsed.redirector_port = parse("port", value)?,
            "--lobby-port" => parsed.lobby_port = parse("port", value)?,
            "--accounts" => parsed.accounts = PathBuf::from(value),
            "--login-tokens" => parsed.login_tokens = Some(PathBuf::from(value)),
            "--friends" => parsed.friends = Some(PathBuf::from(value)),
            "--news" => parsed.news = value.to_owned(),
            "--captures" => parsed.captures = PathBuf::from(value),
            "--relay-dump" => parsed.relay_dump = Some(PathBuf::from(value)),
            "--public-address" => parsed.public_address = Some(parse("IPv4 address", value)?),
            "--tls-cert" => tls_cert = Some(PathBuf::from(value)),
            "--tls-key" => tls_key = Some(PathBuf::from(value)),
            "--tls-port" => tls_port = parse("port", value)?,
            "--web-origin" => web.origin = value.to_owned(),
            "--web-port" => web.port = parse("port", value)?,
            "--web-redirect-port" => web.redirect_port = parse("port", value)?,
            "--acme-webroot" => web.acme_webroot = Some(PathBuf::from(value)),
            "--web-sessions" => web.sessions = Some(PathBuf::from(value)),
            "--push-subscriptions" => web.push_subscriptions = Some(PathBuf::from(value)),
            "--vapid-key" => web.vapid_key = Some(PathBuf::from(value)),
            "--push-test-endpoint" => web.push_test_endpoint = Some(value.to_owned()),
            _ => return Err(format!("unknown option '{flag}'")),
        }
        Ok(())
    })?;
    parsed.tls = match (tls_cert, tls_key) {
        (Some(chain), Some(key)) => Some(TlsArgs { chain, key, port: tls_port }),
        (None, None) => None,
        _ => return Err("--tls-cert and --tls-key go together".into()),
    };
    if !web.origin.is_empty() {
        if parsed.tls.is_none() {
            return Err("--web-origin needs --tls-cert and --tls-key: the website is served over HTTPS only".into());
        }
        if web.push_test_endpoint.as_deref().is_some_and(|prefix| !prefix.ends_with('/')) {
            return Err("--push-test-endpoint must end with '/'".into());
        }
        parsed.web = Some(web);
    } else if web.push_test_endpoint.is_some() || web.sessions.is_some() {
        return Err("website options need --web-origin".into());
    }
    News::new(&parsed.news).map_err(|e| format!("--news: {e}"))?;
    if parsed.public_address().is_unspecified() {
        return Err("give --public-address: with --bind 0.0.0.0 the server does not know the address clients reach".into());
    }
    if parsed.tls.is_some() && parsed.relay_dump.is_some() {
        return Err("--relay-dump records players' traffic: local development only, not with --tls-cert".into());
    }
    Ok(parsed)
}

fn parse_add_account_args(mut args: impl Iterator<Item = String>) -> Result<AddAccountArgs, String> {
    let name = args.next().filter(|n| !n.starts_with("--")).ok_or("add-account needs a NAME")?;
    let mut parsed = AddAccountArgs { name, accounts: PathBuf::from(DEFAULT_ACCOUNTS) };
    parse_flags(args, |flag, value| {
        match flag {
            "--accounts" => parsed.accounts = PathBuf::from(value),
            _ => return Err(format!("unknown option '{flag}'")),
        }
        Ok(())
    })?;
    Ok(parsed)
}

fn run_add_account(args: AddAccountArgs) -> Result<(), String> {
    let name = AccountName::parse(args.name.as_bytes()).map_err(|e| e.to_string())?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).map_err(|e| format!("reading the password: {e}"))?;
    let password = Password::new(line.trim_end_matches(['\r', '\n']).as_bytes());
    // Overwrite the copy in `line` whatever happened.
    let wiped = line.len();
    line.clear();
    line.extend(std::iter::repeat_n('\0', wiped));
    let password = password.map_err(|e| format!("password not usable in the game: {e}"))?;
    let store = MemoryAccounts::open(OsEntropy, &args.accounts).map_err(|e| e.to_string())?;
    let id = store.create(&name, &password).map_err(|e| e.to_string())?;
    println!("account {} (user ID {id}) created in {}", name.as_str(), args.accounts.display());
    Ok(())
}

fn warn_if_public(bind: IpAddr) {
    if !bind.is_loopback() {
        eprintln!("paradise-server: warning: listening on {bind} accepts connections from the network");
    }
}

fn run_capture(args: CaptureArgs) -> std::io::Result<()> {
    warn_if_public(args.bind);
    let log = capture::CaptureLog::new(&args.out, capture::Limits::default())?;
    let mut workers = Vec::new();
    for port in args.tcp {
        workers.push(capture::spawn_tcp(log.clone(), args.bind, port)?);
    }
    for port in args.udp {
        workers.push(capture::spawn_udp(log.clone(), args.bind, port)?);
    }
    for worker in workers {
        let _ = worker.join();
    }
    Ok(())
}

/// Commands whose body holds a password; their values are never printed.
const CARRIES_PASSWORD: [Tag; 3] = [Tag::new(b"acct"), Tag::new(b"auth"), Tag::new(b"pass")];

/// Lobby log of the local development server: every packet, in full, except
/// password fields. Rule 13 forbids it on a public server.
struct PacketDump {
    console: Arc<Mutex<()>>,
}

impl LobbyLog for PacketDump {
    fn opened(&self, name: &str, id: u64, peer: SocketAddr) {
        let _guard = self.console.lock().unwrap_or_else(|e| e.into_inner());
        println!("[{name} {id}] connection from {peer}");
    }

    fn packet(&self, name: &str, id: u64, direction: Direction, packet: &Packet) {
        let _guard = self.console.lock().unwrap_or_else(|e| e.into_inner());
        let arrow = if direction == Direction::In { "<-" } else { "->" };
        println!("[{name} {id}] {arrow} {} code={} {} bytes", packet.command, packet.code, packet.body.len());
        if CARRIES_PASSWORD.contains(&packet.command) {
            // The password is only obfuscated, with a key this log also shows.
            let names = Fields::parse(&packet.body, &FieldLimits::default())
                .map(|fields| fields.keys().collect::<Vec<_>>().join(" "))
                .unwrap_or_else(|e| format!("(unparsed: {e})"));
            println!("  fields: {names} (values not logged)");
        } else {
            print!("{}", hexdump(&packet.body));
        }
    }

    fn closed(&self, name: &str, id: u64, _peer: SocketAddr, closed: &Closed) {
        let _guard = self.console.lock().unwrap_or_else(|e| e.into_inner());
        println!("[{name} {id}] {closed}");
    }
}

/// Lobby log of the public server (rule 13): connections, how they ended and
/// the commands clients sent, never packet contents.
struct EventLog {
    console: Arc<Mutex<()>>,
}

impl LobbyLog for EventLog {
    fn opened(&self, name: &str, id: u64, peer: SocketAddr) {
        let _guard = self.console.lock().unwrap_or_else(|e| e.into_inner());
        println!("[{name} {id}] connection from {peer}");
    }

    fn packet(&self, name: &str, id: u64, direction: Direction, packet: &Packet) {
        if direction == Direction::In {
            let _guard = self.console.lock().unwrap_or_else(|e| e.into_inner());
            println!("[{name} {id}] <- {}", packet.command);
        }
    }

    fn closed(&self, name: &str, id: u64, peer: SocketAddr, closed: &Closed) {
        let _guard = self.console.lock().unwrap_or_else(|e| e.into_inner());
        println!("[{name} {id}] {peer}: {closed}");
    }
}

/// Closes every connection: a port the game contacts that has no server yet.
struct NotServed(&'static str);

impl StreamService for NotServed {
    fn serve(&self, _stream: &mut dyn TimedStream, peer: SocketAddr, id: u64) {
        println!("[{} {id}] {peer}: not served yet, closed", self.0);
    }
}

/// Open connections, in all and from one address, per listener.
const MAX_CONNECTIONS: usize = 1024;
/// A player has a redirector, lobby and QoS connection at most at once;
/// a few players may share an address (NAT).
const MAX_CONNECTIONS_PER_ADDRESS: usize = 16;

fn listener_limits() -> ListenerLimits {
    ListenerLimits::new(MAX_CONNECTIONS, MAX_CONNECTIONS_PER_ADDRESS)
}

fn run_serve(args: ServeArgs) -> std::io::Result<()> {
    warn_if_public(args.bind.into());
    let public = args.public_address();
    if public != args.bind {
        println!("handing out {public} as the server's address");
    }
    let console = Arc::new(Mutex::new(()));
    let target = LobbyTarget { address: public, port: args.lobby_port };
    let store = MemoryAccounts::open(OsEntropy, &args.accounts).map_err(std::io::Error::other)?;
    println!("{} accounts loaded from {}", store.len(), args.accounts.display());
    let accounts: Arc<dyn AccountStore> = Arc::new(store);
    let wall_clock: Arc<dyn WallClock> = Arc::new(SystemWallClock);
    let tokens_path = args.login_tokens.clone().unwrap_or_else(|| args.accounts.with_file_name(DEFAULT_LOGIN_TOKENS));
    let tokens = MemoryLoginTokens::open(OsEntropy, &tokens_path, wall_clock.unix_seconds()).map_err(std::io::Error::other)?;
    println!("{} login tokens loaded from {}", tokens.len(), tokens_path.display());
    let login_tokens: Arc<dyn LoginTokenStore> = Arc::new(tokens);
    let friends_path = args.friends.clone().unwrap_or_else(|| args.accounts.with_file_name(DEFAULT_FRIENDS));
    let friend_store = MemoryFriends::open(&friends_path).map_err(std::io::Error::other)?;
    println!("{} friend relations loaded from {}", friend_store.len(), friends_path.display());
    let news = News::new(&args.news).map_err(std::io::Error::other)?;
    let qos = Arc::new(QosService::new(
        QosPorts { address: public, probe: QOS_PROBE_PORT, firewall: QOS_FIREWALL_PORTS },
        OsEntropy,
        SystemClock,
    ));
    let qos_probe = UdpSocket::bind((args.bind, QOS_PROBE_PORT))?;
    let qos_firewall = [UdpSocket::bind((args.bind, QOS_FIREWALL_PORTS[0]))?, UdpSocket::bind((args.bind, QOS_FIREWALL_PORTS[1]))?];
    println!("qos listening udp/{}:{QOS_PROBE_PORT} and {:?}", args.bind, QOS_FIREWALL_PORTS);
    let qos_console = Arc::clone(&console);
    let qos_log: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |line: &str| {
        let _guard = qos_console.lock().unwrap_or_else(|e| e.into_inner());
        println!("[qos] {line}");
    });
    let [firewall_one, firewall_two] = qos_firewall;
    let mut workers = vec![
        qos_net::spawn_probe_responder(qos_probe, Arc::clone(&qos), Arc::clone(&qos_log)),
        qos_net::spawn_firewall_listener(firewall_one, Arc::clone(&qos)),
        qos_net::spawn_firewall_listener(firewall_two, Arc::clone(&qos)),
    ];
    let qos_http: Arc<dyn StreamService> =
        Arc::new(QosHttpService::new(qos, qos_log, args.tls.is_none()).with_news(news));
    let games = Arc::new(paradise_server::games::GameDirectory::default());
    let relay = Arc::new(Relay::new(Arc::clone(&games), RelayLimits::default()));
    let relay_socket = UdpSocket::bind((args.bind, RELAY_PORT))?;
    println!("relay listening udp/{}:{RELAY_PORT}", args.bind);
    let relay_console = Arc::clone(&console);
    let recording = match &args.relay_dump {
        Some(dir) => {
            println!("relay recording forwarded game traffic to {}", dir.display());
            Some(paradise_server::relay_recording::RelayRecording::new(dir.clone())?)
        }
        None => None,
    };
    workers.push(paradise_server::relay::spawn(
        relay_socket,
        Arc::clone(&relay),
        recording,
        Arc::new(move |line: &str| {
            let _guard = relay_console.lock().unwrap_or_else(|e| e.into_inner());
            println!("[relay] {line}");
        }),
    ));
    let mailboxes = Arc::new(paradise_server::lobby::mailboxes::Mailboxes::default());
    let mut friends = FriendService::new(
        Arc::clone(&accounts),
        Arc::new(friend_store),
        Arc::new(FriendActivity::default()),
        Arc::clone(&mailboxes),
    );
    let logins = Arc::new(LoginGuard::standard(SystemClock));
    let signups = Arc::new(SignupLimit::new(SignupPolicy::default(), SystemClock));
    let push = match &args.web {
        Some(web) => {
            let push = start_push(&args, web, Arc::clone(&wall_clock), Arc::clone(&console))?;
            friends = friends.with_observer(push.notifier.clone());
            Some(push)
        }
        None => None,
    };
    let site = match (&args.web, push) {
        (Some(web), push) => {
            let sessions_path =
                web.sessions.clone().unwrap_or_else(|| args.accounts.with_file_name(DEFAULT_WEB_SESSIONS));
            let sessions = MemoryLoginTokens::open(OsEntropy, &sessions_path, wall_clock.unix_seconds())
                .map_err(std::io::Error::other)?
                .with_limits(SESSION_LIFETIME_SECS, MAX_SESSIONS_PER_USER);
            println!("{} web sessions loaded from {}", sessions.len(), sessions_path.display());
            let recovery_path = args.accounts.with_file_name(DEFAULT_RECOVERY_CODES);
            let recovery = MemoryRecoveryCodes::open(OsEntropy, &recovery_path).map_err(std::io::Error::other)?;
            println!("{} recovery codes loaded from {}", recovery.len(), recovery_path.display());
            let services = SiteServices {
                accounts: Arc::clone(&accounts),
                friends: friends.clone(),
                logins: Arc::clone(&logins),
                signups: Arc::clone(&signups),
                probes: LoginThrottle::new(
                    ThrottlePolicy { free_failures: 10, ..ThrottlePolicy::default() },
                    SystemClock,
                ),
                sessions: Arc::new(sessions),
                game_tokens: Arc::clone(&login_tokens),
                recovery: Arc::new(recovery),
                wall_clock: Arc::clone(&wall_clock),
                push,
            };
            Some(Arc::new(Site::new(&web.origin, services, Box::new(OsEntropy)).map_err(std::io::Error::other)?))
        }
        (None, _) => None,
    };
    let started = wall_clock.unix_seconds();
    let services = LobbyServices {
        accounts,
        logins,
        signups,
        login_tokens,
        wall_clock,
        buddy: BuddyTarget { address: public, port: BUDDY_PORT },
        // Dated by the server's start: the news counts as new (see NEWS_DATE).
        news: Some(NewsLink::new(public, QOS_HTTP_PORT, started)),
        friends,
        settings: Arc::new(paradise_server::settings::MemorySettings::default()),
        games,
        relay,
        mailboxes,
        server_seat: ServerSeat { user_id: SERVER_SEAT_USER_ID, address: public },
    };
    let lobby_log: Arc<dyn LobbyLog> = match args.tls {
        Some(_) => Arc::new(EventLog { console: Arc::clone(&console) }),
        None => Arc::new(PacketDump { console: Arc::clone(&console) }),
    };
    let redirector: Arc<dyn StreamService> = Arc::new(LobbyStreamService::new(
        "redirector",
        Box::new(move |_| Box::new(Redirector::new(target, OsEntropy, FieldLimits::default()))),
        Arc::clone(&lobby_log),
    ));
    let lobby: Arc<dyn StreamService> = Arc::new(LobbyStreamService::new(
        "lobby",
        Box::new(move |peer| Box::new(LobbySession::new(OsEntropy, FieldLimits::default(), services.clone(), peer))),
        lobby_log,
    ));
    match &args.tls {
        Some(tls) => {
            let certificate = ReloadingCertificate::open(tls.chain.clone(), tls.key.clone()).map_err(std::io::Error::other)?;
            let mut routes = TunnelRoutes::default();
            routes
                .add(args.redirector_port, redirector)
                .add(args.lobby_port, lobby)
                .add(QOS_HTTP_PORT, qos_http)
                .add(BUDDY_PORT, Arc::new(NotServed("buddy")));
            let listener = TcpListener::bind((args.bind, tls.port))?;
            println!("TLS tunnel listening tcp/{}:{} (redirector, lobby, qos http)", args.bind, tls.port);
            let certificate = Arc::new(certificate);
            workers.push(tunnel::spawn(
                listener,
                tunnel::server_config(Arc::clone(&certificate)),
                routes,
                listener_limits(),
            ));
            if let (Some(web), Some(site)) = (&args.web, site) {
                let limits = ListenerLimits::new(MAX_WEB_CONNECTIONS, MAX_WEB_CONNECTIONS_PER_ADDRESS);
                let listener = TcpListener::bind((args.bind, web.port))?;
                println!("website {} listening tcp/{}:{} (HTTPS)", site.origin(), args.bind, web.port);
                let service: Arc<dyn StreamService> = Arc::new(WebService::new(Arc::clone(&site)));
                workers.push(spawn_tls_listener(
                    "web",
                    listener,
                    tunnel::web_server_config(certificate),
                    service,
                    limits.clone(),
                ));
                if web.redirect_port != 0 {
                    let webroot =
                        web.acme_webroot.clone().unwrap_or_else(|| args.accounts.with_file_name(DEFAULT_ACME_WEBROOT));
                    let listener = TcpListener::bind((args.bind, web.redirect_port))?;
                    println!(
                        "website redirect listening tcp/{}:{} (HTTP to HTTPS, ACME challenges from {})",
                        args.bind,
                        web.redirect_port,
                        webroot.display()
                    );
                    let service: Arc<dyn StreamService> = Arc::new(RedirectService::new(site.origin(), Some(webroot)));
                    // Its own limits: port 80 must not use up the website's slots.
                    let redirect_limits = ListenerLimits::new(MAX_WEB_CONNECTIONS, MAX_WEB_CONNECTIONS_PER_ADDRESS);
                    workers.push(spawn_plain_listener("http", listener, service, redirect_limits));
                }
            }
        }
        None => {
            let plain = [
                ("redirector", args.redirector_port, redirector),
                ("lobby", args.lobby_port, lobby),
                ("qos", QOS_HTTP_PORT, qos_http),
            ];
            for (name, port, service) in plain {
                let listener = TcpListener::bind((args.bind, port))?;
                println!("{name} listening tcp/{}:{port}", args.bind);
                workers.push(spawn_plain_listener(name, listener, service, listener_limits()));
            }
            let buddy_log = capture::CaptureLog::new(&args.captures, capture::Limits::default())?;
            workers.push(capture::spawn_tcp(buddy_log, args.bind.into(), BUDDY_PORT)?);
        }
    }
    for worker in workers {
        let _ = worker.join();
    }
    Ok(())
}

/// Web Push: the subscription store, the VAPID key (made on first start)
/// and the notifier with its sending thread.
fn start_push(
    args: &ServeArgs,
    web: &WebArgs,
    wall_clock: Arc<dyn WallClock>,
    console: Arc<Mutex<()>>,
) -> std::io::Result<PushFeature> {
    let store_path =
        web.push_subscriptions.clone().unwrap_or_else(|| args.accounts.with_file_name(DEFAULT_PUSH_SUBSCRIPTIONS));
    let store = MemoryPushStore::open(&store_path).map_err(std::io::Error::other)?;
    println!("{} push subscriptions loaded from {}", store.len(), store_path.display());
    let store: Arc<dyn PushStore> = Arc::new(store);
    let key_path = web.vapid_key.clone().unwrap_or_else(|| args.accounts.with_file_name(DEFAULT_VAPID_KEY));
    let existed = key_path.exists();
    let vapid = Arc::new(VapidKey::load_or_create(&key_path, &mut OsEntropy).map_err(std::io::Error::other)?);
    println!("VAPID key {} {}", if existed { "loaded from" } else { "created in" }, key_path.display());
    let mut policy = EndpointPolicy::public();
    if let Some(prefix) = &web.push_test_endpoint {
        eprintln!("paradise-server: warning: push messages may also go to {prefix} (testing only)");
        policy = policy.with_test_prefix(prefix);
    }
    let sender = PushSender::new(
        Arc::clone(&vapid),
        web.origin.clone(),
        policy.clone(),
        Box::new(if web.push_test_endpoint.is_some() { UreqTransport::allowing_private() } else { UreqTransport::public_only() }),
        wall_clock,
    );
    let log: paradise_server::push::PushLog = Arc::new(move |line: &str| {
        let _guard = console.lock().unwrap_or_else(|e| e.into_inner());
        println!("[push] {line}");
    });
    let (notifier, _worker) = FriendNotifier::spawn(Arc::clone(&store), sender, SystemClock, log);
    Ok(PushFeature { store, notifier, public_key: vapid.public_key().to_owned(), policy })
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("capture") => parse_capture_args(args).and_then(|a| run_capture(a).map_err(|e| e.to_string())),
        Some("serve") => parse_serve_args(args).and_then(|a| run_serve(a).map_err(|e| e.to_string())),
        Some("add-account") => parse_add_account_args(args).and_then(run_add_account),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("paradise-server: {e}");
            ExitCode::FAILURE
        }
    }
}
