//! "Remember me" login tokens (docs/ONLINE-SECURITY.md, rule 7).
//!
//! The game keeps the `TOKEN` of the `auth` reply in
//! `Save\AutoLogin.BurnoutParadiseSave` when the player ticks "remember me",
//! and at the next start signs in with `auth TOKEN=` instead of a name and
//! password (request built at 0x007FF090).
//!
//! A token is 32 random bytes, sent as 64 lowercase hex digits. Only its
//! BLAKE2s-256 hash is stored. A token signs in once ([`LoginTokenStore::redeem`]
//! removes it), lives [`TOKEN_LIFETIME_SECS`], and an account keeps at most
//! [`MAX_TOKENS_PER_ACCOUNT`]: issuing another drops the oldest.
//! [`LoginTokenStore::owner`] reads a token without using it up, for the
//! companion sign-in of split screen (crate::accounts, companion accounts).
//!
//! The same store, with its own file, lifetime and cap
//! ([`MemoryLoginTokens::with_limits`]), keeps the website's sessions
//! (crate::web): a session cookie is a login token that is checked with
//! [`LoginTokenStore::owner`] on every request and ended with
//! [`LoginTokenStore::redeem`] at log-out.
//!
//! The store can be backed by a file, one token per line: hash (hex), user ID
//! and expiry (Unix seconds), separated by spaces. It is rewritten whole
//! (temporary file, then rename) after every change, readable by its owner
//! only; expired lines are dropped when it is opened.

use crate::accounts::UserId;
use crate::random::Entropy;
use blake2::{Blake2s256, Digest};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How long a token signs in: 30 days.
pub const TOKEN_LIFETIME_SECS: u64 = 30 * 24 * 60 * 60;
/// Tokens kept per account; the oldest is dropped beyond this.
pub const MAX_TOKENS_PER_ACCOUNT: usize = 4;
const TOKEN_LEN: usize = 32;
/// Largest token file read at startup.
const MAX_FILE_LEN: u64 = 16 * 1024 * 1024;

/// A login token. Its value is a secret: `Debug` does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct LoginToken([u8; TOKEN_LEN]);

impl LoginToken {
    /// Length of the hex form the game saves and sends.
    pub const TEXT_LEN: usize = TOKEN_LEN * 2;

    /// Parses the 64 hex digits the game sends back.
    pub fn parse(text: &[u8]) -> Option<Self> {
        if text.len() != Self::TEXT_LEN {
            return None;
        }
        let mut bytes = [0u8; TOKEN_LEN];
        for (byte, [high, low]) in bytes.iter_mut().zip(text.as_chunks::<2>().0) {
            *byte = (hex_digit(*high)? << 4) | hex_digit(*low)?;
        }
        Some(Self(bytes))
    }

    /// The form sent to the game.
    pub fn to_hex(&self) -> String {
        hex(&self.0)
    }

    fn hash(&self) -> TokenHash {
        TokenHash(Blake2s256::digest(self.0).into())
    }
}

impl fmt::Debug for LoginToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LoginToken(..)")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct TokenHash([u8; 32]);

#[derive(Clone, Copy)]
struct Entry {
    user: UserId,
    expires: u64,
}

#[derive(Debug)]
pub struct TokenError(String);

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "login token store error: {}", self.0)
    }
}

impl std::error::Error for TokenError {}

/// Where login tokens live. Shared by every connection. `now` is Unix seconds.
pub trait LoginTokenStore: Send + Sync {
    /// A new token for `user`.
    fn issue(&self, user: UserId, now: u64) -> Result<LoginToken, TokenError>;
    /// The token's account if it is known and not expired. The token is used
    /// up either way.
    fn redeem(&self, token: &LoginToken, now: u64) -> Option<UserId>;
    /// The token's account if it is known and not expired, leaving the token
    /// in place: a companion sign-in proves the owner without taking the
    /// owner's own next sign-in away (docs/SPLIT-SCREEN.md).
    fn owner(&self, token: &LoginToken, now: u64) -> Option<UserId>;
    /// Ends every token of `user` (after a password change).
    fn revoke_user(&self, user: UserId) -> Result<(), TokenError>;
}

/// Tokens kept in memory, and saved to a file when opened with [`open`].
///
/// [`open`]: MemoryLoginTokens::open
pub struct MemoryLoginTokens<E: Entropy + Send> {
    tokens: Mutex<HashMap<TokenHash, Entry>>,
    file: Option<PathBuf>,
    entropy: Mutex<E>,
    lifetime_secs: u64,
    max_per_account: usize,
}

impl<E: Entropy + Send> MemoryLoginTokens<E> {
    pub fn new(entropy: E) -> Self {
        Self {
            tokens: Mutex::new(HashMap::new()),
            file: None,
            entropy: Mutex::new(entropy),
            lifetime_secs: TOKEN_LIFETIME_SECS,
            max_per_account: MAX_TOKENS_PER_ACCOUNT,
        }
    }

    /// The same store with another token lifetime and cap per account
    /// (at least one token).
    pub fn with_limits(mut self, lifetime_secs: u64, max_per_account: usize) -> Self {
        self.lifetime_secs = lifetime_secs;
        self.max_per_account = max_per_account.max(1);
        self
    }

    /// A store saved to `path`, loaded from it if it exists, without the
    /// tokens expired at `now`. A malformed line is an error.
    pub fn open(entropy: E, path: &Path, now: u64) -> Result<Self, TokenError> {
        let mut tokens = match fs::metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => HashMap::new(),
            Err(e) => return Err(file_error(path, e)),
            Ok(meta) if meta.len() > MAX_FILE_LEN => {
                return Err(TokenError(format!("{} is larger than {MAX_FILE_LEN} bytes", path.display())))
            }
            Ok(_) => parse_file(&fs::read_to_string(path).map_err(|e| file_error(path, e))?)
                .map_err(|reason| TokenError(format!("{}: {reason}", path.display())))?,
        };
        tokens.retain(|_, entry| entry.expires > now);
        let mut store = Self::new(entropy);
        store.tokens = Mutex::new(tokens);
        store.file = Some(path.to_owned());
        Ok(store)
    }

    pub fn len(&self) -> usize {
        self.tokens.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn save(&self, tokens: &HashMap<TokenHash, Entry>) -> Result<(), TokenError> {
        match &self.file {
            Some(path) => save_file(path, tokens),
            None => Ok(()),
        }
    }
}

impl<E: Entropy + Send> LoginTokenStore for MemoryLoginTokens<E> {
    fn issue(&self, user: UserId, now: u64) -> Result<LoginToken, TokenError> {
        let mut bytes = [0u8; TOKEN_LEN];
        self.entropy.lock().unwrap_or_else(|e| e.into_inner()).fill(&mut bytes).map_err(|e| TokenError(e.to_string()))?;
        let token = LoginToken(bytes);
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        tokens.retain(|_, entry| entry.expires > now);
        let mut own: Vec<(TokenHash, u64)> =
            tokens.iter().filter(|(_, entry)| entry.user == user).map(|(hash, entry)| (*hash, entry.expires)).collect();
        if own.len() >= self.max_per_account {
            own.sort_by_key(|(_, expires)| *expires);
            for (hash, _) in &own[..=own.len() - self.max_per_account] {
                tokens.remove(hash);
            }
        }
        tokens.insert(token.hash(), Entry { user, expires: now.saturating_add(self.lifetime_secs) });
        self.save(&tokens)?;
        Ok(token)
    }

    fn redeem(&self, token: &LoginToken, now: u64) -> Option<UserId> {
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        let entry = tokens.remove(&token.hash())?;
        if let Err(e) = self.save(&tokens) {
            // The token is gone from memory either way; it must not sign in twice.
            eprintln!("{e}");
        }
        (entry.expires > now).then_some(entry.user)
    }

    fn owner(&self, token: &LoginToken, now: u64) -> Option<UserId> {
        let tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        tokens.get(&token.hash()).filter(|entry| entry.expires > now).map(|entry| entry.user)
    }

    fn revoke_user(&self, user: UserId) -> Result<(), TokenError> {
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        let before = tokens.len();
        tokens.retain(|_, entry| entry.user != user);
        if tokens.len() != before {
            self.save(&tokens)?;
        }
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn file_error(path: &Path, e: io::Error) -> TokenError {
    TokenError(format!("{}: {e}", path.display()))
}

fn parse_file(text: &str) -> Result<HashMap<TokenHash, Entry>, String> {
    let mut tokens = HashMap::new();
    for (number, line) in (1..).zip(text.lines()) {
        let mut parts = line.split(' ');
        let (Some(hash), Some(user), Some(expires), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            return Err(format!("line {number}: expected hash, user ID and expiry"));
        };
        let hash = LoginToken::parse(hash.as_bytes()).ok_or_else(|| format!("line {number}: bad hash"))?;
        let user = user.parse().ok().and_then(UserId::new).ok_or_else(|| format!("line {number}: bad user ID"))?;
        let expires = expires.parse().map_err(|_| format!("line {number}: bad expiry"))?;
        if tokens.insert(TokenHash(hash.0), Entry { user, expires }).is_some() {
            return Err(format!("line {number}: duplicate token"));
        }
    }
    Ok(tokens)
}

fn save_file(path: &Path, tokens: &HashMap<TokenHash, Entry>) -> Result<(), TokenError> {
    let mut lines: Vec<String> =
        tokens.iter().map(|(hash, entry)| format!("{} {} {}\n", hex(&hash.0), entry.user, entry.expires)).collect();
    lines.sort();
    crate::private_file::write_private(path, lines.concat().as_bytes()).map_err(|e| file_error(path, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::Entropy;

    /// Different bytes on every draw.
    struct Counter(u8);

    impl Entropy for Counter {
        fn fill(&mut self, buffer: &mut [u8]) -> io::Result<()> {
            self.0 = self.0.wrapping_add(1);
            buffer.fill(self.0);
            Ok(())
        }
    }

    fn user(id: u32) -> UserId {
        UserId::new(id).unwrap()
    }

    #[test]
    fn hex_round_trip_and_bad_input() {
        let token = LoginToken([0xab; TOKEN_LEN]);
        assert_eq!(token.to_hex().len(), 64);
        assert_eq!(LoginToken::parse(token.to_hex().as_bytes()), Some(token.clone()));
        assert_eq!(LoginToken::parse(token.to_hex().to_uppercase().as_bytes()), Some(token));
        assert_eq!(LoginToken::parse(b"abc"), None);
        assert_eq!(LoginToken::parse(&[b'g'; 64]), None);
        assert_eq!(format!("{:?}", LoginToken([1; TOKEN_LEN])), "LoginToken(..)");
    }

    #[test]
    fn a_token_signs_in_once() {
        let store = MemoryLoginTokens::new(Counter(0));
        let token = store.issue(user(1), 100).unwrap();
        assert_eq!(store.redeem(&token, 101), Some(user(1)));
        assert_eq!(store.redeem(&token, 102), None);
        assert_eq!(store.redeem(&LoginToken([0x77; TOKEN_LEN]), 102), None);
    }

    #[test]
    fn owner_leaves_the_token_in_place() {
        let store = MemoryLoginTokens::new(Counter(0));
        let token = store.issue(user(1), 100).unwrap();
        assert_eq!(store.owner(&token, 101), Some(user(1)));
        assert_eq!(store.owner(&token, 101), Some(user(1)));
        assert_eq!(store.owner(&token, 100 + TOKEN_LIFETIME_SECS), None);
        assert_eq!(store.redeem(&token, 102), Some(user(1)));
        assert_eq!(store.owner(&token, 102), None);
    }

    #[test]
    fn revoking_a_user_ends_only_their_tokens() {
        let store = MemoryLoginTokens::new(Counter(0)).with_limits(60, 2);
        let first = store.issue(user(1), 100).unwrap();
        let second = store.issue(user(1), 101).unwrap();
        let third = store.issue(user(1), 102).unwrap();
        let other = store.issue(user(2), 100).unwrap();
        assert_eq!(store.owner(&first, 103), None, "cap of 2 drops the oldest");
        assert_eq!(store.owner(&third, 159), Some(user(1)));
        assert_eq!(store.owner(&third, 162), None, "lifetime of 60 s");
        store.revoke_user(user(1)).unwrap();
        assert_eq!(store.owner(&second, 103), None);
        assert_eq!(store.owner(&other, 103), Some(user(2)));
    }

    #[test]
    fn tokens_expire() {
        let store = MemoryLoginTokens::new(Counter(0));
        let token = store.issue(user(1), 100).unwrap();
        assert_eq!(store.redeem(&token, 100 + TOKEN_LIFETIME_SECS), None);
    }

    #[test]
    fn an_account_keeps_the_newest_tokens() {
        let store = MemoryLoginTokens::new(Counter(0));
        let tokens: Vec<LoginToken> = (0..5).map(|i| store.issue(user(1), 100 + i).unwrap()).collect();
        let other = store.issue(user(2), 100).unwrap();
        assert_eq!(store.len(), MAX_TOKENS_PER_ACCOUNT + 1);
        assert_eq!(store.redeem(&tokens[0], 200), None);
        assert_eq!(store.redeem(&tokens[4], 200), Some(user(1)));
        assert_eq!(store.redeem(&other, 200), Some(user(2)));
    }

    #[test]
    fn file_keeps_hashes_only_and_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("paradise-tokens-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("login-tokens.txt");
        let _ = fs::remove_file(&path);
        let store = MemoryLoginTokens::open(Counter(0), &path, 100).unwrap();
        let kept = store.issue(user(3), 100).unwrap();
        let used = store.issue(user(3), 100).unwrap();
        assert_eq!(store.redeem(&used, 100), Some(user(3)));
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&kept.to_hex()));
        assert_eq!(text.lines().count(), 1);
        let reopened = MemoryLoginTokens::open(Counter(9), &path, 101).unwrap();
        assert_eq!(reopened.redeem(&kept, 101), Some(user(3)));
        assert_eq!(MemoryLoginTokens::open(Counter(9), &path, 101).unwrap().len(), 0);
        fs::write(&path, "zz 1 2\n").unwrap();
        assert!(MemoryLoginTokens::open(Counter(9), &path, 101).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
