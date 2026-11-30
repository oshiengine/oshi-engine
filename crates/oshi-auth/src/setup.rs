//! One-time setup code. While no login exists, the engine keeps a code in
//! `<data>/run/setup-code` (0600) and logs it. Whoever creates the owner
//! login through the API must send it, so a stranger who finds a fresh
//! public instance cannot claim it. The file is removed once a login exists.

use std::io::Write;
use std::path::Path;

use oshi_core::{Error, Result};
use oshi_store::{Connection, logins};

use crate::constant_time_eq;

/// No 0/O, 1/I/L: easy to read and type.
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 8;

/// Uppercase, without dashes and spaces.
pub fn normalize(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase()
}

fn well_formed(code: &str) -> bool {
    code.len() == CODE_LEN && code.bytes().all(|b| ALPHABET.contains(&b))
}

/// A fresh code like `K7QM-4XPA`.
pub fn new_code() -> Result<String> {
    let limit = (256 / ALPHABET.len() * ALPHABET.len()) as u8;
    let mut out = String::with_capacity(CODE_LEN + 1);
    let mut n = 0;
    while n < CODE_LEN {
        let mut buf = [0u8; 16];
        getrandom::fill(&mut buf).map_err(|e| Error::internal(format!("os random source: {e}")))?;
        for b in buf {
            if b < limit && n < CODE_LEN {
                if n == CODE_LEN / 2 {
                    out.push('-');
                }
                out.push(ALPHABET[b as usize % ALPHABET.len()] as char);
                n += 1;
            }
        }
    }
    Ok(out)
}

/// The stored code, if the file holds a valid one.
pub fn read(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let code = raw.trim().to_string();
    well_formed(&normalize(&code)).then_some(code)
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".setup-code.tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// The setup code while no login exists, created when missing. Once a
/// login exists the file is removed and `None` comes back.
pub fn ensure(c: &Connection, path: &Path) -> Result<Option<String>> {
    if logins::count(c)? > 0 {
        consume(path);
        return Ok(None);
    }
    if let Some(code) = read(path) {
        return Ok(Some(code));
    }
    let code = new_code()?;
    write_private(path, &code)?;
    Ok(Some(code))
}

/// Whether `given` is the stored code, compared in constant time.
pub fn matches(path: &Path, given: &str) -> bool {
    let Some(stored) = read(path) else {
        return false;
    };
    constant_time_eq(normalize(&stored).as_bytes(), normalize(given).as_bytes())
}

/// Removes the code after it was used.
pub fn consume(path: &Path) {
    let _ = std::fs::remove_file(path);
}
