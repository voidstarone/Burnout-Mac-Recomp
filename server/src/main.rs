//! Online server for the Burnout Paradise port.
//!
//! Run the port with `PORT_ONLINE_SERVER=127.0.0.1 PORT_TRACE_NET=1`; every EA
//! host name then resolves here and the game's ProtoSSL connects in plaintext.
//!
//! Commands:
//! - `capture`: record every byte on the given ports, answer nothing;
//! - `serve`: answer the redirector (`@tic`, `@dir`) and the lobby handshake
//!   and lobby (`addr`, `skey`, `news`, `sele`, `acct`, `auth`), printing
//!   every packet. The first command not handled yet is printed, then the
//!   connection is closed. Accounts are kept in `--accounts FILE`.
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
use paradise_server::limits::ConnectionLimiter;
use paradise_server::lobby::connection::{self, ConnectionLimits, Direction, Responder};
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
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::thread;

const USAGE: &str = "usage:
  paradise-server capture [--tcp PORT]... [--udp PORT]... [--bind ADDR] [--out DIR]
  paradise-server serve [--bind ADDR] [--redirector-port PORT] [--lobby-port PORT] [--accounts FILE] [--login-tokens FILE] [--captures DIR] [--relay-dump DIR]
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
    };
    parse_flags(args, |flag, value| {
        match flag {
            "--bind" => parsed.bind = parse("IPv4 address", value)?,
            "--redirector-port" => parsed.redirector_port = parse("port", value)?,
            "--lobby-port" => parsed.lobby_port = parse("port", value)?,
            "--accounts" => parsed.accounts = PathBuf::from(value),
            "--login-tokens" => parsed.login_tokens = Some(PathBuf::from(value)),
            "--captures" => parsed.captures = PathBuf::from(value),
            "--relay-dump" => parsed.relay_dump = Some(PathBuf::from(value)),
            _ => return Err(format!("unknown option '{flag}'")),
        }
        Ok(())
    })?;
    if parsed.bind.is_unspecified() {
        return Err("--bind needs the address clients reach, not 0.0.0.0: @dir hands it out".into());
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

/// Prints one lobby packet. Development only: rule 13 forbids full packet
/// contents in the logs of a public server.
fn print_packet(console: &Mutex<()>, name: &str, id: u64, direction: Direction, packet: &Packet) {
    let _guard = console.lock().unwrap_or_else(|e| e.into_inner());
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

/// Accepts connections on `listener`, each served on its own thread by a
/// responder from `new_responder`, with connection and packet limits.
fn spawn_lobby_listener<R, F>(
    name: &'static str,
    listener: TcpListener,
    new_responder: F,
    console: Arc<Mutex<()>>,
) -> thread::JoinHandle<()>
where
    R: Responder + Send + 'static,
    F: Fn(IpAddr) -> R + Send + 'static,
{
    let limiter = ConnectionLimiter::new(16);
    let limits = ConnectionLimits::default();
    thread::spawn(move || {
        for (id, stream) in (1u64..).zip(listener.incoming()) {
            let mut stream = match stream {
                Ok(stream) => stream,
                Err(e) => {
                    eprintln!("[{name}] accept failed: {e}");
                    continue;
                }
            };
            let Some(slot) = limiter.claim() else {
                eprintln!("[{name}] connection refused: limit of {} open connections", limiter.max());
                continue;
            };
            let Ok(peer_address) = stream.peer_addr() else {
                continue;
            };
            let mut responder = new_responder(peer_address.ip());
            let console = Arc::clone(&console);
            thread::spawn(move || {
                let peer = peer_address.to_string();
                println!("[{name} {id}] connection from {peer}");
                let closed = connection::serve_tcp(&mut stream, &mut responder, &limits, &mut |direction, packet| {
                    print_packet(&console, name, id, direction, packet)
                });
                println!("[{name} {id}] {closed}");
                drop(slot);
            });
        }
    })
}

fn run_serve(args: ServeArgs) -> std::io::Result<()> {
    warn_if_public(args.bind.into());
    let console = Arc::new(Mutex::new(()));
    let redirector_listener = TcpListener::bind((args.bind, args.redirector_port))?;
    let lobby_listener = TcpListener::bind((args.bind, args.lobby_port))?;
    println!("redirector listening tcp/{}:{}", args.bind, args.redirector_port);
    println!("lobby listening tcp/{}:{}", args.bind, args.lobby_port);
    let target = LobbyTarget { address: args.bind, port: args.lobby_port };
    let store = MemoryAccounts::open(OsEntropy, &args.accounts).map_err(std::io::Error::other)?;
    println!("{} accounts loaded from {}", store.len(), args.accounts.display());
    let accounts: Arc<dyn AccountStore> = Arc::new(store);
    let wall_clock: Arc<dyn WallClock> = Arc::new(SystemWallClock);
    let tokens_path = args.login_tokens.clone().unwrap_or_else(|| args.accounts.with_file_name(DEFAULT_LOGIN_TOKENS));
    let tokens = MemoryLoginTokens::open(OsEntropy, &tokens_path, wall_clock.unix_seconds()).map_err(std::io::Error::other)?;
    println!("{} login tokens loaded from {}", tokens.len(), tokens_path.display());
    let login_tokens: Arc<dyn LoginTokenStore> = Arc::new(tokens);
    let qos = Arc::new(QosService::new(
        QosPorts { address: args.bind, probe: QOS_PROBE_PORT, firewall: QOS_FIREWALL_PORTS },
        OsEntropy,
        SystemClock,
    ));
    let qos_http = TcpListener::bind((args.bind, QOS_HTTP_PORT))?;
    let qos_probe = UdpSocket::bind((args.bind, QOS_PROBE_PORT))?;
    let qos_firewall = [UdpSocket::bind((args.bind, QOS_FIREWALL_PORTS[0]))?, UdpSocket::bind((args.bind, QOS_FIREWALL_PORTS[1]))?];
    println!(
        "qos listening tcp/{0}:{QOS_HTTP_PORT}, udp/{0}:{QOS_PROBE_PORT} and {1:?}",
        args.bind, QOS_FIREWALL_PORTS
    );
    let qos_console = Arc::clone(&console);
    let qos_log: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |line: &str| {
        let _guard = qos_console.lock().unwrap_or_else(|e| e.into_inner());
        println!("[qos] {line}");
    });
    let [firewall_one, firewall_two] = qos_firewall;
    let qos_workers = [
        qos_net::spawn_http(qos_http, Arc::clone(&qos), Arc::clone(&qos_log)),
        qos_net::spawn_probe_responder(qos_probe, Arc::clone(&qos), qos_log),
        qos_net::spawn_firewall_listener(firewall_one, Arc::clone(&qos)),
        qos_net::spawn_firewall_listener(firewall_two, qos),
    ];
    let buddy_log = capture::CaptureLog::new(&args.captures, capture::Limits::default())?;
    let buddy_worker = capture::spawn_tcp(buddy_log, args.bind.into(), BUDDY_PORT)?;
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
    let relay_worker = paradise_server::relay::spawn(
        relay_socket,
        Arc::clone(&relay),
        recording,
        Arc::new(move |line: &str| {
            let _guard = relay_console.lock().unwrap_or_else(|e| e.into_inner());
            println!("[relay] {line}");
        }),
    );
    let services = LobbyServices {
        accounts,
        logins: Arc::new(LoginThrottle::new(ThrottlePolicy::default(), SystemClock)),
        login_tokens,
        wall_clock,
        buddy: BuddyTarget { address: args.bind, port: BUDDY_PORT },
        settings: Arc::new(paradise_server::settings::MemorySettings::default()),
        games,
        relay,
        mailboxes: Arc::new(paradise_server::lobby::mailboxes::Mailboxes::default()),
        server_seat: ServerSeat { user_id: SERVER_SEAT_USER_ID, address: args.bind },
    };
    let workers = [
        spawn_lobby_listener(
            "redirector",
            redirector_listener,
            move |_| Redirector::new(target, OsEntropy, FieldLimits::default()),
            Arc::clone(&console),
        ),
        spawn_lobby_listener(
            "lobby",
            lobby_listener,
            move |peer| LobbySession::new(OsEntropy, FieldLimits::default(), services.clone(), peer),
            console,
        ),
    ];
    for worker in workers.into_iter().chain(qos_workers).chain([buddy_worker, relay_worker]) {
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
