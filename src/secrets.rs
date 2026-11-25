//! Stockage du cookie `identity`.
//!
//! D'abord le trousseau du système (Secret Service : GNOME Keyring, KWallet, KeePassXC…).
//! S'il n'est pas disponible, repli sur un fichier en lecture seule pour l'utilisateur
//! (`~/.config/bandoxyde/identity`, droits 0600).

use anyhow::{Context, Result};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;

const SERVICE: &str = "bandoxyde";
const USER: &str = "bandcamp-identity";

/// Où le secret a été enregistré (pour informer l'utilisateur).
pub enum Stored {
    Keyring,
    File(PathBuf),
}

fn file_path() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME non défini")?).join(".config"),
    };
    Ok(base.join("bandoxyde").join("identity"))
}

/// Nettoie ce que l'utilisateur a collé : espaces, guillemets, préfixe `identity=`.
pub fn clean(raw: &str) -> String {
    let s = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let s = s.strip_prefix("identity=").unwrap_or(s);
    s.trim().trim_end_matches(';').trim_matches('"').to_string()
}

pub fn save(identity: &str) -> Result<Stored> {
    let kr = keyring::Entry::new(SERVICE, USER).and_then(|e| e.set_password(identity));
    if kr.is_ok() {
        // Si un ancien fichier de repli existe, on le supprime : une seule copie du secret.
        if let Ok(p) = file_path() {
            let _ = fs::remove_file(p);
        }
        return Ok(Stored::Keyring);
    }
    let path = file_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)
        .with_context(|| format!("écriture de {} impossible", path.display()))?;
    // `mode` ne s'applique qu'à la création : on force aussi pour un fichier existant.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    f.write_all(identity.as_bytes())?;
    Ok(Stored::File(path))
}

pub fn load() -> Option<String> {
    if let Ok(pw) = keyring::Entry::new(SERVICE, USER).and_then(|e| e.get_password()) {
        if !pw.is_empty() {
            return Some(pw);
        }
    }
    let s = fs::read_to_string(file_path().ok()?).ok()?;
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Supprime le secret partout où il pourrait être.
pub fn delete() {
    if let Ok(e) = keyring::Entry::new(SERVICE, USER) {
        let _ = e.delete_credential();
    }
    if let Ok(p) = file_path() {
        let _ = fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn clean_variants() {
        assert_eq!(clean("  7%09abc  "), "7%09abc");
        assert_eq!(clean("\"7%09abc\""), "7%09abc");
        assert_eq!(clean("identity=7%09abc;"), "7%09abc");
        assert_eq!(clean("identity=\"7%09abc\""), "7%09abc");
    }
}
