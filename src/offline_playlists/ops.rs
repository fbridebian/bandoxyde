//! Opérations sur les playlists locales : créer, ajouter, retirer, déplacer (entrées et playlists), renommer, lire. Chacune existe en deux
//! versions : `xxx_in(base, …)` travaille dans un dossier donné (testable), `xxx(…)` dans le dossier de configuration. Tout cycle lire →
//! modifier → écrire prend le verrou `store_lock`.

use super::{clean_name, config_base, load_in, save_in, LocalEntry, LocalPlaylist};
use crate::fsutil::now_secs;
use anyhow::{bail, Context, Result};
use std::path::Path;

pub(super) fn create_in(base: &Path, name: &str) -> Result<()> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    if db.playlists.iter().any(|p| p.name == name) {
        bail!("la playlist « {name} » existe déjà");
    }
    db.playlists.push(LocalPlaylist { name, entries: vec![], created_at: now_secs() });
    save_in(base, &db)
}

/// Crée une playlist locale vide.
pub fn create(name: &str) -> Result<()> {
    create_in(&config_base()?, name)
}

pub(super) fn add_entry_in(base: &Path, name: &str, entry: LocalEntry, create_if_missing: bool) -> Result<bool> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    if !db.playlists.iter().any(|p| p.name == name) {
        if !create_if_missing {
            bail!("playlist « {name} » introuvable (crée-la d'abord)");
        }
        db.playlists.push(LocalPlaylist { name: name.clone(), entries: vec![], created_at: now_secs() });
    }
    let Some(pl) = db.playlists.iter_mut().find(|p| p.name == name) else {
        bail!("playlist « {name} » introuvable"); // créée juste au-dessus si absente
    };
    if pl.entries.iter().any(|e| e.url == entry.url) {
        return Ok(false); // pas de doublon
    }
    pl.entries.push(entry);
    save_in(base, &db)?;
    Ok(true)
}

/// Ajoute une entrée à une playlist. `Ok(false)` = l'URL y était déjà.
/// Avec `create_if_missing`, la playlist est créée si elle n'existe pas.
pub fn add_entry(name: &str, entry: LocalEntry, create_if_missing: bool) -> Result<bool> {
    add_entry_in(&config_base()?, name, entry, create_if_missing)
}

/// Index d'une entrée à partir du sélecteur (URL exacte ou n° 1-based, `#` facultatif).
fn resolve_entry_index(entries: &[LocalEntry], selector: &str) -> Option<usize> {
    let sel = selector.trim().trim_start_matches('#');
    if let Ok(n) = sel.parse::<usize>() {
        n.checked_sub(1).filter(|i| *i < entries.len())
    } else {
        entries.iter().position(|e| e.url == sel)
    }
}

pub(super) fn remove_entry_in(base: &Path, name: &str, selector: &str) -> Result<bool> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    let Some(pl) = db.playlists.iter_mut().find(|p| p.name == name) else {
        bail!("playlist « {name} » introuvable");
    };
    let Some(i) = resolve_entry_index(&pl.entries, selector) else { return Ok(false) };
    pl.entries.remove(i);
    save_in(base, &db)?;
    Ok(true)
}

/// Retire une entrée : par URL exacte, ou par numéro 1-based (`"3"` ou `"#3"`).
pub fn remove_entry(name: &str, selector: &str) -> Result<bool> {
    remove_entry_in(&config_base()?, name, selector)
}

/// Direction de déplacement pour `move_entry` / `move_playlist`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveDir {
    Up,
    Down,
}

pub(super) fn move_entry_in(base: &Path, name: &str, selector: &str, dir: MoveDir) -> Result<Option<usize>> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    let Some(pl) = db.playlists.iter_mut().find(|p| p.name == name) else {
        return Ok(None);
    };
    let Some(i) = resolve_entry_index(&pl.entries, selector) else {
        return Ok(None);
    };
    let j = match dir {
        MoveDir::Up if i > 0 => i - 1,
        MoveDir::Down if i + 1 < pl.entries.len() => i + 1,
        _ => return Ok(Some(i)), // déjà en butée
    };
    pl.entries.swap(i, j);
    save_in(base, &db)?;
    Ok(Some(j))
}

/// Déplace une entrée d'un cran (haut/bas) dans sa playlist. `Ok(Some(i))` = nouvelle position (0-based),
/// `Ok(None)` = playlist ou entrée introuvable.
pub fn move_entry(name: &str, selector: &str, dir: MoveDir) -> Result<Option<usize>> {
    move_entry_in(&config_base()?, name, selector, dir)
}

pub(super) fn move_playlist_in(base: &Path, name: &str, dir: MoveDir) -> Result<Option<usize>> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    let Some(i) = db.playlists.iter().position(|p| p.name == name) else {
        return Ok(None);
    };
    let j = match dir {
        MoveDir::Up if i > 0 => i - 1,
        MoveDir::Down if i + 1 < db.playlists.len() => i + 1,
        _ => return Ok(Some(i)),
    };
    db.playlists.swap(i, j);
    save_in(base, &db)?;
    Ok(Some(j))
}

/// Déplace une playlist d'un cran (haut/bas) dans la liste des playlists locales.
pub fn move_playlist(name: &str, dir: MoveDir) -> Result<Option<usize>> {
    move_playlist_in(&config_base()?, name, dir)
}

pub(super) fn remove_playlist_in(base: &Path, name: &str) -> Result<bool> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    let before = db.playlists.len();
    db.playlists.retain(|p| p.name != name);
    if db.playlists.len() == before {
        return Ok(false);
    }
    save_in(base, &db)?;
    Ok(true)
}

/// Supprime une playlist entière. `Ok(false)` = elle n'existait pas.
pub fn remove_playlist(name: &str) -> Result<bool> {
    remove_playlist_in(&config_base()?, name)
}

pub(super) fn rename_in(base: &Path, old: &str, new: &str) -> Result<()> {
    let old = clean_name(old)?;
    let new = clean_name(new)?;
    if old == new {
        return Ok(());
    }
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    if !db.playlists.iter().any(|p| p.name == old) {
        bail!("playlist « {old} » introuvable");
    }
    if db.playlists.iter().any(|p| p.name == new) {
        bail!("la playlist « {new} » existe déjà");
    }
    if let Some(pl) = db.playlists.iter_mut().find(|p| p.name == old) {
        pl.name = new;
    }
    save_in(base, &db)
}

/// Renomme une playlist locale.
pub fn rename(old: &str, new: &str) -> Result<()> {
    rename_in(&config_base()?, old, new)
}

pub(super) fn get_in(base: &Path, name: &str) -> Result<LocalPlaylist> {
    let db = load_in(base)?;
    db.playlists.into_iter().find(|p| p.name == name.trim()).with_context(|| format!("playlist locale « {} » introuvable", name.trim()))
}

/// Une playlist par son nom.
pub fn get(name: &str) -> Result<LocalPlaylist> {
    get_in(&config_base()?, name)
}
