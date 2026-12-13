//! Cross-site request forgery protection for every `POST`.
//!
//! Each form carries a token that is a MAC, under a key only the server
//! knows, of the visitor's own cookie: the session cookie once logged in,
//! else a random `__Host-anon` cookie set with the first page. Another site
//! can make a browser send its cookies, but cannot read them or the page, so
//! it cannot know the token. The key is new at every start: a form left open
//! across a restart is refused once and works after a reload.
//!
//! The site also checks `Origin` / `Sec-Fetch-Site` (crate::web::site) and
//! sets `SameSite` on its cookies; this token is the defence that does not
//! depend on the browser.

use crate::random::Entropy;
use blake2::digest::{KeyInit, Mac};
use blake2::Blake2sMac256;
use std::fmt;
use std::io;

/// The server's CSRF key.
pub struct CsrfKey([u8; 32]);

impl fmt::Debug for CsrfKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CsrfKey(..)")
    }
}

impl CsrfKey {
    pub fn generate(entropy: &mut dyn Entropy) -> io::Result<Self> {
        let mut key = [0u8; 32];
        entropy.fill(&mut key)?;
        Ok(Self(key))
    }

    fn mac(&self, binding: &str) -> [u8; 32] {
        let mut mac = <Blake2sMac256 as KeyInit>::new_from_slice(&self.0).expect("32-byte key");
        mac.update(b"paradise-csrf\0");
        mac.update(binding.as_bytes());
        mac.finalize().into_bytes().into()
    }

    /// The token for forms shown to the visitor whose cookie is `binding`.
    pub fn token(&self, binding: &str) -> String {
        self.mac(binding).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Whether `presented` is the token for `binding`, compared in constant
    /// time.
    pub fn verify(&self, binding: &str, presented: &str) -> bool {
        let expected = self.token(binding);
        expected.len() == presented.len()
            && expected.bytes().zip(presented.bytes()).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::FixedEntropy;

    #[test]
    fn tokens_bind_to_the_cookie_and_the_key() {
        let key = CsrfKey::generate(&mut FixedEntropy(1)).unwrap();
        let token = key.token("cookie-a");
        assert_eq!(token.len(), 64);
        assert!(key.verify("cookie-a", &token));
        assert!(!key.verify("cookie-b", &token));
        assert!(!key.verify("cookie-a", &token[..63]));
        assert!(!key.verify("cookie-a", ""));
        let other = CsrfKey::generate(&mut FixedEntropy(2)).unwrap();
        assert!(!other.verify("cookie-a", &token));
        assert_eq!(format!("{key:?}"), "CsrfKey(..)");
    }
}
