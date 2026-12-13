//! VAPID: the server's identity towards push services (RFC 8292).
//!
//! One P-256 key pair per server. The public key is the
//! `applicationServerKey` browsers subscribe with; each push request carries
//! `Authorization: vapid t=<JWT>, k=<public key>`, the JWT signed with ES256
//! and naming the push service (`aud`), an expiry (`exp`, at most 24 hours
//! ahead) and a contact (`sub`).
//!
//! The private key is made on first start and kept in a file (unpadded
//! base64url of the 32-byte scalar, mode 0600) in the data folder. It is never
//! logged and never part of the repository. A new key would make every
//! existing subscription useless, so the file must be kept.

use crate::private_file::{read_limited, write_private};
use crate::random::Entropy;
use base64ct::{Base64UrlUnpadded, Encoding};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use std::fmt;
use std::path::Path;

/// How long a signed JWT is valid; RFC 8292 allows up to 24 hours.
pub const JWT_LIFETIME_SECS: u64 = 12 * 60 * 60;

/// The server's VAPID key pair.
pub struct VapidKey {
    signing: SigningKey,
    /// The public key, uncompressed SEC1, in unpadded base64url.
    public: String,
}

impl fmt::Debug for VapidKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VapidKey(public {})", self.public)
    }
}

impl VapidKey {
    fn from_signing(signing: SigningKey) -> Self {
        let public = Base64UrlUnpadded::encode_string(signing.verifying_key().to_sec1_point(false).as_bytes());
        Self { signing, public }
    }

    /// A key from a 32-byte private scalar.
    pub fn from_private_bytes(bytes: &[u8]) -> Result<Self, String> {
        SigningKey::from_slice(bytes).map(Self::from_signing).map_err(|_| "not a P-256 private key".to_owned())
    }

    /// A new random key.
    pub fn generate(entropy: &mut dyn Entropy) -> Result<Self, String> {
        // Nearly every 32-byte string is a valid scalar; retry the rare one that is not.
        for _ in 0..16 {
            let mut bytes = [0u8; 32];
            entropy.fill(&mut bytes).map_err(|e| e.to_string())?;
            if let Ok(key) = Self::from_private_bytes(&bytes) {
                bytes.fill(0);
                return Ok(key);
            }
        }
        Err("no valid key from the random source".to_owned())
    }

    /// The key kept at `path`, made and saved there first if the file does
    /// not exist.
    pub fn load_or_create(path: &Path, entropy: &mut dyn Entropy) -> Result<Self, String> {
        let shown = path.display();
        match read_limited(path, 1024).map_err(|e| format!("{shown}: {e}"))? {
            Some(text) => {
                let bytes =
                    Base64UrlUnpadded::decode_vec(text.trim()).map_err(|_| format!("{shown}: not base64url"))?;
                Self::from_private_bytes(&bytes).map_err(|e| format!("{shown}: {e}"))
            }
            None => {
                let key = Self::generate(entropy)?;
                let text = format!("{}\n", Base64UrlUnpadded::encode_string(&key.signing.to_bytes()));
                write_private(path, text.as_bytes()).map_err(|e| format!("{shown}: {e}"))?;
                Ok(key)
            }
        }
    }

    /// The `applicationServerKey` for `PushManager.subscribe()`.
    pub fn public_key(&self) -> &str {
        &self.public
    }

    /// The `Authorization` header value for a push to `endpoint`, valid
    /// until `now + JWT_LIFETIME_SECS` (Unix seconds). `subject` is the
    /// contact push services may reach the operator at (`mailto:` or
    /// `https:` URL).
    pub fn authorization(&self, endpoint: &http::Uri, now: u64, subject: &str) -> Result<String, String> {
        let scheme = endpoint.scheme_str().ok_or("endpoint has no scheme")?;
        let authority = endpoint.authority().ok_or("endpoint has no host")?;
        // The audience is the push service's origin: scheme, host and any
        // port other than the scheme's default.
        let audience = match authority.port_u16() {
            Some(port) if !(scheme == "https" && port == 443 || scheme == "http" && port == 80) => {
                format!("{scheme}://{}:{port}", authority.host())
            }
            _ => format!("{scheme}://{}", authority.host()),
        };
        let header = Base64UrlUnpadded::encode_string(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = format!(
            r#"{{"aud":"{}","exp":{},"sub":"{}"}}"#,
            json_escape(&audience),
            now + JWT_LIFETIME_SECS,
            json_escape(subject)
        );
        let signing_input = format!("{header}.{}", Base64UrlUnpadded::encode_string(claims.as_bytes()));
        let signature: Signature = self.signing.sign(signing_input.as_bytes());
        let token = format!("{signing_input}.{}", Base64UrlUnpadded::encode_string(&signature.to_bytes()));
        Ok(format!("vapid t={token}, k={}", self.public))
    }
}

/// Escapes a string for a JSON string literal.
pub fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '<' || c == '>' || c == '&' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::FixedEntropy;
    use p256::ecdsa::signature::Verifier;
    use p256::ecdsa::VerifyingKey;

    #[test]
    fn jwt_is_es256_signed_for_the_push_service_origin() {
        let key = VapidKey::generate(&mut FixedEntropy(7)).unwrap();
        let endpoint: http::Uri = "https://fcm.googleapis.com/fcm/send/abc".parse().unwrap();
        let header = key.authorization(&endpoint, 1_800_000_000, "https://burnout.example.com").unwrap();
        let (token, public) = header.strip_prefix("vapid t=").unwrap().split_once(", k=").unwrap();
        assert_eq!(public, key.public_key());
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let claims = String::from_utf8(Base64UrlUnpadded::decode_vec(parts[1]).unwrap()).unwrap();
        assert_eq!(
            claims,
            r#"{"aud":"https://fcm.googleapis.com","exp":1800043200,"sub":"https://burnout.example.com"}"#
        );
        let verifying = VerifyingKey::from_sec1_bytes(&Base64UrlUnpadded::decode_vec(public).unwrap()).unwrap();
        let signature = Signature::from_slice(&Base64UrlUnpadded::decode_vec(parts[2]).unwrap()).unwrap();
        verifying.verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature).expect("valid signature");
        let local: http::Uri = "http://10.9.8.7:9999/push".parse().unwrap();
        assert!(key.authorization(&local, 0, "x").unwrap().contains('.'));
    }

    #[test]
    fn key_is_made_once_and_kept() {
        let dir = std::env::temp_dir().join(format!("paradise-vapid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vapid-key.txt");
        let _ = std::fs::remove_file(&path);
        let made = VapidKey::load_or_create(&path, &mut FixedEntropy(9)).unwrap();
        let loaded = VapidKey::load_or_create(&path, &mut FixedEntropy(1)).unwrap();
        assert_eq!(made.public_key(), loaded.public_key());
        assert_eq!(Base64UrlUnpadded::decode_vec(made.public_key()).unwrap().len(), 65);
        assert!(
            !format!("{made:?}").contains(std::fs::read_to_string(&path).unwrap().trim()),
            "Debug hides the private key"
        );
        std::fs::write(&path, "nonsense").unwrap();
        assert!(VapidKey::load_or_create(&path, &mut FixedEntropy(1)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_escape_keeps_strings_inert() {
        assert_eq!(json_escape(r#"a"b\c"#), r#"a\"b\\c"#);
        assert_eq!(json_escape("<\n"), "\\u003c\\u000a");
    }
}
