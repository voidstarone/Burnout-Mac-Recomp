//! Shared caps on server resources (docs/ONLINE-SECURITY.md, rule 11).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Caps the number of connections open at once.
pub struct ConnectionLimiter {
    max: usize,
    open: AtomicUsize,
}

impl ConnectionLimiter {
    pub fn new(max: usize) -> Arc<Self> {
        Arc::new(Self { max, open: AtomicUsize::new(0) })
    }

    pub fn max(&self) -> usize {
        self.max
    }

    /// Claims a slot; `None` when all are taken. The slot is freed when dropped.
    pub fn claim(self: &Arc<Self>) -> Option<ConnectionSlot> {
        self.open
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |open| (open < self.max).then_some(open + 1))
            .ok()
            .map(|_| ConnectionSlot(Arc::clone(self)))
    }
}

/// One claimed connection; frees its slot when dropped.
pub struct ConnectionSlot(Arc<ConnectionLimiter>);

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::ConnectionLimiter;

    #[test]
    fn slots_are_capped_and_released() {
        let limiter = ConnectionLimiter::new(2);
        let first = limiter.claim().expect("slot 1");
        let _second = limiter.claim().expect("slot 2");
        assert!(limiter.claim().is_none());
        drop(first);
        assert!(limiter.claim().is_some());
    }
}
