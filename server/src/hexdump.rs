//! Hex dump formatting for captured traffic.

use std::fmt::Write;

/// Formats `data` as classic 16-byte rows: offset, hex bytes, printable text.
pub fn hexdump(data: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in data.chunks(16).enumerate() {
        let _ = write!(out, "  {:06x}  ", row * 16);
        for i in 0..16 {
            match chunk.get(i) {
                Some(byte) => {
                    let _ = write!(out, "{byte:02x} ");
                }
                None => out.push_str("   "),
            }
            if i == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        out.extend(chunk.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' }));
        out.push_str("|\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::hexdump;

    #[test]
    fn formats_partial_row() {
        assert_eq!(
            hexdump(b"AB\x00"),
            "  000000  41 42 00                                          |AB.|\n"
        );
    }

    #[test]
    fn empty_input_is_empty() {
        assert_eq!(hexdump(&[]), "");
    }
}
