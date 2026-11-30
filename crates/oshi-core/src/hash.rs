//! SHA-256 as lowercase hex, the form the engine stores for keys, codes,
//! feed tokens, media files and release archives.

use sha2::{Digest, Sha256};

/// Lowercase hex SHA-256 of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}
