//! A budget of changes per signed-in player.
//!
//! Every friends-list change, push subscription and setting rewrites a whole
//! file with `fsync`, under a lock the lobby shares. A player who scripts
//! thousands of them would wear out the server's SD card and stall everyone
//! else's friends lists, and could flood another player's game with list
//! refreshes. Each player gets [`ActionLimit::burst`] changes, refilled at a
//! steady rate.

use crate::accounts::UserId;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Players kept track of before idle ones (with a full budget) are dropped.
const MAX_TRACKED: usize = 4096;

/// A token bucket per player.
pub struct ActionLimit {
    burst: u32,
    refill_every: Duration,
    buckets: Mutex<HashMap<UserId, Bucket>>,
}

#[derive(Clone, Copy)]
struct Bucket {
    tokens: u32,
    /// When the next token is due.
    refilled: Instant,
}

impl ActionLimit {
    /// `burst` changes at once, then one more every `refill_every`.
    pub fn new(burst: u32, refill_every: Duration) -> Self {
        Self {
            burst: burst.max(1),
            refill_every: refill_every.max(Duration::from_millis(1)),
            buckets: Mutex::default(),
        }
    }

    /// The website's default: 30 changes at once, then one every 10 seconds.
    pub fn for_website() -> Self {
        Self::new(30, Duration::from_secs(10))
    }

    /// Takes one change from `user`'s budget; false when it is spent.
    pub fn take(&self, user: UserId, now: Instant) -> bool {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if buckets.len() >= MAX_TRACKED && !buckets.contains_key(&user) {
            buckets.retain(|_, bucket| self.refreshed(*bucket, now).tokens < self.burst);
        }
        let bucket = buckets.entry(user).or_insert(Bucket { tokens: self.burst, refilled: now });
        *bucket = self.refreshed(*bucket, now);
        if bucket.tokens == 0 {
            return false;
        }
        bucket.tokens -= 1;
        true
    }

    fn refreshed(&self, bucket: Bucket, now: Instant) -> Bucket {
        if bucket.tokens >= self.burst {
            return Bucket { tokens: self.burst, refilled: now };
        }
        let elapsed = now.saturating_duration_since(bucket.refilled);
        let earned = (elapsed.as_nanos() / self.refill_every.as_nanos()).min(u128::from(self.burst)) as u32;
        if earned == 0 {
            return bucket;
        }
        let tokens = (bucket.tokens + earned).min(self.burst);
        Bucket {
            tokens,
            refilled: if tokens == self.burst { now } else { bucket.refilled + self.refill_every * earned },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_budget_runs_out_and_refills() {
        let limit = ActionLimit::new(3, Duration::from_secs(10));
        let start = Instant::now();
        let (alpha, bravo) = (UserId::FIRST, UserId::new(2).unwrap());
        assert!((0..3).all(|_| limit.take(alpha, start)));
        assert!(!limit.take(alpha, start));
        assert!(limit.take(bravo, start), "budgets are per player");
        assert!(!limit.take(alpha, start + Duration::from_secs(9)));
        assert!(limit.take(alpha, start + Duration::from_secs(10)));
        assert!(!limit.take(alpha, start + Duration::from_secs(11)));
        assert!((0..3).all(|_| limit.take(alpha, start + Duration::from_secs(1000))), "never more than the burst");
        assert!(!limit.take(alpha, start + Duration::from_secs(1000)));
    }
}
