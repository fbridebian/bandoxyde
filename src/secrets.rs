//! Stockage du cookie `identity`.
//!
//! D'abord le trousseau du système (Secret Service : GNOME Keyring, KWallet, KeePassXC…).
//! S'il n'est pas disponible, repli sur un fichier en lecture seule pour l'utilisateur
//! (`~/.config/bandoxyde/identity`, droits 0600).
//!
//! À la lecture, le fichier passe avant le trousseau : `save` le supprime chaque fois que l'écriture dans le trousseau réussit, donc un
//! fichier présent est toujours plus récent que ce que le trousseau contient (une connexion faite pendant que le trousseau était
//! verrouillé ou absent ne doit pas être masquée par l'ancien cookie qu'il garde).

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

/// Nettoie ce que l'utilisateur a collé (espaces, guillemets, préfixe `identity=`), puis vérifie que le reste peut être la valeur d'un
/// cookie : voir `check_cookie_value`. Une valeur vide reste `Ok("")` : c'est à l'appelant de dire « rien de collé ».
pub fn clean(raw: &str) -> Result<String> {
    let s = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let s = s.strip_prefix("identity=").unwrap_or(s);
    let value = s.trim().trim_end_matches(';').trim_matches('"').to_string();
    check_cookie_value(&value)?;
    Ok(value)
}

/// Refuse une valeur qui n'est pas un cookie utilisable : seuls les caractères ASCII visibles sont admis, sans guillemet, virgule,
/// point-virgule ni barre oblique inverse (octets de cookie de la RFC 6265). Sans ce contrôle, `ureq` refuse l'en-tête avec un message
/// obscur, et un `;` collé avec d'autres cookies enverrait plus que `identity`. Les messages ne citent jamais la valeur (c'est un
/// secret) : seulement la position, comptée dans la valeur nettoyée.
fn check_cookie_value(value: &str) -> Result<()> {
    const HINT: &str = "colle seulement la valeur de « identity »";
    for (i, c) in value.chars().enumerate() {
        let pos = i + 1;
        match c {
            c if c.is_whitespace() || c.is_control() => {
                bail!("le cookie contient une espace ou un saut de ligne (position {pos}) : {HINT}, sur une seule ligne")
            }
            ';' | ',' => bail!("le cookie contient « {c} » (position {pos}) : {HINT}, pas toute la ligne de cookies"),
            '"' | '\\' => bail!("le cookie contient un caractère interdit (position {pos}) : {HINT}"),
            c if !c.is_ascii_graphic() => bail!("le cookie contient un caractère hors ASCII imprimable (position {pos}) : {HINT}"),
            _ => {}
        }
    }
    Ok(())
}

/// Enregistre le cookie dans le trousseau du système, sinon dans un fichier 0600 (`Stored` dit où) ;
/// un ancien fichier de repli est supprimé quand le trousseau convient. Si ce fichier ne peut pas être supprimé, c'est une erreur : `load`
/// le lirait avant le trousseau, et rendrait l'ancien cookie à la place du nouveau.
pub fn save(identity: &str) -> Result<Stored> {
    let kr = keyring::Entry::new(SERVICE, USER).and_then(|e| e.set_password(identity));
    if kr.is_ok() {
        // Si un ancien fichier de repli existe, on le supprime : une seule copie du secret.
        if let Ok(p) = file_path() {
            match fs::remove_file(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => bail!(
                    "cookie enregistré dans le trousseau, mais {} n'a pas pu être supprimé ({e}) : ce fichier serait lu à la place",
                    p.display()
                ),
            }
        }
        return Ok(Stored::Keyring);
    }
    let path = file_path()?;
    // Écriture atomique directement en 0600 (dossier en 0700).
    crate::fsutil::save_private_durable(&path, identity.as_bytes())
        .with_context(|| format!("écriture de {} impossible", path.display()))?;
    Ok(Stored::File(path))
}

/// Cookie enregistré (fichier de repli d'abord, puis trousseau : voir l'en-tête du module) ; `None` s'il n'y en a pas.
pub fn load() -> Option<String> {
    let file = file_path().ok().and_then(|p| fs::read_to_string(p).ok());
    prefer_file(file, || keyring::Entry::new(SERVICE, USER).and_then(|e| e.get_password()).ok())
}

/// Le contenu du fichier de repli s'il n'est pas vide, sinon ce que rend `keyring` (qui n'est même pas appelé dans le premier cas : pas de
/// requête D-Bus ni de boîte de déverrouillage quand le fichier suffit).
fn prefer_file(file: Option<String>, keyring: impl FnOnce() -> Option<String>) -> Option<String> {
    let file = file.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    file.or_else(|| keyring().filter(|pw| !pw.is_empty()))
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
    use super::{clean, prefer_file};

    #[test]
    fn le_fichier_de_repli_passe_avant_le_trousseau() {
        // Fichier présent : il est plus récent que le trousseau (voir l'en-tête du module), et le trousseau n'est pas interrogé.
        let got = prefer_file(Some("nouveau\n".into()), || panic!("le trousseau ne doit pas être interrogé"));
        assert_eq!(got.as_deref(), Some("nouveau"));
        // Fichier absent, vide ou blanc : le trousseau répond.
        for file in [None, Some(String::new()), Some("  \n".into())] {
            assert_eq!(prefer_file(file, || Some("ancien".into())).as_deref(), Some("ancien"));
        }
        // Rien nulle part, ou un trousseau qui rend une valeur vide : pas de cookie.
        assert_eq!(prefer_file(None, || None), None);
        assert_eq!(prefer_file(None, || Some(String::new())), None);
    }

    #[test]
    fn clean_variantes() {
        assert_eq!(clean("  7%09abc  ").unwrap(), "7%09abc");
        assert_eq!(clean("\"7%09abc\"").unwrap(), "7%09abc");
        assert_eq!(clean("identity=7%09abc;").unwrap(), "7%09abc");
        assert_eq!(clean("identity=\"7%09abc\"").unwrap(), "7%09abc");
    }

    #[test]
    fn clean_garde_une_valeur_vide_vide() {
        assert_eq!(clean("").unwrap(), "");
        assert_eq!(clean("   ").unwrap(), "");
        assert_eq!(clean("\"\"").unwrap(), "");
    }

    #[test]
    fn clean_accepte_valeurs_encodees_et_de_type_base64() {
        assert_eq!(clean("7%09AbC-_.~=/+9%7B%22id%22%7D").unwrap(), "7%09AbC-_.~=/+9%7B%22id%22%7D");
    }

    #[test]
    fn clean_refuse_ce_qui_n_est_pas_un_cookie() {
        // Plusieurs cookies collés d'un coup : le message le dit, sans citer la valeur.
        let e = clean("identity=abc; session=def").unwrap_err().to_string();
        assert!(e.contains("ligne de cookies") && !e.contains("abc") && !e.contains("def"), "{e}");
        assert!(clean("a,b").is_err());
        // Espace ou retour à la ligne au milieu (collage sur plusieurs lignes).
        assert!(clean("abc def").unwrap_err().to_string().contains("espace"));
        assert!(clean("abc\ndef").is_err());
        // Guillemet ou barre oblique inverse au milieu, caractère hors ASCII.
        assert!(clean("a\"b").is_err());
        assert!(clean("a\\b").is_err());
        assert!(clean("abc\u{e9}").unwrap_err().to_string().contains("ASCII"));
    }
}
