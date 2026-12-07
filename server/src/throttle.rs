//! Login rate limiting (docs/ONLINE-SECURITY.md, rule 6).
//!
//! Failures are counted per key; the server keys by account name and by
//! source address, so neither guessing one account from many addresses nor
//! many accounts from one address gets far. After `free_failures` failures a
//! key is locked out, for `base_lockout` doubling with each further failure up
//! to `max_lockout`. A success clears the key.

pub use crate::clock::{Clock, SystemClock};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct ThrottlePolicy {
    pub free_failures: u32,
    pub base_lockout: Duration,
    pub max_lockout: Duration,
    /// Most keys tracked; the stalest are dropped beyond it, so the table
    /// cannot grow without bound (rule 11).
    pub max_keys: usize,
}

impl Default for ThrottlePolicy {
    fn default() -> Self {
        Self {
            free_failures: 5,
            base_lockout: Duration::from_secs(1),
            max_lockout: Duration::from_secs(15 * 60),
            max_keys: 100_000,
        }
    }
}

struct Record {
    failures: u32,
    locked_until: Option<Instant>,
    last_seen: Instant,
}

pub struct LoginThrottle {
    policy: ThrottlePolicy,
    clock: Box<dyn Clock>,
    records: Mutex<HashMap<String, Record>>,
}

impl LoginThrottle {
    pub fn new(policy: ThrottlePolicy, clock: impl Clock + 'static) -> Self {
        Self { policy, clock: Box::new(clock), records: Mutex::new(HashMap::new()) }
    }

    /// True when none of `keys` is locked out now.
    pub fn allowed(&self, keys: &[&str]) -> bool {
        let now = self.clock.now();
        let records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        keys.iter().all(|key| {
            records.get(*key).and_then(|r| r.locked_until).is_none_or(|until| now >= until)
        })
    }

    pub fn record_failure(&self, keys: &[&str]) {
        let now = self.clock.now();
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        for key in keys {
            if !records.contains_key(*key) && records.len() >= self.policy.max_keys {
                if let Some(stalest) = records.iter().min_by_key(|(_, r)| r.last_seen).map(|(k, _)| k.clone()) {
                    records.remove(&stalest);
                }
            }
            let record =
                records.entry((*key).to_owned()).or_insert(Record { failures: 0, locked_until: None, last_seen: now });
            record.failures = record.failures.saturating_add(1);
            record.last_seen = now;
            if record.failures >= self.policy.free_failures {
                let doublings = (record.failures - self.policy.free_failures).min(20);
                let lockout = self.policy.base_lockout.saturating_mul(1 << doublings).min(self.policy.max_lockout);
                record.locked_until = Some(now + lockout);
            }
        }
    }

    pub fn record_success(&self, keys: &[&str]) {
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        for key in keys {
            records.remove(*key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[derive(Clone)]
    struct ManualClock(Arc<Mutex<Instant>>);

    impl ManualClock {
        fn advance(&self, by: Duration) {
            *self.0.lock().unwrap() += by;
        }
    }

    impl Clock for ManualClock {
        fn now(&self) -> Instant {
            *self.0.lock().unwrap()
        }
    }

    fn throttle() -> (LoginThrottle, ManualClock) {
        let clock = ManualClock(Arc::new(Mutex::new(Instant::now())));
        let policy = ThrottlePolicy { free_failures: 3, max_keys: 4, ..ThrottlePolicy::default() };
        (LoginThrottle::new(policy, clock.clone()), clock)
    }

    #[test]
    fn locks_out_after_free_failures_with_growing_lockout() {
        let (throttle, clock) = throttle();
        for _ in 0..2 {
            throttle.record_failure(&["racer"]);
            assert!(throttle.allowed(&["racer"]));
        }
        throttle.record_failure(&["racer"]);
        assert!(!throttle.allowed(&["racer"]));
        clock.advance(Duration::from_secs(1));
        assert!(throttle.allowed(&["racer"]));
        throttle.record_failure(&["racer"]);
        clock.advance(Duration::from_secs(1));
        assert!(!throttle.allowed(&["racer"]), "second lockout is 2 s");
        clock.advance(Duration::from_secs(1));
        assert!(throttle.allowed(&["racer"]));
    }

    #[test]
    fn any_locked_key_blocks_and_success_clears() {
        let (throttle, _) = throttle();
        for _ in 0..3 {
            throttle.record_failure(&["ip:1.2.3.4"]);
        }
        assert!(!throttle.allowed(&["racer", "ip:1.2.3.4"]));
        throttle.record_success(&["ip:1.2.3.4"]);
        assert!(throttle.allowed(&["racer", "ip:1.2.3.4"]));
    }

    #[test]
    fn lockout_is_capped_and_table_is_bounded() {
        let (throttle, clock) = throttle();
        for _ in 0..100 {
            throttle.record_failure(&["racer"]);
        }
        clock.advance(Duration::from_secs(15 * 60));
        assert!(throttle.allowed(&["racer"]));
        for i in 0..10 {
            throttle.record_failure(&[format!("key{i}").as_str()]);
        }
        assert!(throttle.records.lock().unwrap().len() <= 4);
    }
}
