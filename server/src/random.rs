//! Random values from the operating system.
//!
//! Read from `/dev/urandom` (Linux, macOS, BSDs), which keeps the crate free of
//! `unsafe` and of a dependency for this one purpose. Code that needs random
//! bytes takes an [`Entropy`], so tests and fuzz targets can pass a fixed one.

use std::fs::File;
use std::io::{self, Read};

/// A source of random bytes.
pub trait Entropy {
    fn fill(&mut self, buffer: &mut [u8]) -> io::Result<()>;
}

/// Random bytes suitable for secrets, from the operating system.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsEntropy;

impl Entropy for OsEntropy {
    fn fill(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        File::open("/dev/urandom")?.read_exact(buffer)
    }
}

/// Repeats one byte. For tests and fuzzing only: not random.
#[derive(Clone, Copy, Debug)]
pub struct FixedEntropy(pub u8);

impl Entropy for FixedEntropy {
    fn fill(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        buffer.fill(self.0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Entropy, OsEntropy};

    #[test]
    fn two_draws_differ() {
        let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
        OsEntropy.fill(&mut a).unwrap();
        OsEntropy.fill(&mut b).unwrap();
        assert_ne!(a, b);
    }
}
