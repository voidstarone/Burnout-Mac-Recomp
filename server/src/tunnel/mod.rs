//! The public transport: TLS 1.3 on one TCP port, carrying every TCP
//! connection the game makes to the server (docs/ONLINE-SECURITY.md, rules 1
//! and 3).
//!
//! The port's runtime connects the game's sockets for the server to a TLS
//! proxy on the player's machine (`macos/mac_tunnel.m`, the Android
//! `OnlineTunnel`), which opens one TLS connection here per game connection.
//! The first bytes inside TLS name the server port the game asked for:
//!
//! ```text
//! "PTN1"  port (u16, big-endian)
//! ```
//!
//! then the game's own bytes follow unchanged in both directions. The port
//! selects the service (redirector 21841, lobby 10901, QoS HTTP 17552, ...);
//! an unknown port or magic closes the connection.
//!
//! Certificates are read from PEM files and reread when the files change, so
//! a renewal (Let's Encrypt, certbot) needs no restart.

use crate::serving::{ListenerLimits, StreamService, TimedStream};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// Magic of the tunnel header, version 1.
pub const MAGIC: [u8; 4] = *b"PTN1";
pub const HEADER_LEN: usize = 6;
/// Time a client gets for the TLS handshake and the tunnel header together.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// How often the certificate files are checked for a renewal.
const RELOAD_CHECK_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
pub enum HeaderError {
    BadMagic,
}

impl fmt::Display for HeaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HeaderError::BadMagic => write!(f, "not a tunnel header"),
        }
    }
}

/// Parses the tunnel header: the server port the game connected to.
pub fn parse_header(header: &[u8; HEADER_LEN]) -> Result<u16, HeaderError> {
    if header[..4] != MAGIC {
        return Err(HeaderError::BadMagic);
    }
    Ok(u16::from_be_bytes([header[4], header[5]]))
}

/// The certificate chain and key, from PEM files, reloaded when either file's
/// modification time changes.
pub struct ReloadingCertificate {
    chain_path: PathBuf,
    key_path: PathBuf,
    state: Mutex<LoadedCertificate>,
}

struct LoadedCertificate {
    key: Arc<CertifiedKey>,
    stamps: (SystemTime, SystemTime),
    checked: Instant,
}

impl fmt::Debug for ReloadingCertificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReloadingCertificate").field("chain", &self.chain_path).field("key", &self.key_path).finish()
    }
}

fn modified(path: &Path) -> io::Result<SystemTime> {
    std::fs::metadata(path)?.modified()
}

fn load_certified_key(chain_path: &Path, key_path: &Path) -> Result<CertifiedKey, String> {
    let chain = CertificateDer::pem_file_iter(chain_path)
        .and_then(|certs| certs.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("{}: {e}", chain_path.display()))?;
    if chain.is_empty() {
        return Err(format!("{}: no certificate", chain_path.display()));
    }
    let key = PrivateKeyDer::from_pem_file(key_path).map_err(|e| format!("{}: {e}", key_path.display()))?;
    let signing_key =
        rustls::crypto::aws_lc_rs::sign::any_supported_type(&key).map_err(|e| format!("{}: {e}", key_path.display()))?;
    let certified = CertifiedKey::new(chain, signing_key);
    certified.keys_match().map_err(|e| format!("certificate and key do not match: {e}"))?;
    Ok(certified)
}

impl ReloadingCertificate {
    pub fn open(chain_path: PathBuf, key_path: PathBuf) -> Result<Self, String> {
        let stamps = (
            modified(&chain_path).map_err(|e| format!("{}: {e}", chain_path.display()))?,
            modified(&key_path).map_err(|e| format!("{}: {e}", key_path.display()))?,
        );
        let key = Arc::new(load_certified_key(&chain_path, &key_path)?);
        let state = Mutex::new(LoadedCertificate { key, stamps, checked: Instant::now() });
        Ok(Self { chain_path, key_path, state })
    }

    /// The current key, reloading it first when the files changed. A failed
    /// reload (a renewal caught half written) keeps the previous key.
    fn current(&self) -> Arc<CertifiedKey> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.checked.elapsed() >= RELOAD_CHECK_INTERVAL {
            state.checked = Instant::now();
            if let (Ok(chain), Ok(key)) = (modified(&self.chain_path), modified(&self.key_path)) {
                if (chain, key) != state.stamps {
                    match load_certified_key(&self.chain_path, &self.key_path) {
                        Ok(loaded) => {
                            state.key = Arc::new(loaded);
                            state.stamps = (chain, key);
                            eprintln!("[tunnel] certificate reloaded from {}", self.chain_path.display());
                        }
                        Err(e) => eprintln!("[tunnel] certificate reload failed, keeping the old one: {e}"),
                    }
                }
            }
        }
        Arc::clone(&state.key)
    }
}

impl ResolvesServerCert for ReloadingCertificate {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.current())
    }
}

/// TLS 1.3 only (the crate is built without TLS 1.2), no client certificates.
pub fn server_config(certificate: Arc<ReloadingCertificate>) -> Arc<ServerConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("ring supports TLS 1.3")
        .with_no_client_auth()
        .with_cert_resolver(certificate);
    Arc::new(config)
}

/// The services behind the tunnel, by the server port the game asked for.
#[derive(Default, Clone)]
pub struct TunnelRoutes {
    routes: HashMap<u16, Arc<dyn StreamService>>,
}

impl TunnelRoutes {
    pub fn add(&mut self, port: u16, service: Arc<dyn StreamService>) -> &mut Self {
        self.routes.insert(port, service);
        self
    }

    fn get(&self, port: u16) -> Option<&Arc<dyn StreamService>> {
        self.routes.get(&port)
    }
}

/// Completes the handshake, reads the header and hands the stream to the
/// service it names.
fn serve_connection(tcp: TcpStream, peer: SocketAddr, id: u64, config: Arc<ServerConfig>, routes: &TunnelRoutes) {
    let connection = match ServerConnection::new(config) {
        Ok(connection) => connection,
        Err(e) => {
            eprintln!("[tunnel {id}] {peer}: {e}");
            return;
        }
    };
    let mut stream = StreamOwned::new(connection, tcp);
    if let Err(e) = stream.set_timeouts(Some(HANDSHAKE_TIMEOUT), Some(HANDSHAKE_TIMEOUT)) {
        eprintln!("[tunnel {id}] {peer}: {e}");
        return;
    }
    let mut header = [0u8; HEADER_LEN];
    if let Err(e) = stream.read_exact(&mut header) {
        eprintln!("[tunnel {id}] {peer}: no tunnel header: {e}");
        return;
    }
    let port = match parse_header(&header) {
        Ok(port) => port,
        Err(e) => {
            eprintln!("[tunnel {id}] {peer}: {e}");
            return;
        }
    };
    let Some(service) = routes.get(port) else {
        eprintln!("[tunnel {id}] {peer}: no service on port {port}");
        return;
    };
    service.serve(&mut stream, peer, id);
    stream.conn.send_close_notify();
    let _ = stream.conn.complete_io(&mut stream.sock);
}

/// Accepts TLS connections on `listener` and serves each on its own thread.
pub fn spawn(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    routes: TunnelRoutes,
    limits: ListenerLimits,
) -> thread::JoinHandle<()> {
    let routes = Arc::new(routes);
    thread::spawn(move || {
        for (id, stream) in (1u64..).zip(listener.incoming()) {
            let tcp = match stream {
                Ok(tcp) => tcp,
                Err(e) => {
                    eprintln!("[tunnel] accept failed: {e}");
                    continue;
                }
            };
            let Ok(peer) = tcp.peer_addr() else { continue };
            let Some(slot) = limits.total.claim() else {
                eprintln!("[tunnel] connection from {peer} refused: limit of {} open connections", limits.total.max());
                continue;
            };
            let Some(address_slot) = limits.per_address.claim(peer.ip()) else {
                eprintln!("[tunnel] connection from {peer} refused: limit per address");
                continue;
            };
            let config = Arc::clone(&config);
            let routes = Arc::clone(&routes);
            thread::spawn(move || {
                serve_connection(tcp, peer, id, config, &routes);
                drop((slot, address_slot));
            });
        }
    })
}

#[cfg(test)]
mod tests;
