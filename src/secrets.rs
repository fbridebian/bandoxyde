//! Stockage du cookie `identity`.
//!
//! D'abord le trousseau du système (Secret Service : GNOME Keyring, KWallet, KeePassXC…).
//! S'il n'est pas disponible, repli sur un fichier en lecture seule pour l'utilisateur
//! (`~/.config/bandoxyde/identity`, droits 0600).

use anyhow::{bail, Context, Result};
use std::fs;
use std::path::PathBuf;

const SERVICE: &str = "bandoxyde";
const USER: &str = "bandcamp-identity";

/// Où le secret a été enregistré (pour informer l'utilisateur).
pub enum Stored {
    Keyring,
    File(PathBuf),
}

fn file_path() -> Result<PathBuf> {
    let base = crate::fsutil::config_base().context("HOME non défini")?;
    Ok(base.join("bandoxyde").join("identity"))
}

/// Nettoie ce que l'utilisateur a collé : espaces, guillemets, préfixe `identity=`.
pub fn clean(raw: &str) -> String {
    let s = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let s = s.strip_prefix("identity=").unwrap_or(s);
    s.trim().trim_end_matches(';').trim_matches('"').to_string()
}

/// Enregistre le cookie dans le trousseau du système, sinon dans un fichier 0600 (`Stored` dit où) ;
/// un ancien fichier de repli est supprimé quand le trousseau convient.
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
    // Écriture atomique directement en 0600 (dossier en 0700).
    crate::fsutil::save_private_durable(&path, identity.as_bytes())
        .with_context(|| format!("écriture de {} impossible", path.display()))?;
    Ok(Stored::File(path))
}

/// Cookie enregistré (trousseau d'abord, puis fichier de repli) ; `None` s'il n'y en a pas.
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

/// Supprime le secret partout où il pourrait être (fichier de repli, puis trousseau). `Err` si une copie n'a pas pu être effacée : le
/// cookie peut alors revenir au prochain lancement, et l'appelant doit le dire à la personne. Rien à effacer n'est pas une erreur.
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
        Err(_) => false, // HOME non défini : aucun fichier de repli possible
    };
    match keyring::Entry::new(SERVICE, USER).and_then(|e| e.delete_credential()) {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        // `save` supprime le fichier de repli dès que le trousseau convient : un fichier qui existait prouve que le cookie n'était
        // pas dans le trousseau, absent ou verrouillé. Ce n'est pas un échec de la déconnexion.
        Err(_) if file_removed => {}
        Err(e) => errors.push(format!("trousseau : {e}")),
    }
    if errors.is_empty() {
        Ok(())
    } else {
        bail!("le cookie n'a pas pu être supprimé ({})", errors.join(" ; "))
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
