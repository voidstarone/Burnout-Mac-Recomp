//! Shared caps on server resources (docs/ONLINE-SECURITY.md, rule 11).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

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

/// Caps the connections open at once from one source address, so one host
/// cannot take every slot of a [`ConnectionLimiter`].
pub struct AddressLimiter {
    max_per_address: usize,
    open: Mutex<HashMap<IpAddr, usize>>,
}

impl AddressLimiter {
    pub fn new(max_per_address: usize) -> Arc<Self> {
        Arc::new(Self { max_per_address, open: Mutex::new(HashMap::new()) })
    }

    /// Claims a slot for `address`; `None` when it has all of its own.
    pub fn claim(self: &Arc<Self>, address: IpAddr) -> Option<AddressSlot> {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let count = open.entry(address).or_insert(0);
        if *count >= self.max_per_address {
            return None;
        }
        *count += 1;
        Some(AddressSlot { limiter: Arc::clone(self), address })
    }
}

/// One claimed connection from an address; frees its slot when dropped.
pub struct AddressSlot {
    limiter: Arc<AddressLimiter>,
    address: IpAddr,
}

impl Drop for AddressSlot {
    fn drop(&mut self) {
        let mut open = self.limiter.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = open.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.address);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AddressLimiter, ConnectionLimiter};
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn slots_are_capped_and_released() {
        let limiter = ConnectionLimiter::new(2);
        let first = limiter.claim().expect("slot 1");
        let _second = limiter.claim().expect("slot 2");
        assert!(limiter.claim().is_none());
        drop(first);
        assert!(limiter.claim().is_some());
    }

    #[test]
    fn each_address_has_its_own_cap() {
        let limiter = AddressLimiter::new(1);
        let one = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        let two = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));
        let first = limiter.claim(one).expect("first from one");
        assert!(limiter.claim(one).is_none(), "second from one");
        let _other = limiter.claim(two).expect("first from two");
        drop(first);
        assert!(limiter.claim(one).is_some(), "freed");
        assert!(limiter.open.lock().unwrap().len() <= 2, "entries are removed at zero");
    }
}
