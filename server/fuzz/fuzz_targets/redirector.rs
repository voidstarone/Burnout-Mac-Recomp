//! A whole redirector connection over an arbitrary byte stream: it must end
//! without panicking, and reply at most once.
#![no_main]

use libfuzzer_sys::fuzz_target;
use paradise_server::lobby::connection::{serve, ConnectionLimits, Direction};
use paradise_server::lobby::fields::FieldLimits;
use paradise_server::lobby::redirector::{LobbyTarget, Redirector};
use paradise_server::random::FixedEntropy;
use std::io::{self, Cursor, Read, Write};
use std::net::Ipv4Addr;

struct Stream {
    input: Cursor<Vec<u8>>,
    output: Vec<u8>,
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.input.read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.output.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fuzz_target!(|data: &[u8]| {
    let target = LobbyTarget { address: Ipv4Addr::LOCALHOST, port: 10901 };
    let mut redirector = Redirector::new(target, FixedEntropy(2), FieldLimits::default());
    let mut stream = Stream { input: Cursor::new(data.to_vec()), output: Vec::new() };
    let mut replies = 0;
    serve(&mut stream, &mut redirector, &ConnectionLimits::default(), &mut |direction, _| {
        replies += usize::from(direction == Direction::Out);
    });
    assert!(replies <= 1);
});
