//! Tunnel tests over real TLS on loopback. The certificate (`test-cert.pem`,
//! for `localhost`, signed by `test-ca.pem`) and its key exist only for
//! these tests.

use super::*;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;

fn data(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/tunnel").join(name)
}

/// Echoes one line back, prefixed with the port it was routed for.
struct Echo(u16);

impl StreamService for Echo {
    fn serve(&self, stream: &mut dyn TimedStream, _peer: SocketAddr, _id: u64) {
        let mut buffer = [0u8; 64];
        let Ok(n) = stream.read(&mut buffer) else { return };
        let mut reply = format!("{}:", self.0).into_bytes();
        reply.extend_from_slice(&buffer[..n]);
        let _ = stream.write_all(&reply);
        let _ = stream.flush();
    }
}

fn start_tunnel() -> SocketAddr {
    let certificate = ReloadingCertificate::open(data("test-cert.pem"), data("test-key.pem")).expect("test certificate");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
    let address = listener.local_addr().expect("address");
    let mut routes = TunnelRoutes::default();
    routes.add(10901, Arc::new(Echo(10901))).add(21841, Arc::new(Echo(21841)));
    spawn(listener, server_config(Arc::new(certificate)), routes, ListenerLimits::new(8, 4));
    address
}

fn client_config() -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_file_iter(data("test-ca.pem")).expect("CA file") {
        roots.add(certificate.expect("CA certificate")).expect("CA accepted");
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

fn connect(address: SocketAddr) -> StreamOwned<ClientConnection, TcpStream> {
    let tcp = TcpStream::connect(address).expect("connect");
    tcp.set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
    let name = ServerName::try_from("localhost").expect("name");
    StreamOwned::new(ClientConnection::new(client_config(), name).expect("client"), tcp)
}

/// Sends `bytes` and reads until the server closes.
fn exchange(address: SocketAddr, bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut stream = connect(address);
    stream.write_all(bytes)?;
    stream.flush()?;
    let mut reply = Vec::new();
    match stream.read_to_end(&mut reply) {
        Ok(_) => Ok(reply),
        // A close without close_notify still ends the exchange.
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(reply),
        Err(e) => Err(e),
    }
}

#[test]
fn header_names_the_port() {
    assert_eq!(parse_header(b"PTN1\x2a\x95"), Ok(10901));
    assert_eq!(parse_header(b"PTN2\x2a\x95"), Err(HeaderError::BadMagic));
}

#[test]
fn routes_by_header_port() {
    let address = start_tunnel();
    assert_eq!(exchange(address, b"PTN1\x2a\x95hello").expect("lobby"), b"10901:hello");
    assert_eq!(exchange(address, b"PTN1\x55\x51hi").expect("redirector"), b"21841:hi");
}

#[test]
fn unknown_port_or_magic_is_closed() {
    let address = start_tunnel();
    assert_eq!(exchange(address, b"PTN1\x00\x50data").expect("unknown port"), b"");
    assert_eq!(exchange(address, b"GET / HTTP/1.1\r\n\r\n").expect("bad magic"), b"");
}

#[test]
fn certificate_for_another_name_is_refused() {
    let address = start_tunnel();
    let tcp = TcpStream::connect(address).expect("connect");
    let name = ServerName::try_from("burnout.example").expect("name");
    let mut stream = StreamOwned::new(ClientConnection::new(client_config(), name).expect("client"), tcp);
    assert!(stream.write_all(b"PTN1\x2a\x95").and_then(|_| stream.flush()).is_err());
}

#[test]
fn mismatched_key_is_refused() {
    let error = ReloadingCertificate::open(data("test-ca.pem"), data("test-key.pem")).expect_err("CA with leaf key");
    assert!(error.contains("do not match"), "{error}");
}
