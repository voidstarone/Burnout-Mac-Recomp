//! The game's password encoding in `acct` and `auth` (`PASS=~...`).
//!
//! Not encryption: the key is the server's `skey`, sent in the clear on the
//! same connection. It only keeps the password from showing as plain text in a
//! packet dump. Real protection is the TLS tunnel (docs/ONLINE-SECURITY.md,
//! rule 1); the server decodes the password only to hash it (rule 6).
//!
//! Reverse-engineered from the game (encoder at 0x00984AE0):
//! - A 256-byte state starts as the identity permutation and is stirred
//!   `16 * 256` times: two CRC-32 steps (one over a key byte, one over a state
//!   byte) choose an index to swap with (0x00984960).
//! - Each keystream step runs one more CRC-32 step and swap and XORs a state
//!   byte into a running byte `k` (0x00984A60).
//! - The plaintext, then 0x7F as terminator, then random padding in
//!   0x20..=0x5F, fills 30 characters; each becomes
//!   `((k % 96) + c + 64) % 96 + 32`. The value is `~` and those 30 characters.

use std::fmt;

/// Characters after the `~`.
pub const ENCODED_LEN: usize = 30;
/// Longest password that fits with its terminator.
pub const MAX_PASSWORD_LEN: usize = ENCODED_LEN - 1;
const TERMINATOR: u8 = 0x7f;
const KEY_ROUNDS: usize = 16;

/// A decoded password. Its bytes are overwritten when it is dropped.
pub struct Password(Vec<u8>);

impl Password {
    /// A password typed outside the game (server administration). The same
    /// rules as the game's encoding: 1 to 29 printable ASCII characters.
    pub fn new(text: &[u8]) -> Result<Self, PasswordError> {
        if text.is_empty() {
            return Err(PasswordError::Empty);
        }
        if text.len() > MAX_PASSWORD_LEN {
            return Err(PasswordError::WrongLength);
        }
        if !text.iter().all(|c| (0x20..0x7f).contains(c)) {
            return Err(PasswordError::BadCharacter);
        }
        Ok(Self(text.to_vec()))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

impl fmt::Debug for Password {
    /// Never prints the password.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Password(<{} bytes>)", self.0.len())
    }
}

/// Why a `PASS` value is not a valid encoded password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordError {
    MissingTilde,
    WrongLength,
    BadCharacter,
    NoTerminator,
    Empty,
    BadPadding,
}

impl fmt::Display for PasswordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self {
            PasswordError::MissingTilde => "does not start with '~'",
            PasswordError::WrongLength => "has the wrong length",
            PasswordError::BadCharacter => "has a character outside the encoding",
            PasswordError::NoTerminator => "has no terminator",
            PasswordError::Empty => "is empty",
            PasswordError::BadPadding => "has invalid padding (wrong key?)",
        };
        write!(f, "encoded password {reason}")
    }
}

impl std::error::Error for PasswordError {}

/// Standard reflected CRC-32 (polynomial 0xEDB88320), the table the game uses.
const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut value = i as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 != 0 { (value >> 1) ^ 0xEDB8_8320 } else { value >> 1 };
            bit += 1;
        }
        table[i] = value;
        i += 1;
    }
    table
}

const CRC32: [u32; 256] = crc32_table();

fn crc_step(crc: u32, byte: u8) -> u32 {
    (crc >> 8) ^ CRC32[((crc as u8) ^ byte) as usize]
}

/// The game's keystream generator, keyed by the server's `skey`.
struct Keystream {
    state: [u8; 256],
    index: u8,
    crc: u32,
    running: u8,
}

impl Keystream {
    fn new(key: &[u8]) -> Self {
        let mut state: [u8; 256] = std::array::from_fn(|i| i as u8);
        let mut crc = 0u32;
        if !key.is_empty() {
            for i in 0..KEY_ROUNDS * 256 {
                crc = crc_step(crc, key[i % key.len()]);
                let slot = i & 0xff;
                let held = state[slot];
                crc = crc_step(crc, held);
                let other = (crc & 0xff) as usize;
                state[slot] = state[other];
                state[other] = held;
            }
        }
        Self { state, index: 0, crc: 0, running: 0 }
    }

    /// The next value of the running byte `k`.
    fn next(&mut self) -> u8 {
        self.crc = crc_step(self.crc, self.state[self.index as usize]);
        self.index = self.index.wrapping_add(1);
        let a = self.state[self.index as usize];
        let other = (self.crc & 0xff) as usize;
        let b = self.state[other];
        self.state[self.index as usize] = b;
        self.state[other] = a;
        self.running ^= self.state[a.wrapping_sub(b) as usize];
        self.running
    }
}

/// Decodes a `PASS` value (already percent-decoded) with the server key the
/// connection sent in `skey`.
pub fn decode(server_key: &[u8], value: &[u8]) -> Result<Password, PasswordError> {
    let encoded = value.strip_prefix(b"~").ok_or(PasswordError::MissingTilde)?;
    if encoded.len() != ENCODED_LEN {
        return Err(PasswordError::WrongLength);
    }
    let mut stream = Keystream::new(server_key);
    let mut plain = Vec::with_capacity(ENCODED_LEN);
    for &c in encoded {
        if !(0x20..=0x7f).contains(&c) {
            return Err(PasswordError::BadCharacter);
        }
        let k = u32::from(stream.next() % 96);
        let shifted = (u32::from(c) + 96 * 2 - 0x20 - k - 64) % 96;
        plain.push(if shifted < 32 { shifted + 96 } else { shifted } as u8);
    }
    let password = Password(plain);
    let end = password.0.iter().position(|&c| c == TERMINATOR).ok_or(PasswordError::NoTerminator)?;
    if end == 0 {
        return Err(PasswordError::Empty);
    }
    if !password.0[end + 1..].iter().all(|c| (0x20..=0x5f).contains(c)) {
        return Err(PasswordError::BadPadding);
    }
    let mut password = password;
    password.0[end..].fill(0);
    password.0.truncate(end);
    Ok(password)
}

/// Encodes like the game does, with `padding` supplying the random filler
/// (each byte is reduced to 0x20..=0x5F). For tests and fuzzing.
pub fn encode(server_key: &[u8], password: &[u8], padding: &[u8]) -> Option<Vec<u8>> {
    if password.is_empty() || password.len() > MAX_PASSWORD_LEN || !password.iter().all(|c| (0x20..0x7f).contains(c)) {
        return None;
    }
    let mut stream = Keystream::new(server_key);
    let mut out = vec![b'~'];
    let mut filler = padding.iter().copied().cycle();
    for i in 0..ENCODED_LEN {
        let c = match i.cmp(&password.len()) {
            std::cmp::Ordering::Less => password[i],
            std::cmp::Ordering::Equal => TERMINATOR,
            std::cmp::Ordering::Greater => (filler.next().unwrap_or(0) & 0x3f) + 0x20,
        };
        let k = u32::from(stream.next() % 96);
        out.push(((k + u32::from(c) + 64) % 96 + 0x20) as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 16] = *b"0123456789abcdef";

    #[test]
    fn table_is_standard_crc32() {
        assert_eq!(CRC32[1], 0x7707_3096);
        assert_eq!(CRC32[255], 0x2D02_EF8D);
    }

    /// Produced by a model of the game's encoder that decodes a real captured
    /// `acct` correctly (padding check passes with the session key, fails
    /// with any other).
    #[test]
    fn matches_reference_vector() {
        let expected = b"~_'K:!x~[c|xX]sO\"lXc8)<=%kq%SNp";
        assert_eq!(encode(&KEY, b"hunter2", b"padding bytes").unwrap(), expected);
        assert_eq!(decode(&KEY, expected).unwrap().as_bytes(), b"hunter2");
    }

    #[test]
    fn round_trips() {
        for password in [&b"a"[..], b"hunter2", b"with space", b"~!@#$%^&*()_+{}|:<>?", &[b'x'; MAX_PASSWORD_LEN]] {
            let encoded = encode(&KEY, password, b"padding bytes").unwrap();
            assert_eq!(encoded.len(), 1 + ENCODED_LEN);
            assert_eq!(decode(&KEY, &encoded).unwrap().as_bytes(), password);
        }
    }

    #[test]
    fn wrong_key_is_detected() {
        let encoded = encode(&KEY, b"secret", b"\x00\x11\x22").unwrap();
        // The padding check catches a wrong key almost always; this key is one of them.
        assert!(decode(&[0u8; 16], &encoded).is_err());
    }

    #[test]
    fn rejects_malformed_values() {
        let encoded = encode(&KEY, b"secret", b"pad").unwrap();
        assert_eq!(decode(&KEY, &encoded[1..]).unwrap_err(), PasswordError::MissingTilde);
        assert_eq!(decode(&KEY, &encoded[..20]).unwrap_err(), PasswordError::WrongLength);
        let mut bad = encoded.clone();
        bad[3] = 0x10;
        assert_eq!(decode(&KEY, &bad).unwrap_err(), PasswordError::BadCharacter);
        let empty = encode(&KEY, b"x", b"pad").unwrap();
        // Re-encode with the terminator first: decode must refuse an empty password.
        let mut stream = Keystream::new(&KEY);
        let mut terminator_first = vec![b'~'];
        for i in 0..ENCODED_LEN {
            let c = if i == 0 { TERMINATOR } else { 0x30 };
            let k = u32::from(stream.next() % 96);
            terminator_first.push(((k + u32::from(c) + 64) % 96 + 0x20) as u8);
        }
        assert_eq!(decode(&KEY, &terminator_first).unwrap_err(), PasswordError::Empty);
        assert!(decode(&KEY, &empty).is_ok());
    }

    #[test]
    fn encode_refuses_unencodable_passwords() {
        assert!(encode(&KEY, b"", b"p").is_none());
        assert!(encode(&KEY, &[b'x'; MAX_PASSWORD_LEN + 1], b"p").is_none());
        assert!(encode(&KEY, b"tab\there", b"p").is_none());
    }

    #[test]
    fn new_applies_the_encoding_rules() {
        assert_eq!(Password::new(b"hunter2").unwrap().as_bytes(), b"hunter2");
        assert_eq!(Password::new(b"").unwrap_err(), PasswordError::Empty);
        assert_eq!(Password::new(&[b'x'; MAX_PASSWORD_LEN + 1]).unwrap_err(), PasswordError::WrongLength);
        assert_eq!(Password::new(b"tab\there").unwrap_err(), PasswordError::BadCharacter);
    }

    #[test]
    fn debug_hides_the_password() {
        let encoded = encode(&KEY, b"secret", b"pad").unwrap();
        assert_eq!(format!("{:?}", decode(&KEY, &encoded).unwrap()), "Password(<6 bytes>)");
    }
}
