//! Caps on new accounts (docs/ONLINE-SECURITY.md, rule 11): anyone can sign
//! up from the game, so a host could otherwise create accounts until the
//! account file reaches its size limit.
//!
//! Counted in a sliding window, per source address and over all addresses.

use crate::clock::Clock;
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct SignupPolicy {
    pub window: Duration,
    /// New accounts one address may create per window.
    pub per_address: usize,
    /// New accounts per window over all addresses.
    pub total: usize,
}

impl Default for SignupPolicy {
    fn default() -> Self {
        Self { window: Duration::from_secs(24 * 60 * 60), per_address: 3, total: 1000 }
    }
}

#[derive(Default)]
struct Counts {
    total: VecDeque<Instant>,
    per_address: HashMap<IpAddr, VecDeque<Instant>>,
}

pub struct SignupLimit {
    policy: SignupPolicy,
    clock: Box<dyn Clock>,
    counts: Mutex<Counts>,
}

fn expire(times: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while times.front().is_some_and(|&t| now.duration_since(t) >= window) {
        times.pop_front();
    }
}

impl SignupLimit {
    pub fn new(policy: SignupPolicy, clock: impl Clock + 'static) -> Self {
        Self { policy, clock: Box::new(clock), counts: Mutex::default() }
    }

    /// Whether `address` may create an account now.
    pub fn allows(&self, address: IpAddr) -> bool {
        let now = self.clock.now();
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        let window = self.policy.window;
        expire(&mut counts.total, now, window);
        counts.per_address.retain(|_, times| {
            expire(times, now, window);
            !times.is_empty()
        });
        counts.total.len() < self.policy.total
            && counts.per_address.get(&address).map_or(0, VecDeque::len) < self.policy.per_address
    }

    /// Counts an account `address` created.
    pub fn record(&self, address: IpAddr) {
        let now = self.clock.now();
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        counts.total.push_back(now);
        counts.per_address.entry(address).or_default().push_back(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::Arc;

    #[derive(Clone)]
    struct TestClock(Arc<Mutex<Instant>>);

    impl Clock for TestClock {
        fn now(&self) -> Instant {
            *self.0.lock().unwrap()
        }
    }

    fn address(last: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(192, 0, 2, last))
    }

    #[test]
    fn caps_per_address_and_in_total_within_the_window() {
        let clock = TestClock(Arc::new(Mutex::new(Instant::now())));
        let policy = SignupPolicy { window: Duration::from_secs(60), per_address: 2, total: 3 };
        let limit = SignupLimit::new(policy, clock.clone());
        for _ in 0..2 {
            assert!(limit.allows(address(1)));
            limit.record(address(1));
        }
        assert!(!limit.allows(address(1)), "per address");
        assert!(limit.allows(address(2)));
        limit.record(address(2));
        assert!(!limit.allows(address(3)), "in total");
        *clock.0.lock().unwrap() += Duration::from_secs(60);
        assert!(limit.allows(address(1)), "window passed");
        assert!(limit.counts.lock().unwrap().per_address.is_empty(), "old entries dropped");
    }
}
