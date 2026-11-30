//! Short one-time codes that people type: the setup code, invite codes and
//! link codes. They share one alphabet, length and hash.

use oshi_core::Result;
use oshi_core::hash::sha256_hex;

use crate::random_bytes;

/// No 0/O, 1/I/L: easy to read and type.
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
/// Characters in a code.
pub const LEN: usize = 8;

/// A fresh code of [`LEN`] characters, without a separator.
pub fn generate() -> Result<String> {
    // 248 = 8 * 31: higher bytes are skipped so every letter is equally likely.
    let limit = (256 / ALPHABET.len() * ALPHABET.len()) as u8;
    let mut out = String::with_capacity(LEN);
    while out.len() < LEN {
        for b in random_bytes(16)? {
            if b < limit && out.len() < LEN {
                out.push(ALPHABET[b as usize % ALPHABET.len()] as char);
            }
        }
    }
    Ok(out)
}

/// Uppercase letters and digits only, so `k7qm-4xpa` and `K7QM 4XPA` match.
pub fn normalize(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Whether `code` could have come from [`generate`].
pub fn well_formed(code: &str) -> bool {
    let c = normalize(code);
    c.len() == LEN && c.bytes().all(|b| ALPHABET.contains(&b))
}

/// `XXXX-XXXX`, as people read it.
pub fn display(code: &str) -> String {
    let c = normalize(code);
    if c.len() == LEN {
        format!("{}-{}", &c[..LEN / 2], &c[LEN / 2..])
    } else {
        c
    }
}

/// The stored form: SHA-256 of the normalized code.
pub fn hash(code: &str) -> String {
    sha256_hex(normalize(code).as_bytes())
}
