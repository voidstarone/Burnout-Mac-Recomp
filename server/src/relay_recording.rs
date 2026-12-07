//! Opt-in recording of the game traffic the relay forwards, for working out
//! the game's peer protocol (`serve --relay-dump DIR`). Development only: it
//! writes player traffic to disk, so it is off unless asked for, and stops
//! after [`MAX_FILES`] datagrams so it cannot fill the disk.

use std::fs;
use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;

/// Most datagrams written by one recording.
pub const MAX_FILES: u64 = 50_000;

/// Writes each forwarded payload as `DIR/<n>-<from>-to-<to>.bin`, numbered
/// in forwarding order; the addresses are the players' virtual addresses.
pub struct RelayRecording {
    dir: PathBuf,
    written: u64,
}

impl RelayRecording {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self { dir, written: 0 })
    }

    /// Records one payload; returns `false` once the limit is reached.
    pub fn record(&mut self, from: Ipv4Addr, to: Ipv4Addr, payload: &[u8]) -> io::Result<bool> {
        if self.written >= MAX_FILES {
            return Ok(false);
        }
        self.written += 1;
        fs::write(self.dir.join(format!("{:06}-{from}-to-{to}.bin", self.written)), payload)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_files_in_order_with_both_addresses() {
        let dir = std::env::temp_dir().join(format!("relay-recording-test-{}", std::process::id()));
        let mut recording = RelayRecording::new(dir.clone()).unwrap();
        let (a, b) = (Ipv4Addr::new(100, 64, 0, 1), Ipv4Addr::new(100, 64, 0, 2));
        assert!(recording.record(a, b, b"one").unwrap());
        assert!(recording.record(b, a, b"two").unwrap());
        assert_eq!(fs::read(dir.join("000001-100.64.0.1-to-100.64.0.2.bin")).unwrap(), b"one");
        assert_eq!(fs::read(dir.join("000002-100.64.0.2-to-100.64.0.1.bin")).unwrap(), b"two");
        fs::remove_dir_all(dir).unwrap();
    }
}
