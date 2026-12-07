//! Bot players for the online server: sign in, join online Freeburn and stay,
//! without running the game. See docs/ONLINE-CLIENTS.md.
//!
//! The password is read from the first line of standard input, never from
//! the command line. With `--count N` the bots are named NAME1..NAMEN and
//! share that password; `--create` signs each one up first if needed.

#![forbid(unsafe_code)]

use paradise_server::bot::link::StreamLink;
use paradise_server::bot::relay_client::{PeerDatagram, RelayClient};
use paradise_server::bot::{Bot, BotError, BotObserver, GameSummary, JoinMode};
use paradise_server::hexdump::hexdump;
use paradise_server::lobby::messages::{ACCT, AUTH, PERS};
use paradise_server::lobby::packet::Packet;
use paradise_server::random::OsEntropy;
use std::fs;
use std::io::BufRead;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

const USAGE: &str = "usage: paradise-bot --name NAME [--count N] [--create] [--mode join-or-create|join|create]
                    [--stay SECONDS] [--server ADDR] [--lobby-port PORT] [--relay-port PORT]
                    [--dump DIR] [--verbose]    (password on standard input)";

/// How long a receive waits; also how often the relay is polled.
const POLL: Duration = Duration::from_millis(100);
/// Peer datagrams printed in full before switching to a count every [`SUMMARY_EVERY`].
const PRINT_FIRST: u64 = 10;
const SUMMARY_EVERY: Duration = Duration::from_secs(10);

#[derive(Clone)]
struct Args {
    name: String,
    count: u32,
    create: bool,
    mode: JoinMode,
    /// Zero: stay until stopped.
    stay: Duration,
    server: Ipv4Addr,
    lobby_port: u16,
    relay_port: u16,
    dump: Option<PathBuf>,
    verbose: bool,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args {
        name: String::new(),
        count: 1,
        create: false,
        mode: JoinMode::JoinOrCreate,
        stay: Duration::ZERO,
        server: Ipv4Addr::LOCALHOST,
        lobby_port: 10901,
        relay_port: 17560,
        dump: None,
        verbose: false,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--name" => parsed.name = value()?,
            "--count" => parsed.count = value()?.parse().ok().filter(|n| (1..=8).contains(n)).ok_or("--count is 1 to 8")?,
            "--create" => parsed.create = true,
            "--mode" => {
                parsed.mode = match value()?.as_str() {
                    "join-or-create" => JoinMode::JoinOrCreate,
                    "join" => JoinMode::JoinOnly,
                    "create" => JoinMode::Create,
                    other => return Err(format!("unknown mode {other}")),
                }
            }
            "--stay" => parsed.stay = Duration::from_secs(value()?.parse().map_err(|_| "--stay takes seconds")?),
            "--server" => parsed.server = value()?.parse().map_err(|_| "--server takes an IPv4 address")?,
            "--lobby-port" => parsed.lobby_port = value()?.parse().map_err(|_| "bad --lobby-port")?,
            "--relay-port" => parsed.relay_port = value()?.parse().map_err(|_| "bad --relay-port")?,
            "--dump" => parsed.dump = Some(PathBuf::from(value()?)),
            "--verbose" => parsed.verbose = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if parsed.name.is_empty() {
        return Err("--name is required".into());
    }
    Ok(parsed)
}

/// Prints what one bot does, each line tagged with its name.
struct Console {
    label: String,
    verbose: bool,
}

impl Console {
    fn say(&self, text: &str) {
        println!("[{}] {text}", self.label);
    }

    fn packet(&self, arrow: &str, packet: &Packet) {
        if !self.verbose {
            return;
        }
        self.say(&format!("{arrow} {} code={} {} bytes", packet.command, packet.code, packet.body.len()));
        // Sign-up and login carry the encoded password, `pers` the relay ticket.
        if ![ACCT, AUTH, PERS].contains(&packet.command) {
            print!("{}", hexdump(&packet.body));
        }
    }
}

impl BotObserver for Console {
    fn sent(&mut self, packet: &Packet) {
        self.packet("->", packet);
    }

    fn received(&mut self, packet: &Packet) {
        self.packet("<-", packet);
    }

    fn game_changed(&mut self, game: &GameSummary) {
        self.say(&format!("game {}: host {}, players {}", game.ident, game.session_host, game.players.join(", ")));
    }

    fn note(&mut self, text: &str) {
        self.say(text);
    }
}

/// Counts, prints and optionally saves the peer datagrams one bot receives.
struct PeerLog {
    label: String,
    dump: Option<PathBuf>,
    total: u64,
    since_summary: u64,
    last_summary: Instant,
}

impl PeerLog {
    fn record(&mut self, datagram: &PeerDatagram) {
        self.total += 1;
        self.since_summary += 1;
        if self.total <= PRINT_FIRST {
            println!(
                "[{}] peer {}:{} sent {} bytes\n{}",
                self.label,
                datagram.from,
                datagram.from_port,
                datagram.payload.len(),
                hexdump(&datagram.payload)
            );
        }
        if let Some(dir) = &self.dump {
            let path = dir.join(format!("{}-{:06}-{}.bin", self.label, self.total, datagram.from));
            if let Err(e) = fs::write(&path, &datagram.payload) {
                eprintln!("[{}] cannot write {}: {e}", self.label, path.display());
            }
        }
    }

    fn summarize(&mut self) {
        if self.last_summary.elapsed() >= SUMMARY_EVERY {
            if self.since_summary > 0 && self.total > PRINT_FIRST {
                println!("[{}] {} peer datagrams in the last {}s ({} in all)", self.label, self.since_summary, SUMMARY_EVERY.as_secs(), self.total);
            }
            self.since_summary = 0;
            self.last_summary = Instant::now();
        }
    }
}

fn run_bot(args: &Args, name: &str, password: &str) -> Result<(), BotError> {
    let console = Console { label: name.to_owned(), verbose: args.verbose };
    let stream = TcpStream::connect((args.server, args.lobby_port))?;
    stream.set_read_timeout(Some(POLL))?;
    stream.set_nodelay(true)?;
    let local = match stream.local_addr()? {
        SocketAddr::V4(v4) => (*v4.ip(), v4.port()),
        SocketAddr::V6(v6) => (v6.ip().to_ipv4_mapped().unwrap_or(Ipv4Addr::LOCALHOST), v6.port()),
    };
    let mut bot = Bot::new(StreamLink::new(stream), console);
    let signed = bot.sign_in(local, name, password, args.create, &mut OsEntropy)?;
    let user = bot.user_id().map_or("?".into(), |id| id.to_string());
    bot.observer().say(&format!("signed in as {} (user {user})", signed.persona));

    let relay = match signed.relay_ticket {
        Some(ticket) => {
            let client = RelayClient::new(SocketAddr::new(IpAddr::V4(args.server), args.relay_port), ticket)?;
            client.register()?;
            Some(client)
        }
        None => {
            bot.observer().say("no relay ticket from the server: peer traffic will not be seen");
            None
        }
    };
    bot.join(args.mode, name)?;

    let mut peers = PeerLog { label: name.to_owned(), dump: args.dump.clone(), total: 0, since_summary: 0, last_summary: Instant::now() };
    let started = Instant::now();
    while args.stay.is_zero() || started.elapsed() < args.stay {
        bot.pump()?;
        if bot.game().is_none() {
            // A `+who` with no game: the host kicked this bot.
            bot.observer().say(&format!("removed from the game; {} peer datagrams received", peers.total));
            return Ok(());
        }
        if let Some(relay) = &relay {
            for datagram in relay.drain()? {
                peers.record(&datagram);
            }
        }
        peers.summarize();
    }
    bot.leave()?;
    bot.observer().say(&format!("left the game; {} peer datagrams received", peers.total));
    Ok(())
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("paradise-bot: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let mut password = String::new();
    if std::io::stdin().lock().read_line(&mut password).is_err() || password.trim_end_matches(['\r', '\n']).is_empty() {
        eprintln!("paradise-bot: give the password on the first line of standard input");
        return ExitCode::from(2);
    }
    let password = password.trim_end_matches(['\r', '\n']).to_owned();
    if let Some(dir) = &args.dump {
        if let Err(e) = fs::create_dir_all(dir) {
            eprintln!("paradise-bot: cannot create {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
    }
    let names: Vec<String> = if args.count == 1 {
        vec![args.name.clone()]
    } else {
        (1..=args.count).map(|i| format!("{}{i}", args.name)).collect()
    };
    let workers: Vec<_> = names
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let (args, password) = (args.clone(), password.clone());
            // Staggered, so joins arrive one at a time as with real players.
            thread::sleep(if index == 0 { Duration::ZERO } else { Duration::from_millis(500) });
            thread::spawn(move || {
                let result = run_bot(&args, &name, &password);
                if let Err(e) = &result {
                    eprintln!("[{name}] stopped: {e}");
                }
                result.is_ok()
            })
        })
        .collect();
    // Wait for every bot, not only up to the first that failed.
    let results: Vec<bool> = workers.into_iter().map(|worker| worker.join().unwrap_or(false)).collect();
    let all_ok = results.into_iter().all(|ok| ok);
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
