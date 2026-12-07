//! Per-user game settings that the game keeps on the server (`usld`/`ussv`).
//!
//! They are the user's own preferences (for example `TELE_NABL`), returned
//! only to that user, so the server stores them as given once their form and
//! size have been checked (docs/ONLINE-SECURITY.md, rule 10). They grant
//! nothing: rule 14 covers what the server must decide itself.

use crate::accounts::UserId;
use std::collections::HashMap;
use std::sync::Mutex;

/// Where settings live. Shared by every connection.
pub trait UserSettingsStore: Send + Sync {
    /// The stored settings body (fields, NUL-terminated); `None` if never saved.
    fn load(&self, user: UserId) -> Option<Vec<u8>>;
    fn save(&self, user: UserId, body: Vec<u8>);
}

/// Settings kept in memory only: lost when the server stops.
#[derive(Default)]
pub struct MemorySettings {
    settings: Mutex<HashMap<UserId, Vec<u8>>>,
}

impl UserSettingsStore for MemorySettings {
    fn load(&self, user: UserId) -> Option<Vec<u8>> {
        self.settings.lock().unwrap_or_else(|e| e.into_inner()).get(&user).cloned()
    }

    fn save(&self, user: UserId, body: Vec<u8>) {
        self.settings.lock().unwrap_or_else(|e| e.into_inner()).insert(user, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_per_user() {
        let store = MemorySettings::default();
        let (one, two) = (UserId::FIRST, UserId::new(2).unwrap());
        assert_eq!(store.load(one), None);
        store.save(one, b"A=1\n\0".to_vec());
        store.save(one, b"A=2\n\0".to_vec());
        assert_eq!(store.load(one).as_deref(), Some(&b"A=2\n\0"[..]));
        assert_eq!(store.load(two), None);
    }
}
