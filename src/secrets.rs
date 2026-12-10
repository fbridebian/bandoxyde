//! Storage of the `identity` cookie.
//!
//! First the system keyring (Secret Service: GNOME Keyring, KWallet, KeePassXC…).
//! If it is not available, fall back to a file readable only by the user
//! (`~/.config/bandoxyde/identity`, droits 0600).
//!
//! On read, the file takes precedence over the keyring: `save` deletes it each time the write to the keyring succeeds, so a
//! file that is present is always more recent than what the keyring holds (a login made while the keyring was
//! locked or absent must not be hidden by the old cookie it keeps).

use anyhow::{bail, Context, Result};
use std::fs;
use std::path::PathBuf;

const SERVICE: &str = "bandoxyde";
const USER: &str = "bandcamp-identity";

/// Where the secret was saved (to inform the user).
pub enum Stored {
    Keyring,
    File(PathBuf),
}

fn file_path() -> Result<PathBuf> {
    let base = crate::fsutil::config_base().context("HOME not set")?;
    Ok(base.join("bandoxyde").join("identity"))
}

/// Cleans what the user pasted (spaces, quotes, `identity=` prefix), then checks that the rest can be the value of a
/// cookie: see `check_cookie_value`. An empty value stays `Ok("")`: it is up to the caller to say “nothing pasted”.
pub fn clean(raw: &str) -> Result<String> {
    let s = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let s = s.strip_prefix("identity=").unwrap_or(s);
    let value = s.trim().trim_end_matches(';').trim_matches('"').to_string();
    check_cookie_value(&value)?;
    Ok(value)
}

/// Refuses a value that is not a usable cookie: only visible ASCII characters are accepted, with no quote, comma,
/// semicolon or backslash (cookie octets of RFC 6265). Without this check, `ureq` rejects the header with an
/// obscure message, and a `;` pasted with other cookies would send more than `identity`. Messages never quote the value (it is a
/// secret): only the position, counted in the cleaned value.
fn check_cookie_value(value: &str) -> Result<()> {
    const HINT: &str = "paste only the value of “identity”";
    for (i, c) in value.chars().enumerate() {
        let pos = i + 1;
        match c {
            c if c.is_whitespace() || c.is_control() => {
                bail!("the cookie contains a space or a line break (position {pos}): {HINT}, on a single line")
            }
            ';' | ',' => bail!("the cookie contains “{c}” (position {pos}): {HINT}, not the whole cookie line"),
            '"' | '\\' => bail!("the cookie contains a forbidden character (position {pos}): {HINT}"),
            c if !c.is_ascii_graphic() => bail!("the cookie contains a non-printable-ASCII character (position {pos}): {HINT}"),
            _ => {}
        }
    }
    Ok(())
}

/// Saves the cookie in the system keyring, otherwise in a 0600 file (`Stored` says where);
/// an old fallback file is deleted when the keyring is suitable. If this file cannot be deleted, it is an error: `load`
/// would read it before the keyring, and return the old cookie instead of the new one.
pub fn save(identity: &str) -> Result<Stored> {
    let kr = keyring::Entry::new(SERVICE, USER).and_then(|e| e.set_password(identity));
    if kr.is_ok() {
        // If an old fallback file exists, we delete it: a single copy of the secret.
        if let Ok(p) = file_path() {
            match fs::remove_file(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    bail!("cookie saved in the keyring, but {} could not be deleted ({e}): that file would be read instead", p.display())
                }
            }
        }
        return Ok(Stored::Keyring);
    }
    let path = file_path()?;
    // Atomic write directly as 0600 (folder as 0700).
    crate::fsutil::save_private_durable(&path, identity.as_bytes()).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(Stored::File(path))
}

/// Saved cookie (fallback file first, then keyring: see the module header); `None` if there is none.
pub fn load() -> Option<String> {
    let file = file_path().ok().and_then(|p| fs::read_to_string(p).ok());
    prefer_file(file, || keyring::Entry::new(SERVICE, USER).and_then(|e| e.get_password()).ok())
}

/// The content of the fallback file if it is not empty, otherwise what `keyring` returns (which is not even called in the first case: no
/// D-Bus request or unlock dialog when the file is enough).
fn prefer_file(file: Option<String>, keyring: impl FnOnce() -> Option<String>) -> Option<String> {
    let file = file.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    file.or_else(|| keyring().filter(|pw| !pw.is_empty()))
}

/// Deletes the secret everywhere it could be (fallback file, then keyring). `Err` if a copy could not be erased: the
/// cookie may then come back at the next launch, and the caller must tell the person. Nothing to erase is not an error.
pub fn delete() -> Result<()> {
    let mut errors: Vec<String> = vec![];
    let file_removed = match file_path() {
        Ok(p) => match fs::remove_file(&p) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => {
                errors.push(format!("{} : {e}", p.display()));
                false
            }
        },
        Err(_) => false, // HOME not set: no fallback file possible
    };
    match keyring::Entry::new(SERVICE, USER).and_then(|e| e.delete_credential()) {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        // `save` deletes the fallback file as soon as the keyring is suitable: a file that existed proves that the cookie was not
        // in the keyring, absent or locked. It is not a failure of the logout.
        Err(_) if file_removed => {}
        Err(e) => errors.push(format!("keyring: {e}")),
    }
    if errors.is_empty() {
        Ok(())
    } else {
        bail!("the cookie could not be deleted ({})", errors.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::{clean, prefer_file};

    #[test]
    fn the_fallback_file_takes_precedence_over_the_keyring() {
        // File present: it is more recent than the keyring (see the module header), and the keyring is not queried.
        let got = prefer_file(Some("new\n".into()), || panic!("the keyring must not be queried"));
        assert_eq!(got.as_deref(), Some("new"));
        // File missing, empty or blank: the keyring answers.
        for file in [None, Some(String::new()), Some("  \n".into())] {
            assert_eq!(prefer_file(file, || Some("old".into())).as_deref(), Some("old"));
        }
        // Nothing anywhere, or a keyring that returns an empty value: no cookie.
        assert_eq!(prefer_file(None, || None), None);
        assert_eq!(prefer_file(None, || Some(String::new())), None);
    }

    #[test]
    fn clean_variants() {
        assert_eq!(clean("  7%09abc  ").unwrap(), "7%09abc");
        assert_eq!(clean("\"7%09abc\"").unwrap(), "7%09abc");
        assert_eq!(clean("identity=7%09abc;").unwrap(), "7%09abc");
        assert_eq!(clean("identity=\"7%09abc\"").unwrap(), "7%09abc");
    }

    #[test]
    fn clean_keeps_an_empty_value_empty() {
        assert_eq!(clean("").unwrap(), "");
        assert_eq!(clean("   ").unwrap(), "");
        assert_eq!(clean("\"\"").unwrap(), "");
    }

    #[test]
    fn clean_accepts_encoded_and_base64_like_values() {
        assert_eq!(clean("7%09AbC-_.~=/+9%7B%22id%22%7D").unwrap(), "7%09AbC-_.~=/+9%7B%22id%22%7D");
    }

    #[test]
    fn clean_refuses_what_is_not_a_cookie() {
        // Several cookies pasted at once: the message says so, without quoting the value.
        let e = clean("identity=abc; session=def").unwrap_err().to_string();
        assert!(e.contains("cookie line") && !e.contains("abc") && !e.contains("def"), "{e}");
        assert!(clean("a,b").is_err());
        // Space or line break in the middle (paste over several lines).
        assert!(clean("abc def").unwrap_err().to_string().contains("space"));
        assert!(clean("abc\ndef").is_err());
        // Quote or backslash in the middle, non-ASCII character.
        assert!(clean("a\"b").is_err());
        assert!(clean("a\\b").is_err());
        assert!(clean("abc\u{e9}").unwrap_err().to_string().contains("ASCII"));
    }
}
