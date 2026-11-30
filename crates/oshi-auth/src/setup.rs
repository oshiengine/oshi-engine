//! One-time setup code. While no login exists, the engine keeps a code in
//! `<data>/run/setup-code` (0600) and logs it. Whoever creates the owner
//! login through the API must send it, so a stranger who finds a fresh
//! public instance cannot claim it. The file is removed once a login exists.

use std::path::Path;

use oshi_core::Result;
use oshi_core::paths::write_atomic;
use oshi_store::{Connection, logins};

use crate::{code, constant_time_eq};

/// The stored code, if the file holds a valid one.
pub fn read(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let stored = raw.trim().to_string();
    code::well_formed(&stored).then_some(stored)
}

/// The setup code while no login exists, created when missing. Once a
/// login exists the file is removed and `None` comes back.
pub fn ensure(c: &Connection, path: &Path) -> Result<Option<String>> {
    if logins::count(c)? > 0 {
        consume(path);
        return Ok(None);
    }
    if let Some(stored) = read(path) {
        return Ok(Some(stored));
    }
    let fresh = code::display(&code::generate()?);
    write_atomic(path, fresh.as_bytes())?;
    Ok(Some(fresh))
}

/// Whether `given` is the stored code, compared in constant time.
pub fn matches(path: &Path, given: &str) -> bool {
    let Some(stored) = read(path) else {
        return false;
    };
    constant_time_eq(
        code::normalize(&stored).as_bytes(),
        code::normalize(given).as_bytes(),
    )
}

/// Removes the code after it was used.
pub fn consume(path: &Path) {
    let _ = std::fs::remove_file(path);
}
