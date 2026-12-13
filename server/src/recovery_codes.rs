//! Recovery codes: how a player who forgot their password proves the
//! account is theirs (crate::web, "Forgot password").
//!
//! Accounts keep no e-mail address (crate::accounts), so the website gives
//! each player one code to write down: at sign-up, after a reset, and on
//! request from the account page. A code is 20 symbols of Crockford's base
//! 32 (100 random bits), shown in groups of four: `7K3Q-M9XD-...`. Typing is
//! forgiving: case, spaces and dashes do not matter, and `O`, `I` and `L`
//! read as `0`, `1` and `1`.
//!
//! An account has at most one code; issuing another replaces it. Only the
//! code's BLAKE2s-256 hash is stored: a slow hash adds nothing to 100 random
//! bits. The store can be backed by a file, one code per line: user ID and
//! hash (hex), separated by a space. It is rewritten whole (temporary file,
//! then rename) after every change, readable by its owner only.

use crate::accounts::UserId;
use crate::random::Entropy;
use blake2::{Blake2s256, Digest};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const SYMBOLS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LEN: usize = 20;
const GROUP_LEN: usize = 4;
/// Largest code file read at startup.
const MAX_FILE_LEN: u64 = 16 * 1024 * 1024;

/// A recovery code. Its value is a secret: `Debug` does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct RecoveryCode([u8; CODE_LEN]);

impl RecoveryCode {
    /// Reads a code as a player typed it; `None` if it cannot be one.
    pub fn parse(text: &str) -> Option<Self> {
        let mut code = [0u8; CODE_LEN];
        let mut len = 0;
        for c in text.bytes() {
            if c == b'-' || c.is_ascii_whitespace() {
                continue;
            }
            let symbol = match c.to_ascii_uppercase() {
                b'O' => b'0',
                b'I' | b'L' => b'1',
                other => other,
            };
            if !SYMBOLS.contains(&symbol) || len == CODE_LEN {
                return None;
            }
            code[len] = symbol;
            len += 1;
        }
        (len == CODE_LEN).then_some(Self(code))
    }

    /// The form shown to the player: groups of four joined by dashes.
    pub fn display(&self) -> String {
        let groups: Vec<&str> =
            self.0.chunks(GROUP_LEN).map(|group| std::str::from_utf8(group).expect("ASCII symbols")).collect();
        groups.join("-")
    }

    fn hash(&self) -> CodeHash {
        CodeHash(Blake2s256::digest(self.0).into())
    }
}

impl fmt::Debug for RecoveryCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryCode(..)")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CodeHash([u8; 32]);

impl CodeHash {
    /// Equality that takes as long wherever the hashes differ.
    fn same_as(&self, other: &CodeHash) -> bool {
        self.0.iter().zip(other.0.iter()).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
    }
}

#[derive(Debug)]
pub struct RecoveryError(String);

impl fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "recovery code store error: {}", self.0)
    }
}

impl std::error::Error for RecoveryError {}

/// Where recovery codes live. Shared by every request.
pub trait RecoveryCodeStore: Send + Sync {
    /// A new code for `user`, replacing any earlier one.
    fn issue(&self, user: UserId) -> Result<RecoveryCode, RecoveryError>;
    /// Whether `code` is `user`'s current code. Leaves it in place: a reset
    /// issues a new one.
    fn matches(&self, user: UserId, code: &RecoveryCode) -> bool;
    /// Whether `user` has a code.
    fn has_code(&self, user: UserId) -> bool;
}

/// Codes kept in memory, and saved to a file when opened with [`open`].
///
/// [`open`]: MemoryRecoveryCodes::open
pub struct MemoryRecoveryCodes<E: Entropy + Send> {
    codes: Mutex<HashMap<UserId, CodeHash>>,
    file: Option<PathBuf>,
    entropy: Mutex<E>,
}

impl<E: Entropy + Send> MemoryRecoveryCodes<E> {
    pub fn new(entropy: E) -> Self {
        Self { codes: Mutex::new(HashMap::new()), file: None, entropy: Mutex::new(entropy) }
    }

    /// A store saved to `path`, loaded from it if it exists. A malformed
    /// line is an error.
    pub fn open(entropy: E, path: &Path) -> Result<Self, RecoveryError> {
        let codes = match crate::private_file::read_limited(path, MAX_FILE_LEN) {
            Ok(Some(text)) => {
                parse_file(&text).map_err(|reason| RecoveryError(format!("{}: {reason}", path.display())))?
            }
            Ok(None) => HashMap::new(),
            Err(e) => return Err(RecoveryError(format!("{}: {e}", path.display()))),
        };
        let mut store = Self::new(entropy);
        store.codes = Mutex::new(codes);
        store.file = Some(path.to_owned());
        Ok(store)
    }

    pub fn len(&self) -> usize {
        self.codes.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<E: Entropy + Send> RecoveryCodeStore for MemoryRecoveryCodes<E> {
    fn issue(&self, user: UserId) -> Result<RecoveryCode, RecoveryError> {
        let mut random = [0u8; CODE_LEN];
        self.entropy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fill(&mut random)
            .map_err(|e| RecoveryError(e.to_string()))?;
        // 256 is a multiple of 32: every symbol is equally likely.
        let code = RecoveryCode(random.map(|byte| SYMBOLS[usize::from(byte % 32)]));
        let mut codes = self.codes.lock().unwrap_or_else(|e| e.into_inner());
        let previous = codes.insert(user, code.hash());
        if let Some(path) = &self.file {
            if let Err(e) = save_file(path, &codes) {
                match previous {
                    Some(hash) => codes.insert(user, hash),
                    None => codes.remove(&user),
                };
                return Err(e);
            }
        }
        Ok(code)
    }

    fn matches(&self, user: UserId, code: &RecoveryCode) -> bool {
        let codes = self.codes.lock().unwrap_or_else(|e| e.into_inner());
        codes.get(&user).is_some_and(|stored| stored.same_as(&code.hash()))
    }

    fn has_code(&self, user: UserId) -> bool {
        self.codes.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&user)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_hash(text: &str) -> Option<CodeHash> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut hash = [0u8; 32];
    for (byte, pair) in hash.iter_mut().zip(text.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(CodeHash(hash))
}

fn parse_file(text: &str) -> Result<HashMap<UserId, CodeHash>, String> {
    let mut codes = HashMap::new();
    for (number, line) in (1..).zip(text.lines()) {
        let Some((user, hash)) = line.split_once(' ') else {
            return Err(format!("line {number}: expected user ID and hash"));
        };
        let user = user.parse().ok().and_then(UserId::new).ok_or_else(|| format!("line {number}: bad user ID"))?;
        let hash = parse_hash(hash).ok_or_else(|| format!("line {number}: bad hash"))?;
        if codes.insert(user, hash).is_some() {
            return Err(format!("line {number}: duplicate user ID"));
        }
    }
    Ok(codes)
}

fn save_file(path: &Path, codes: &HashMap<UserId, CodeHash>) -> Result<(), RecoveryError> {
    let mut entries: Vec<(&UserId, &CodeHash)> = codes.iter().collect();
    entries.sort_by_key(|(user, _)| **user);
    let text: String = entries.iter().map(|(user, hash)| format!("{user} {}\n", hex(&hash.0))).collect();
    crate::private_file::write_private(path, text.as_bytes())
        .map_err(|e| RecoveryError(format!("{}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::OsEntropy;

    fn user(id: u32) -> UserId {
        UserId::new(id).unwrap()
    }

    #[test]
    fn codes_read_forgivingly() {
        let code = RecoveryCode::parse("7K3Q-M9XD-0000-1111-ZZZZ").unwrap();
        assert_eq!(code.display(), "7K3Q-M9XD-0000-1111-ZZZZ");
        assert_eq!(RecoveryCode::parse(" 7k3q m9xd oooo ilIL zzzz "), Some(code.clone()));
        assert_eq!(RecoveryCode::parse("7K3Q-M9XD-0000-1111-ZZZ"), None, "too short");
        assert_eq!(RecoveryCode::parse("7K3Q-M9XD-0000-1111-ZZZZZ"), None, "too long");
        assert_eq!(RecoveryCode::parse("7K3Q-M9XD-0000-1111-ZZZU"), None, "U is not a symbol");
        assert_eq!(RecoveryCode::parse(""), None);
        assert_eq!(format!("{code:?}"), "RecoveryCode(..)");
    }

    #[test]
    fn a_new_code_replaces_the_old_one() {
        let store = MemoryRecoveryCodes::new(OsEntropy);
        assert!(!store.has_code(user(1)));
        let first = store.issue(user(1)).unwrap();
        assert!(store.has_code(user(1)));
        assert!(store.matches(user(1), &first));
        assert!(!store.matches(user(2), &first), "a code is one account's");
        let second = store.issue(user(1)).unwrap();
        assert_ne!(first, second);
        assert!(!store.matches(user(1), &first));
        assert!(store.matches(user(1), &second));
        assert!(RecoveryCode::parse(&second.display()).is_some_and(|typed| store.matches(user(1), &typed)));
    }

    #[test]
    fn file_keeps_hashes_only_and_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("paradise-recovery-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("recovery-codes.txt");
        let _ = std::fs::remove_file(&path);
        let code = MemoryRecoveryCodes::open(OsEntropy, &path).unwrap().issue(user(7)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("7 "));
        assert!(!text.contains(&code.display()) && !text.contains(&code.display().replace('-', "")));
        let reopened = MemoryRecoveryCodes::open(OsEntropy, &path).unwrap();
        assert_eq!(reopened.len(), 1);
        assert!(reopened.matches(user(7), &code));
        std::fs::write(&path, "7 nothex\n").unwrap();
        assert!(MemoryRecoveryCodes::open(OsEntropy, &path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
