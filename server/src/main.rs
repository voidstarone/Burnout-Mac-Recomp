//! Online server for the Burnout Paradise port.
//!
//! Run the port with `PORT_ONLINE_SERVER=127.0.0.1 PORT_TRACE_NET=1`; every EA
//! host name then resolves here and the game's ProtoSSL connects in plaintext.
//!
//! Commands:
//! - `capture`: record every byte on the given ports, answer nothing;
//! - `serve`: run the server: redirector, lobby, QoS and the game-traffic
//!   relay. Accounts are kept in `--accounts FILE`. Two transports:
//!   - local development (default): plain TCP on each service's own port,
//!     every packet printed (password fields never). Clients must name a
//!     loopback or private-network address (docs/ONLINE-SECURITY.md, rule 2).
//!   - public (`--tls-cert`, `--tls-key`): every TCP service behind one TLS 1.3
//!     port (`tunnel.rs`, default 21841); the log names commands, never
//!     packet contents (rule 13). `--public-address` is the address players
//!     reach, handed out in `@dir`, QoS and game lists, when the server binds
//!     0.0.0.0 or sits behind NAT. Deployment: docs/ONLINE-SERVER.md.
//! - `add-account NAME`: create an account in `--accounts FILE`, with the
//!   password read from the first line of standard input (never from the
//!   command line, where other users and shell history could see it). Stop
//!   the server first: it does not reread the file.
//!
//! Security rules for everything in this crate: docs/ONLINE-SECURITY.md.

#![forbid(unsafe_code)]

use paradise_server::accounts::{AccountName, AccountStore, MemoryAccounts};
use paradise_server::clock::{SystemWallClock, WallClock};
use paradise_server::login_tokens::{LoginTokenStore, MemoryLoginTokens};
use paradise_server::lobby::password::Password;
use paradise_server::capture;
use paradise_server::hexdump::hexdump;
use paradise_server::lobby::connection::{Closed, Direction};
use paradise_server::lobby::service::{LobbyLog, LobbyStreamService};
use paradise_server::signups::{SignupLimit, SignupPolicy};
use paradise_server::serving::{spawn_plain_listener, ListenerLimits, StreamService, TimedStream};
use paradise_server::tunnel::{self, ReloadingCertificate, TunnelRoutes};
use paradise_server::qos::net::QosHttpService;
use paradise_server::lobby::fields::{FieldLimits, Fields};
use paradise_server::lobby::packet::Tag;
use paradise_server::lobby::packet::Packet;
use paradise_server::lobby::redirector::{LobbyTarget, Redirector};
use paradise_server::lobby::messages::BuddyTarget;
use paradise_server::lobby::game_messages::ServerSeat;
use paradise_server::lobby::session::{LobbyServices, LobbySession};
use paradise_server::qos::net as qos_net;
use paradise_server::qos::service::{QosPorts, QosService};
use paradise_server::throttle::{LoginThrottle, SystemClock, ThrottlePolicy};
use std::net::UdpSocket;
use paradise_server::random::OsEntropy;
use paradise_server::relay::{Relay, RelayLimits};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

const USAGE: &str = "usage:
  paradise-server capture [--tcp PORT]... [--udp PORT]... [--bind ADDR] [--out DIR]
  paradise-server serve [--bind ADDR] [--public-address ADDR] [--redirector-port PORT] [--lobby-port PORT]
                        [--accounts FILE] [--login-tokens FILE] [--captures DIR] [--relay-dump DIR]
                        [--tls-cert CHAIN.pem --tls-key KEY.pem [--tls-port PORT]]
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
/// The public TLS port: the port of EA's own (SSL) redirector.
const DEFAULT_TLS_PORT: u16 = 21841;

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
    /// Where the buddy-port recordings go.
    captures: PathBuf,
    /// Where to record relayed game traffic; off when `None`.
    relay_dump: Option<PathBuf>,
    /// The address players reach the server at, when it differs from `bind`.
    public_address: Option<Ipv4Addr>,
    /// Public transport; `None` serves plain TCP for local development.
    tls: Option<TlsArgs>,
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
        captures: PathBuf::from("captures"),
        relay_dump: None,
        public_address: None,
        tls: None,
    };
    let (mut tls_cert, mut tls_key, mut tls_port) = (None, None, DEFAULT_TLS_PORT);
    parse_flags(args, |flag, value| {
        match flag {
            "--bind" => parsed.bind = parse("IPv4 address", value)?,
            "--redirector-port" => parsed.redirector_port = parse("port", value)?,
            "--lobby-port" => parsed.lobby_port = parse("port", value)?,
            "--accounts" => parsed.accounts = PathBuf::from(value),
            "--login-tokens" => parsed.login_tokens = Some(PathBuf::from(value)),
            "--captures" => parsed.captures = PathBuf::from(value),
            "--relay-dump" => parsed.relay_dump = Some(PathBuf::from(value)),
            "--public-address" => parsed.public_address = Some(parse("IPv4 address", value)?),
            "--tls-cert" => tls_cert = Some(PathBuf::from(value)),
            "--tls-key" => tls_key = Some(PathBuf::from(value)),
            "--tls-port" => tls_port = parse("port", value)?,
            _ => return Err(format!("unknown option '{flag}'")),
        }
        Ok(())
    })?;
    parsed.tls = match (tls_cert, tls_key) {
        (Some(chain), Some(key)) => Some(TlsArgs { chain, key, port: tls_port }),
        (None, None) => None,
        _ => return Err("--tls-cert and --tls-key go together".into()),
    };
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
    let qos_http: Arc<dyn StreamService> = Arc::new(QosHttpService::new(qos, qos_log, args.tls.is_none()));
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
    let services = LobbyServices {
        accounts,
        logins: Arc::new(LoginThrottle::new(ThrottlePolicy::default(), SystemClock)),
        signups: Arc::new(SignupLimit::new(SignupPolicy::default(), SystemClock)),
        login_tokens,
        wall_clock,
        buddy: BuddyTarget { address: public, port: BUDDY_PORT },
        settings: Arc::new(paradise_server::settings::MemorySettings::default()),
        games,
        relay,
        mailboxes: Arc::new(paradise_server::lobby::mailboxes::Mailboxes::default()),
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
            workers.push(tunnel::spawn(listener, tunnel::server_config(Arc::new(certificate)), routes, listener_limits()));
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
