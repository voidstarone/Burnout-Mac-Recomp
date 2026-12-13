//! Who may try a password, for the game and the website alike (rule 6).
//!
//! Three counts, each with its own lockout:
//!
//! - per address: one address guessing at many accounts;
//! - per account and address: one address guessing at one account;
//! - per account, with a much larger allowance: many addresses guessing at
//!   one account.
//!
//! The per-account count is what an attacker could use to keep a player
//! out, so it is high, and it never locks out an address the player
//! recently logged in from: a stranger can lock their own addresses out,
//! not the player at home.

use crate::accounts::{AccountName, AccountStore};
use crate::clock::Clock;
use crate::throttle::{LoginThrottle, ThrottlePolicy};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a good login vouches for its address.
const TRUST_TIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Remembered (account, address) pairs; the oldest go first.
const MAX_TRUSTED: usize = 20_000;

/// The allowance for many addresses guessing at one account.
pub fn account_policy() -> ThrottlePolicy {
    ThrottlePolicy { free_failures: 30, base_lockout: Duration::from_secs(60), ..ThrottlePolicy::default() }
}

pub struct LoginGuard {
    /// Addresses, and account-address pairs.
    nearby: LoginThrottle,
    /// Accounts, from anywhere.
    accounts: LoginThrottle,
    trusted: Mutex<HashMap<(String, IpAddr), Instant>>,
    clock: Box<dyn Clock>,
}

impl LoginGuard {
    pub fn new(nearby: ThrottlePolicy, accounts: ThrottlePolicy, clock: impl Clock + Clone + 'static) -> Self {
        Self {
            nearby: LoginThrottle::new(nearby, clock.clone()),
            accounts: LoginThrottle::new(accounts, clock.clone()),
            trusted: Mutex::default(),
            clock: Box::new(clock),
        }
    }

    /// The server's policy.
    pub fn standard(clock: impl Clock + Clone + 'static) -> Self {
        Self::new(ThrottlePolicy::default(), account_policy(), clock)
    }

    /// Whether `peer` may try a password for `name` now.
    pub fn allowed(&self, name: &AccountName, peer: IpAddr) -> bool {
        let (account, pair, address) = keys(name, peer);
        self.nearby.allowed(&[&pair, &address]) && (self.trusts(&account, peer) || self.accounts.allowed(&[&account]))
    }

    pub fn failed(&self, name: &AccountName, peer: IpAddr) {
        let (account, pair, address) = keys(name, peer);
        self.nearby.record_failure(&[&pair, &address]);
        self.accounts.record_failure(&[&account]);
    }

    /// Clears the account's counts (not the address's: one good login must
    /// not hide guessing at other accounts) and trusts the address.
    pub fn succeeded(&self, name: &AccountName, peer: IpAddr) {
        let (account, pair, _) = keys(name, peer);
        self.nearby.record_success(&[&pair]);
        self.accounts.record_success(&[&account]);
        let now = self.clock.now();
        let mut trusted = self.trusted.lock().unwrap_or_else(|e| e.into_inner());
        if trusted.len() >= MAX_TRUSTED {
            trusted.retain(|_, since| now.saturating_duration_since(*since) < TRUST_TIME);
            if trusted.len() >= MAX_TRUSTED {
                if let Some(oldest) = trusted.iter().min_by_key(|(_, since)| **since).map(|(key, _)| key.clone()) {
                    trusted.remove(&oldest);
                }
            }
        }
        trusted.insert((account, peer), now);
    }

    /// For attempts with no account name: bad names, tokens.
    pub fn address_allowed(&self, peer: IpAddr) -> bool {
        self.nearby.allowed(&[&address_key(peer)])
    }

    pub fn address_failed(&self, peer: IpAddr) {
        self.nearby.record_failure(&[&address_key(peer)]);
    }

    fn trusts(&self, account: &str, peer: IpAddr) -> bool {
        let trusted = self.trusted.lock().unwrap_or_else(|e| e.into_inner());
        trusted
            .get(&(account.to_owned(), peer))
            .is_some_and(|since| self.clock.now().saturating_duration_since(*since) < TRUST_TIME)
    }
}

/// The typed name for a log line: only when it is an account's. People
/// type their password into the name field, and that must not be logged.
pub fn loggable_name<'a>(accounts: &dyn AccountStore, name: &'a AccountName) -> &'a str {
    if accounts.find_by_name(name).is_some() {
        name.as_str()
    } else {
        "(no such account)"
    }
}

fn address_key(peer: IpAddr) -> String {
    format!("addr:{peer}")
}

fn keys(name: &AccountName, peer: IpAddr) -> (String, String, String) {
    let account = format!("acct:{}", name.as_str().to_ascii_lowercase());
    let pair = format!("pair:{peer}:{account}");
    (account, pair, address_key(peer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::Arc;

    #[derive(Clone)]
    struct ManualClock(Arc<Mutex<Instant>>);

    impl Clock for ManualClock {
        fn now(&self) -> Instant {
            *self.0.lock().unwrap()
        }
    }

    fn address(last: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(203, 0, 113, last))
    }

    fn guard() -> (LoginGuard, ManualClock) {
        let clock = ManualClock(Arc::new(Mutex::new(Instant::now())));
        let nearby = ThrottlePolicy { free_failures: 3, ..ThrottlePolicy::default() };
        let accounts = ThrottlePolicy { free_failures: 6, ..ThrottlePolicy::default() };
        (LoginGuard::new(nearby, accounts, clock.clone()), clock)
    }

    #[test]
    fn one_address_cannot_lock_a_player_out() {
        let (guard, _) = guard();
        let name = AccountName::parse(b"Alpha").unwrap();
        // As the game and the site do: only allowed attempts can fail.
        for _ in 0..100 {
            if guard.allowed(&name, address(1)) {
                guard.failed(&name, address(1));
            }
        }
        assert!(!guard.allowed(&name, address(1)), "the guesser is locked out");
        assert!(guard.allowed(&name, address(2)), "the player's own address is not");
    }

    #[test]
    fn many_addresses_lock_the_account_except_where_the_player_logged_in() {
        let (guard, _) = guard();
        let name = AccountName::parse(b"Alpha").unwrap();
        guard.succeeded(&name, address(100));
        for guesser in 1..=6 {
            guard.failed(&name, address(guesser));
        }
        assert!(!guard.allowed(&name, address(50)), "a fresh address waits");
        assert!(guard.allowed(&name, address(100)), "the player's known address does not");
        let other = AccountName::parse(b"Bravo").unwrap();
        assert!(guard.allowed(&other, address(50)), "other accounts are unaffected");
    }

    #[test]
    fn trust_expires_and_address_guessing_still_counts() {
        let (guard, clock) = guard();
        let name = AccountName::parse(b"Alpha").unwrap();
        guard.succeeded(&name, address(100));
        *clock.0.lock().unwrap() += TRUST_TIME;
        for guesser in 1..=6 {
            guard.failed(&name, address(guesser));
        }
        assert!(!guard.allowed(&name, address(100)), "trust ran out");
        for _ in 0..3 {
            guard.address_failed(address(7));
        }
        assert!(!guard.address_allowed(address(7)));
        assert!(
            !guard.allowed(&AccountName::parse(b"Bravo").unwrap(), address(7)),
            "a guessing address is locked for all"
        );
    }
}
