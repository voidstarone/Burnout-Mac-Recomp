//! Accounts: names and password hashes (docs/ONLINE-SECURITY.md, rules 6 and 8).
//!
//! Passwords are kept only as Argon2id hashes, with a random salt each. Names
//! are validated here, on the server, whatever the client checked. Nothing
//! else from the sign-up form (e-mail, birth date, ...) is stored.
//!
//! Every account has a user ID, a number from 1 up given out in order of
//! sign-up and never reused; the game shows it as the lobby user ID (`+who I=`).
//!
//! A companion account belongs to another account and has no usable password:
//! it signs in only with its owner's login token (split screen on one machine,
//! docs/SPLIT-SCREEN.md). An owner has at most one companion per
//! [`CompanionSlot`], named after the owner (`rat-2` for player 2 of `rat`).
//!
//! The store can be backed by a file, one account per line: the name, the
//! user ID and the Argon2id hash in PHC string form, separated by spaces, then
//! for a companion its owner's user ID and slot as `companion=<id>/<slot>`.
//! Lines in the older form without the ID get the next free IDs when the file
//! is opened, and the file is rewritten at once. The file is rewritten
//! whole (temporary file, then rename) after every new account, readable by
//! its owner only. Only one process may use a file at a time.

use crate::lobby::password::Password;
use crate::random::Entropy;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A valid account name: 3 to 16 characters, ASCII letters, digits, `_` and
/// `-`, starting with a letter. Compared without regard to case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountName(String);

const MIN_NAME_LEN: usize = 3;
const MAX_NAME_LEN: usize = 16;
/// Names nobody may register, compared without regard to case.
const RESERVED_NAMES: &[&str] =
    &["admin", "administrator", "moderator", "server", "system", "support", "criterion", "ea"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Length,
    Characters,
    Reserved,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NameError::Length => write!(f, "name must be {MIN_NAME_LEN} to {MAX_NAME_LEN} characters"),
            NameError::Characters => write!(f, "name has characters other than letters, digits, '_' and '-'"),
            NameError::Reserved => write!(f, "name is reserved"),
        }
    }
}

impl AccountName {
    pub fn parse(raw: &[u8]) -> Result<Self, NameError> {
        if !(MIN_NAME_LEN..=MAX_NAME_LEN).contains(&raw.len()) {
            return Err(NameError::Length);
        }
        let allowed = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-';
        if !raw[0].is_ascii_alphabetic() || !raw.iter().all(allowed) {
            return Err(NameError::Characters);
        }
        let name = String::from_utf8(raw.to_vec()).expect("ASCII");
        if RESERVED_NAMES.iter().any(|reserved| name.eq_ignore_ascii_case(reserved)) {
            return Err(NameError::Reserved);
        }
        Ok(Self(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The form used to compare names.
    fn key(&self) -> String {
        self.0.to_ascii_lowercase()
    }
}

/// An account's user ID: 1 up to `i32::MAX`, the largest the game reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UserId(NonZeroU32);

impl UserId {
    pub const FIRST: UserId = UserId(NonZeroU32::MIN);

    pub fn new(value: u32) -> Option<Self> {
        NonZeroU32::new(value).filter(|v| v.get() <= i32::MAX as u32).map(Self)
    }

    pub fn get(self) -> u32 {
        self.0.get()
    }

    /// The ID after this one, if the range has room.
    fn next(self) -> Option<Self> {
        Self::new(self.get().checked_add(1)?)
    }
}

impl fmt::Display for UserId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// An account whose password was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedAccount {
    /// The name as registered (its own case).
    pub name: AccountName,
    pub id: UserId,
}

#[derive(Debug)]
pub enum AccountError {
    NameTaken,
    /// The account named as a companion's owner does not exist or is itself a companion.
    NotAnOwner,
    Internal(String),
}

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AccountError::NameTaken => write!(f, "name already taken"),
            AccountError::NotAnOwner => write!(f, "account cannot own companions"),
            AccountError::Internal(reason) => write!(f, "account store error: {reason}"),
        }
    }
}

impl std::error::Error for AccountError {}

/// Which extra player on the owner's machine a companion account is: 2 to
/// [`CompanionSlot::LAST`] (player 1 is the owner).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CompanionSlot(u8);

impl CompanionSlot {
    pub const LAST: u8 = 8;

    pub fn new(player: u8) -> Option<Self> {
        (2..=Self::LAST).contains(&player).then_some(Self(player))
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

/// The owner and slot of a companion account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CompanionOf {
    owner: UserId,
    slot: CompanionSlot,
}

impl CompanionOf {
    const PREFIX: &'static str = "companion=";

    fn parse(text: &str) -> Option<Self> {
        let (owner, slot) = text.strip_prefix(Self::PREFIX)?.split_once('/')?;
        Some(Self { owner: UserId::new(owner.parse().ok()?)?, slot: CompanionSlot::new(slot.parse().ok()?)? })
    }
}

impl fmt::Display for CompanionOf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}/{}", Self::PREFIX, self.owner, self.slot.get())
    }
}

/// Where accounts live. Shared by every connection.
pub trait AccountStore: Send + Sync {
    /// Creates the account and returns its new user ID.
    fn create(&self, name: &AccountName, password: &Password) -> Result<UserId, AccountError>;
    /// The account when it exists and the password matches.
    fn verify(&self, name: &AccountName, password: &Password) -> Option<VerifiedAccount>;
    /// The account with this user ID, for a login that proved it another way
    /// (a login token).
    fn find(&self, id: UserId) -> Option<VerifiedAccount>;
    /// The account registered under `name` (compared without regard to
    /// case), for requests that name another player (a friend request).
    fn find_by_name(&self, name: &AccountName) -> Option<VerifiedAccount>;
    /// Gives the account a new password (the caller checked the old one).
    /// Companion accounts have no password and are refused.
    fn set_password(&self, id: UserId, password: &Password) -> Result<(), AccountError>;
    /// `owner`'s companion account for `slot`, created on first use. The
    /// caller has proved the owner's identity. With `wanted`, the account is
    /// created with that name, or renamed to it, when nobody else has it;
    /// otherwise it keeps (or gets) a name made from the owner's.
    fn companion(
        &self,
        owner: UserId,
        slot: CompanionSlot,
        wanted: Option<&AccountName>,
    ) -> Result<VerifiedAccount, AccountError>;
}

struct Account {
    name: AccountName,
    id: UserId,
    password_hash: String,
    companion_of: Option<CompanionOf>,
}

impl Account {
    fn verified(&self) -> VerifiedAccount {
        VerifiedAccount { name: self.name.clone(), id: self.id }
    }
}

/// Names tried for a companion: the owner's name (cut to fit) and `-<slot>`,
/// then with `-1` to `-9` added in case another player took that name.
fn companion_names(owner: &AccountName, slot: CompanionSlot) -> impl Iterator<Item = AccountName> + '_ {
    (0..10u8).filter_map(move |attempt| {
        let suffix = match attempt {
            0 => format!("-{}", slot.get()),
            n => format!("-{}-{n}", slot.get()),
        };
        let keep = owner.as_str().len().min(MAX_NAME_LEN - suffix.len());
        AccountName::parse(format!("{}{suffix}", &owner.as_str()[..keep]).as_bytes()).ok()
    })
}

/// The ID a new account gets: one past the highest in use.
fn next_id(accounts: &HashMap<String, Account>) -> Result<UserId, AccountError> {
    match accounts.values().map(|account| account.id).max() {
        None => Ok(UserId::FIRST),
        Some(highest) => highest.next().ok_or_else(|| AccountError::Internal("no user IDs left".into())),
    }
}

/// Largest account file read at startup.
const MAX_FILE_LEN: u64 = 64 * 1024 * 1024;

/// Accounts kept in memory, and saved to a file when opened with [`open`].
///
/// [`open`]: MemoryAccounts::open
pub struct MemoryAccounts<E: Entropy + Send> {
    accounts: Mutex<HashMap<String, Account>>,
    file: Option<PathBuf>,
    entropy: Mutex<E>,
    hasher: Argon2<'static>,
    /// Checked against when the name is unknown, so a login for a name that
    /// does not exist takes as long as one that does (no name probing by time).
    dummy_hash: String,
}

impl<E: Entropy + Send> MemoryAccounts<E> {
    pub fn new(entropy: E) -> Self {
        let mut store = Self {
            accounts: Mutex::new(HashMap::new()),
            file: None,
            entropy: Mutex::new(entropy),
            hasher: Argon2::default(),
            dummy_hash: String::new(),
        };
        let salt = SaltString::encode_b64(&[0x5a; 16]).expect("16-byte salt");
        store.dummy_hash = store
            .hasher
            .hash_password(b"no such account", &salt)
            .expect("Argon2id with default parameters")
            .to_string();
        store
    }

    /// A store saved to `path`, loaded from it if it exists. Any malformed
    /// line is an error: the server must not start with half its accounts.
    pub fn open(entropy: E, path: &Path) -> Result<Self, AccountError> {
        let mut store = Self::new(entropy);
        let accounts = match fs::metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => HashMap::new(),
            Err(e) => return Err(file_error(path, e)),
            Ok(meta) if meta.len() > MAX_FILE_LEN => {
                return Err(AccountError::Internal(format!("{} is larger than {MAX_FILE_LEN} bytes", path.display())))
            }
            Ok(_) => {
                let (accounts, upgraded) = parse_file(&fs::read_to_string(path).map_err(|e| file_error(path, e))?)
                    .map_err(|reason| AccountError::Internal(format!("{}: {reason}", path.display())))?;
                if upgraded {
                    save_file(path, &accounts)?;
                }
                accounts
            }
        };
        store.accounts = Mutex::new(accounts);
        store.file = Some(path.to_owned());
        Ok(store)
    }

    fn hash(&self, password: &Password) -> Result<String, AccountError> {
        self.hash_bytes(password.as_bytes())
    }

    /// A hash of 32 random bytes nobody knows: an account that has it cannot
    /// sign in with a password.
    fn unusable_hash(&self) -> Result<String, AccountError> {
        let mut secret = [0u8; 32];
        self.entropy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fill(&mut secret)
            .map_err(|e| AccountError::Internal(e.to_string()))?;
        self.hash_bytes(&secret)
    }

    fn hash_bytes(&self, secret: &[u8]) -> Result<String, AccountError> {
        let mut salt = [0u8; 16];
        self.entropy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fill(&mut salt)
            .map_err(|e| AccountError::Internal(e.to_string()))?;
        let salt = SaltString::encode_b64(&salt).map_err(|e| AccountError::Internal(e.to_string()))?;
        self.hasher
            .hash_password(secret, &salt)
            .map(|hash| hash.to_string())
            .map_err(|e| AccountError::Internal(e.to_string()))
    }

    /// Adds an account under the lock and saves the file, so two new
    /// accounts cannot race on it.
    fn insert(
        &self,
        accounts: &mut HashMap<String, Account>,
        name: &AccountName,
        password_hash: String,
        companion_of: Option<CompanionOf>,
    ) -> Result<UserId, AccountError> {
        if accounts.contains_key(&name.key()) {
            return Err(AccountError::NameTaken);
        }
        let id = next_id(accounts)?;
        accounts.insert(name.key(), Account { name: name.clone(), id, password_hash, companion_of });
        if let Some(path) = &self.file {
            if let Err(e) = save_file(path, accounts) {
                accounts.remove(&name.key());
                return Err(e);
            }
        }
        Ok(id)
    }

    pub fn len(&self) -> usize {
        self.accounts.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<E: Entropy + Send> AccountStore for MemoryAccounts<E> {
    fn create(&self, name: &AccountName, password: &Password) -> Result<UserId, AccountError> {
        if self.accounts.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&name.key()) {
            return Err(AccountError::NameTaken);
        }
        // Hash outside the lock: Argon2id is slow on purpose.
        let password_hash = self.hash(password)?;
        let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        self.insert(&mut accounts, name, password_hash, None)
    }

    fn verify(&self, name: &AccountName, password: &Password) -> Option<VerifiedAccount> {
        let stored = {
            let accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
            match accounts.get(&name.key()) {
                Some(account) => {
                    debug_assert!(account.name.key() == name.key());
                    Some((
                        VerifiedAccount { name: account.name.clone(), id: account.id },
                        account.password_hash.clone(),
                    ))
                }
                None => None,
            }
        };
        let hash = stored.as_ref().map_or(self.dummy_hash.as_str(), |(_, hash)| hash.as_str());
        let matches = PasswordHash::new(hash)
            .map(|hash| self.hasher.verify_password(password.as_bytes(), &hash).is_ok())
            .unwrap_or(false);
        stored.filter(|_| matches).map(|(account, _)| account)
    }

    fn find(&self, id: UserId) -> Option<VerifiedAccount> {
        let accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        accounts.values().find(|account| account.id == id).map(Account::verified)
    }

    fn find_by_name(&self, name: &AccountName) -> Option<VerifiedAccount> {
        let accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        accounts.get(&name.key()).map(Account::verified)
    }

    fn set_password(&self, id: UserId, password: &Password) -> Result<(), AccountError> {
        // Hash outside the lock: Argon2id is slow on purpose.
        let password_hash = self.hash(password)?;
        let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        let account = accounts.values_mut().find(|account| account.id == id).ok_or(AccountError::NotAnOwner)?;
        if account.companion_of.is_some() {
            return Err(AccountError::NotAnOwner);
        }
        let previous = std::mem::replace(&mut account.password_hash, password_hash);
        if let Some(path) = &self.file {
            if let Err(e) = save_file(path, &accounts) {
                if let Some(account) = accounts.values_mut().find(|account| account.id == id) {
                    account.password_hash = previous;
                }
                return Err(e);
            }
        }
        Ok(())
    }

    fn companion(
        &self,
        owner: UserId,
        slot: CompanionSlot,
        wanted_name: Option<&AccountName>,
    ) -> Result<VerifiedAccount, AccountError> {
        let wanted = CompanionOf { owner, slot };
        let owner_name = {
            let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = self.existing_companion(&mut accounts, wanted, wanted_name) {
                return Ok(existing);
            }
            match accounts.values().find(|account| account.id == owner) {
                Some(account) if account.companion_of.is_none() => account.name.clone(),
                _ => return Err(AccountError::NotAnOwner),
            }
        };
        // Hash outside the lock: Argon2id is slow on purpose.
        let password_hash = self.unusable_hash()?;
        let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        // Another connection may have made it while the hash was computed.
        if let Some(existing) = self.existing_companion(&mut accounts, wanted, wanted_name) {
            return Ok(existing);
        }
        for name in wanted_name.cloned().into_iter().chain(companion_names(&owner_name, slot)) {
            match self.insert(&mut accounts, &name, password_hash.clone(), Some(wanted)) {
                Ok(id) => return Ok(VerifiedAccount { name, id }),
                Err(AccountError::NameTaken) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(AccountError::NameTaken)
    }
}

impl<E: Entropy + Send> MemoryAccounts<E> {
    /// The companion account `wanted` when it exists, renamed to
    /// `wanted_name` first when that differs and is free.
    fn existing_companion(
        &self,
        accounts: &mut HashMap<String, Account>,
        wanted: CompanionOf,
        wanted_name: Option<&AccountName>,
    ) -> Option<VerifiedAccount> {
        let current = accounts.values().find(|account| account.companion_of == Some(wanted))?.name.clone();
        if let Some(new_name) = wanted_name.filter(|name| name.as_str() != current.as_str()) {
            if let Err(e) = self.rename(accounts, &current, new_name) {
                eprintln!("companion {} keeps its name, not renamed to {}: {e}", current.as_str(), new_name.as_str());
            }
        }
        accounts.values().find(|account| account.companion_of == Some(wanted)).map(Account::verified)
    }

    /// Gives the account `from` the name `to`, saving the file; nothing
    /// changes when `to` belongs to another account or the save fails.
    fn rename(
        &self,
        accounts: &mut HashMap<String, Account>,
        from: &AccountName,
        to: &AccountName,
    ) -> Result<(), AccountError> {
        if to.key() != from.key() && accounts.contains_key(&to.key()) {
            return Err(AccountError::NameTaken);
        }
        let mut account =
            accounts.remove(&from.key()).ok_or_else(|| AccountError::Internal("renamed account vanished".into()))?;
        account.name = to.clone();
        accounts.insert(to.key(), account);
        if let Some(path) = &self.file {
            if let Err(e) = save_file(path, accounts) {
                let mut account = accounts.remove(&to.key()).expect("just inserted");
                account.name = from.clone();
                accounts.insert(from.key(), account);
                return Err(e);
            }
        }
        Ok(())
    }
}

fn file_error(path: &Path, e: io::Error) -> AccountError {
    AccountError::Internal(format!("{}: {e}", path.display()))
}

/// The accounts in a file, and whether any line lacked its user ID (those
/// get the next free IDs, in file order).
fn parse_file(text: &str) -> Result<(HashMap<String, Account>, bool), String> {
    let mut accounts = HashMap::new();
    let mut without_id = Vec::new();
    for (number, line) in (1..).zip(text.lines()) {
        let (name, rest) = line.split_once(' ').ok_or_else(|| format!("line {number}: no space"))?;
        let name = AccountName::parse(name.as_bytes()).map_err(|e| format!("line {number}: {e}"))?;
        let parts: Vec<&str> = rest.split(' ').collect();
        let (id, hash, companion_of) = match parts[..] {
            [hash] => (None, hash, None),
            [id, hash] => (Some(id), hash, None),
            [id, hash, companion] => {
                let companion =
                    CompanionOf::parse(companion).ok_or_else(|| format!("line {number}: bad companion field"))?;
                (Some(id), hash, Some(companion))
            }
            _ => return Err(format!("line {number}: too many fields")),
        };
        let id = id
            .map(|id| id.parse().ok().and_then(UserId::new).ok_or_else(|| format!("line {number}: bad user ID")))
            .transpose()?;
        let parsed = PasswordHash::new(hash).map_err(|e| format!("line {number}: {e}"))?;
        if parsed.algorithm.as_str() != "argon2id" {
            return Err(format!("line {number}: not an Argon2id hash"));
        }
        if id.is_some_and(|id| accounts.values().any(|account: &Account| account.id == id)) {
            return Err(format!("line {number}: duplicate user ID"));
        }
        let key = name.key();
        if accounts.contains_key(&key) || without_id.iter().any(|(k, _): &(String, Account)| *k == key) {
            return Err(format!("line {number}: duplicate name"));
        }
        // Placeholder ID until every line has been read.
        let account = Account { name, id: id.unwrap_or(UserId::FIRST), password_hash: hash.to_owned(), companion_of };
        match id {
            Some(_) => {
                accounts.insert(key, account);
            }
            None => without_id.push((key, account)),
        }
    }
    let upgraded = !without_id.is_empty();
    for (key, mut account) in without_id {
        account.id = next_id(&accounts).map_err(|e| e.to_string())?;
        accounts.insert(key, account);
    }
    Ok((accounts, upgraded))
}

fn save_file(path: &Path, accounts: &HashMap<String, Account>) -> Result<(), AccountError> {
    let mut sorted: Vec<&Account> = accounts.values().collect();
    sorted.sort_by_key(|account| account.name.key());
    let mut text = String::new();
    for account in sorted {
        text.push_str(account.name.as_str());
        text.push(' ');
        text.push_str(&account.id.to_string());
        text.push(' ');
        text.push_str(&account.password_hash);
        if let Some(companion_of) = account.companion_of {
            text.push(' ');
            text.push_str(&companion_of.to_string());
        }
        text.push('\n');
    }
    crate::private_file::write_private(path, text.as_bytes()).map_err(|e| file_error(path, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lobby::password::{decode, encode};
    use crate::random::FixedEntropy;

    fn password(text: &[u8]) -> Password {
        let key = [7u8; 16];
        decode(&key, &encode(&key, text, b"pad").unwrap()).unwrap()
    }

    #[test]
    fn name_rules() {
        assert!(AccountName::parse(b"Racer_01").is_ok());
        assert_eq!(AccountName::parse(b"ab"), Err(NameError::Length));
        assert_eq!(AccountName::parse(&[b'a'; 17]), Err(NameError::Length));
        assert_eq!(AccountName::parse(b"1racer"), Err(NameError::Characters));
        assert_eq!(AccountName::parse(b"ra cer"), Err(NameError::Characters));
        assert_eq!(AccountName::parse(b"r\xe9cer"), Err(NameError::Characters));
        assert_eq!(AccountName::parse(b"Admin"), Err(NameError::Reserved));
    }

    #[test]
    fn create_then_verify() {
        let store = MemoryAccounts::new(FixedEntropy(9));
        let name = AccountName::parse(b"Racer").unwrap();
        assert_eq!(store.create(&name, &password(b"hunter2")).unwrap(), UserId::FIRST);
        let second = store.create(&AccountName::parse(b"Other").unwrap(), &password(b"x")).unwrap();
        assert_eq!(second.get(), 2);
        let upper = AccountName::parse(b"RACER").unwrap();
        assert_eq!(
            store.verify(&upper, &password(b"hunter2")),
            Some(VerifiedAccount { name: name.clone(), id: UserId::FIRST })
        );
        assert_eq!(store.verify(&name, &password(b"hunter3")), None);
        assert_eq!(store.verify(&AccountName::parse(b"Nobody").unwrap(), &password(b"hunter2")), None);
        assert_eq!(store.find(UserId::FIRST), Some(VerifiedAccount { name, id: UserId::FIRST }));
        assert_eq!(store.find(UserId::new(3).unwrap()), None);
    }

    #[test]
    fn names_are_unique_without_regard_to_case() {
        let store = MemoryAccounts::new(FixedEntropy(9));
        store.create(&AccountName::parse(b"Racer").unwrap(), &password(b"one")).unwrap();
        let again = store.create(&AccountName::parse(b"RACER").unwrap(), &password(b"two"));
        assert!(matches!(again, Err(AccountError::NameTaken)));
        assert_eq!(store.len(), 1);
    }

    fn scratch_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("paradise-accounts-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("accounts.txt");
        let _ = fs::remove_file(&path);
        path
    }

    #[test]
    fn file_store_survives_a_restart() {
        let path = scratch_file("restart");
        let name = AccountName::parse(b"Racer").unwrap();
        MemoryAccounts::open(FixedEntropy(9), &path).unwrap().create(&name, &password(b"hunter2")).unwrap();
        let reopened = MemoryAccounts::open(FixedEntropy(9), &path).unwrap();
        assert_eq!(reopened.verify(&name, &password(b"hunter2")).map(|a| a.name), Some(name.clone()));
        assert!(matches!(reopened.create(&name, &password(b"x")), Err(AccountError::NameTaken)));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("Racer 1 $argon2id$") && !text.contains("hunter2"), "{text}");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);
    }

    #[test]
    fn malformed_files_are_refused() {
        let path = scratch_file("malformed");
        for text in ["Racer", "1bad $argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaA", "Racer $pbkdf2$x"] {
            fs::write(&path, text).unwrap();
            assert!(MemoryAccounts::open(FixedEntropy(9), &path).is_err(), "{text}");
        }
        let line = "Racer $argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0$aGFzaGhhc2hoYXNoaGFzaGhhc2hoYXNoaGFzaGhhc2g\n";
        fs::write(&path, format!("{line}{}", line.replace("Racer", "racer"))).unwrap();
        assert!(MemoryAccounts::open(FixedEntropy(9), &path).is_err(), "duplicate without regard to case");
        for ids in [("0", "1"), ("1", "1"), ("x", "1"), ("2147483648", "1")] {
            let text = format!("{}{}", line.replace("Racer ", &format!("Racer {} ", ids.0)), line.replace("Racer ", &format!("Other {} ", ids.1)));
            fs::write(&path, text).unwrap();
            assert!(MemoryAccounts::open(FixedEntropy(9), &path).is_err(), "{ids:?}");
        }
    }

    #[test]
    fn lines_without_an_id_are_upgraded() {
        let path = scratch_file("upgrade");
        let hash = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0$aGFzaGhhc2hoYXNoaGFzaGhhc2hoYXNoaGFzaGhhc2g";
        fs::write(&path, format!("Zed {hash}\nAmy 5 {hash}\nBob {hash}\n")).unwrap();
        let store = MemoryAccounts::open(FixedEntropy(9), &path).unwrap();
        let ids: Vec<(String, u32)> = {
            let accounts = store.accounts.lock().unwrap();
            let mut ids: Vec<_> = accounts.values().map(|a| (a.name.as_str().to_owned(), a.id.get())).collect();
            ids.sort();
            ids
        };
        assert_eq!(ids, [("Amy".into(), 5), ("Bob".into(), 7), ("Zed".into(), 6)]);
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("Amy 5 {hash}\nBob 7 {hash}\nZed 6 {hash}\n"));
    }

    #[test]
    fn companions_belong_to_one_owner_and_slot() {
        let store = MemoryAccounts::new(FixedEntropy(9));
        let owner = store.create(&AccountName::parse(b"Racer").unwrap(), &password(b"pw")).unwrap();
        let two = CompanionSlot::new(2).unwrap();
        let first = store.companion(owner, two, None).unwrap();
        assert_eq!(first.name.as_str(), "Racer-2");
        assert_eq!(store.companion(owner, two, None).unwrap(), first, "same slot, same account");
        assert_eq!(store.companion(owner, CompanionSlot::new(3).unwrap(), None).unwrap().name.as_str(), "Racer-3");
        assert!(matches!(store.companion(first.id, two, None), Err(AccountError::NotAnOwner)));
        assert!(matches!(store.companion(UserId::new(99).unwrap(), two, None), Err(AccountError::NotAnOwner)));
        assert_eq!(store.verify(&first.name, &password(b"pw")), None);
        assert_eq!(CompanionSlot::new(1), None);
        assert_eq!(CompanionSlot::new(9), None);
    }

    #[test]
    fn companion_names_fit_and_avoid_taken_names() {
        let store = MemoryAccounts::new(FixedEntropy(9));
        let long = store.create(&AccountName::parse(b"Sixteen_letters_").unwrap(), &password(b"pw")).unwrap();
        assert_eq!(store.companion(long, CompanionSlot::new(4).unwrap(), None).unwrap().name.as_str(), "Sixteen_letter-4");
        let owner = store.create(&AccountName::parse(b"Amy").unwrap(), &password(b"pw")).unwrap();
        store.create(&AccountName::parse(b"amy-2").unwrap(), &password(b"pw")).unwrap();
        assert_eq!(store.companion(owner, CompanionSlot::new(2).unwrap(), None).unwrap().name.as_str(), "Amy-2-1");
    }

    #[test]
    fn companions_take_the_name_asked_for_and_can_be_renamed() {
        let path = scratch_file("companion-names");
        let store = MemoryAccounts::open(FixedEntropy(9), &path).unwrap();
        let owner = store.create(&AccountName::parse(b"Racer").unwrap(), &password(b"pw")).unwrap();
        store.create(&AccountName::parse(b"Taken").unwrap(), &password(b"pw")).unwrap();
        let two = CompanionSlot::new(2).unwrap();
        let name = |text: &[u8]| AccountName::parse(text).unwrap();

        let first = store.companion(owner, two, Some(&name(b"Sam"))).unwrap();
        assert_eq!(first.name.as_str(), "Sam");
        let renamed = store.companion(owner, two, Some(&name(b"Alex"))).unwrap();
        assert_eq!((renamed.name.as_str(), renamed.id), ("Alex", first.id), "same account, new name");
        assert!(fs::read_to_string(&path).unwrap().contains("Alex 3 "));
        assert_eq!(store.companion(owner, two, Some(&name(b"taken"))).unwrap().name.as_str(), "Alex", "another's name is refused");
        assert_eq!(store.companion(owner, two, None).unwrap().name.as_str(), "Alex", "no name keeps the current one");
        assert_eq!(store.companion(owner, two, Some(&name(b"ALEX"))).unwrap().name.as_str(), "ALEX", "case alone may change");

        let three = CompanionSlot::new(3).unwrap();
        assert_eq!(store.companion(owner, three, Some(&name(b"Taken"))).unwrap().name.as_str(), "Racer-3", "falls back to the owner's");
        let reopened = MemoryAccounts::open(FixedEntropy(9), &path).unwrap();
        assert_eq!(reopened.companion(owner, two, None).unwrap().name.as_str(), "ALEX");
    }

    #[test]
    fn companions_survive_a_restart() {
        let path = scratch_file("companion");
        let store = MemoryAccounts::open(FixedEntropy(9), &path).unwrap();
        let owner = store.create(&AccountName::parse(b"Racer").unwrap(), &password(b"pw")).unwrap();
        let companion = store.companion(owner, CompanionSlot::new(2).unwrap(), None).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains(" companion=1/2\n"));
        let reopened = MemoryAccounts::open(FixedEntropy(9), &path).unwrap();
        assert_eq!(reopened.companion(owner, CompanionSlot::new(2).unwrap(), None).unwrap(), companion);
        assert_eq!(reopened.len(), 2);
        let text = fs::read_to_string(&path).unwrap();
        for bad in ["companion=1/9", "companion=x/2", "friend=1/2", "companion=1/2 extra"] {
            fs::write(&path, text.replace("companion=1/2", bad)).unwrap();
            assert!(MemoryAccounts::open(FixedEntropy(9), &path).is_err(), "{bad}");
        }
    }

    #[test]
    fn password_change_keeps_the_account_and_survives_a_restart() {
        let path = scratch_file("password-change");
        let store = MemoryAccounts::open(FixedEntropy(3), &path).unwrap();
        let name = AccountName::parse(b"Racer").unwrap();
        let id = store.create(&name, &password(b"old")).unwrap();
        store.set_password(id, &password(b"new")).unwrap();
        assert!(store.verify(&name, &password(b"old")).is_none());
        let reopened = MemoryAccounts::open(FixedEntropy(3), &path).unwrap();
        assert_eq!(reopened.verify(&name, &password(b"new")).map(|a| a.id), Some(id));
        let companion = store.companion(id, CompanionSlot::new(2).unwrap(), None).unwrap();
        assert!(matches!(store.set_password(companion.id, &password(b"x")), Err(AccountError::NotAnOwner)));
        assert!(matches!(
            store.set_password(UserId::new(999).unwrap(), &password(b"x")),
            Err(AccountError::NotAnOwner)
        ));
    }

    #[test]
    fn stores_only_an_argon2id_hash() {
        let store = MemoryAccounts::new(FixedEntropy(9));
        store.create(&AccountName::parse(b"Racer").unwrap(), &password(b"hunter2")).unwrap();
        let accounts = store.accounts.lock().unwrap();
        let hash = &accounts["racer"].password_hash;
        assert!(hash.starts_with("$argon2id$"), "{hash}");
        assert!(!hash.contains("hunter2"));
    }
}
