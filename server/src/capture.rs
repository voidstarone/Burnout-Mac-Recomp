//! Protocol capture: accepts the game's connections and records every byte.
//!
//! Nothing is answered; the point is to see what the game sends first, so the
//! real protocol handlers can be written against recorded traffic.
//!
//! Limits (docs/ONLINE-SECURITY.md, rules 9 and 10): the caller chooses the
//! bind address (loopback by default), and connections, bytes per stream,
//! total bytes on disk and idle time are all capped. Over a limit the stream
//! is closed or the datagram dropped, never queued.

use crate::hexdump::hexdump;
use crate::limits::ConnectionLimiter;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Capture limits.
#[derive(Clone, Copy)]
pub struct Limits {
    pub max_connections: usize,
    pub max_stream_bytes: u64,
    pub max_total_bytes: u64,
    pub idle_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_connections: 16,
            max_stream_bytes: 16 << 20,
            max_total_bytes: 256 << 20,
            idle_timeout: Duration::from_secs(300),
        }
    }
}

/// Where captured traffic goes: the console and one raw file per stream.
pub struct CaptureLog {
    directory: PathBuf,
    console: Mutex<()>,
    next_id: AtomicU64,
    limits: Limits,
    total_bytes: AtomicU64,
    connections: Arc<ConnectionLimiter>,
}

impl CaptureLog {
    pub fn new(directory: &Path, limits: Limits) -> io::Result<Arc<Self>> {
        fs::create_dir_all(directory)?;
        Ok(Arc::new(Self {
            directory: directory.to_path_buf(),
            console: Mutex::new(()),
            next_id: AtomicU64::new(1),
            limits,
            total_bytes: AtomicU64::new(0),
            connections: ConnectionLimiter::new(limits.max_connections),
        }))
    }

    /// Reserves `bytes` of the total capture budget; false when it is spent.
    fn reserve(&self, bytes: u64) -> bool {
        self.total_bytes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|&total| total <= self.limits.max_total_bytes)
            })
            .is_ok()
    }

    fn stream_file(&self, label: &str) -> io::Result<(u64, File)> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let path = self.directory.join(format!("{stamp}-{id:03}-{label}.bin"));
        Ok((id, File::create(path)?))
    }

    fn print(&self, header: &str, data: &[u8]) {
        let _guard = self.console.lock().unwrap_or_else(|e| e.into_inner());
        println!("{header}");
        if !data.is_empty() {
            print!("{}", hexdump(data));
        }
    }
}

/// Listens on a TCP port and records each connection until the peer closes it.
pub fn spawn_tcp(log: Arc<CaptureLog>, bind: IpAddr, port: u16) -> io::Result<thread::JoinHandle<()>> {
    let listener = TcpListener::bind((bind, port))?;
    log.print(&format!("listening tcp/{bind}:{port}"), &[]);
    Ok(thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    let Some(slot) = log.connections.claim() else {
                        log.print(&format!("tcp/{port} connection refused: limit of {} open connections", log.limits.max_connections), &[]);
                        continue;
                    };
                    let log = Arc::clone(&log);
                    thread::spawn(move || {
                        record_tcp(&log, port, stream);
                        drop(slot);
                    });
                }
                Err(e) => log.print(&format!("tcp/{port} accept failed: {e}"), &[]),
            }
        }
    }))
}

fn record_tcp(log: &CaptureLog, port: u16, mut stream: TcpStream) {
    let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_else(|_| "?".into());
    let (id, mut file) = match log.stream_file(&format!("tcp{port}")) {
        Ok(f) => f,
        Err(e) => return log.print(&format!("tcp/{port} cannot create capture file: {e}"), &[]),
    };
    log.print(&format!("[{id}] tcp/{port} connection from {peer}"), &[]);
    if let Err(e) = stream.set_read_timeout(Some(log.limits.idle_timeout)) {
        return log.print(&format!("[{id}] tcp/{port} cannot set idle timeout: {e}"), &[]);
    }
    let mut buffer = [0u8; 65536];
    let mut stream_bytes = 0u64;
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break log.print(&format!("[{id}] tcp/{port} closed by {peer}"), &[]),
            Ok(n) => {
                stream_bytes += n as u64;
                if stream_bytes > log.limits.max_stream_bytes || !log.reserve(n as u64) {
                    break log.print(&format!("[{id}] tcp/{port} closed: capture size limit reached"), &[]);
                }
                let _ = file.write_all(&buffer[..n]);
                log.print(&format!("[{id}] tcp/{port} <- {peer} {n} bytes"), &buffer[..n]);
            }
            Err(e) => break log.print(&format!("[{id}] tcp/{port} read failed: {e}"), &[]),
        }
    }
}

/// Listens on a UDP port and records each datagram.
pub fn spawn_udp(log: Arc<CaptureLog>, bind: IpAddr, port: u16) -> io::Result<thread::JoinHandle<()>> {
    let socket = UdpSocket::bind((bind, port))?;
    let (id, mut file) = log.stream_file(&format!("udp{port}"))?;
    log.print(&format!("listening udp/{bind}:{port}"), &[]);
    Ok(thread::spawn(move || {
        let mut buffer = [0u8; 65536];
        loop {
            match socket.recv_from(&mut buffer) {
                Ok((n, from)) => {
                    let record = datagram_record(from, &buffer[..n]);
                    if !log.reserve(record.len() as u64) {
                        continue;
                    }
                    let _ = file.write_all(&record);
                    log.print(&format!("[{id}] udp/{port} <- {from} {n} bytes"), &buffer[..n]);
                }
                Err(e) => log.print(&format!("[{id}] udp/{port} receive failed: {e}"), &[]),
            }
        }
    }))
}

/// Datagram file record: sender as text, a length, then the payload, so
/// datagram boundaries survive in the capture file.
fn datagram_record(from: SocketAddr, payload: &[u8]) -> Vec<u8> {
    let mut record = format!("{from}\n").into_bytes();
    record.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    record.extend_from_slice(payload);
    record
}

#[cfg(test)]
mod tests {
    use super::{CaptureLog, Limits};

    fn log_with(limits: Limits) -> std::sync::Arc<CaptureLog> {
        let dir = std::env::temp_dir().join(format!("paradise-capture-test-{}", std::process::id()));
        CaptureLog::new(&dir, limits).expect("capture directory")
    }

    #[test]
    fn total_budget_is_never_exceeded() {
        let log = log_with(Limits { max_total_bytes: 100, ..Limits::default() });
        assert!(log.reserve(60));
        assert!(!log.reserve(41));
        assert!(log.reserve(40));
        assert!(!log.reserve(1));
    }
}
