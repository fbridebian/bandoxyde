//! Playlists **locales** : l'utilisateur nomme une playlist et y ajoute un morceau
//! (URL de page `/track/…`) ou un album entier (URL de page `/album/…`).
//!
//! Stockage JSON dans `~/.config/bandoxyde/local_playlists.json` (droits 0600,
//! écriture atomique). Les entrées sont des URL de *pages*, pas des URL de flux :
//! les URL de streaming signées expirent, les pages non. À la lecture, chaque
//! entrée est résolue en pistes en rechargeant sa page, comme un album direct.
//!
//! Contenu (les noms publics sont ré-exportés explicitement ci-dessous) :
//! - ici : `LocalEntry` / `LocalPlaylist` / `LocalDb`, lecture du fichier (`load` ; son écriture est privée et passe par `ops.rs`,
//!   sous verrou), `album_urls` ;
//! - `ops.rs` : créer, ajouter, retirer, déplacer, renommer et lire (`create`, `add_entry`, `remove_entry`, `move_entry`,
//!   `move_playlist`, `remove_playlist`, `rename`, `get`) ;
//! - `resolve.rs` : `entry_from_url` (page → entrée) et `load_as_album` (playlist → pistes jouables, pages rechargées en parallèle).

use crate::bandcamp::{self, ItemKind};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

mod ops;
mod resolve;
#[cfg(test)]
mod tests;

pub use ops::{add_entry, create, get, move_entry, move_playlist, remove_entry, remove_playlist, rename, MoveDir};
pub use resolve::{entry_from_url, load_as_album};

/// Pages d'albums à télécharger pour les `entries` d'une playlist locale : l'album d'une entrée « album », l'album d'origine d'un
/// morceau (`album_url`, ou la page du morceau quand elle n'en donne pas), sans doublon.
pub fn album_urls(entries: &[LocalEntry]) -> Vec<String> {
    bandcamp::unique_page_urls(entries.iter().map(|e| match (e.kind, &e.album_url) {
        (ItemKind::Track, Some(album)) => album.clone(),
        _ => e.url.clone(),
    }))
}

/// Un élément ajouté : une page Bandcamp + un aperçu (titre/artiste/pochette) pour l'affichage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalEntry {
    #[serde(with = "entry_kind")]
    pub kind: ItemKind,
    pub url: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub art_url: Option<String>,
    /// Album d'origine quand l'entrée est un morceau (lu à la racine de `data-tralbum`).
    #[serde(default)]
    pub album_url: Option<String>,
}

/// Playlist locale : un nom et ses entrées (adresses de pages d'albums ou de morceaux).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlaylist {
    pub name: String,
    #[serde(default)]
    pub entries: Vec<LocalEntry>,
    #[serde(default)]
    pub created_at: u64,
}

/// Contenu du fichier des playlists locales : les playlists, dans l'ordre d'affichage.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct LocalDb {
    #[serde(default)]
    pub playlists: Vec<LocalPlaylist>,
}

/// Le fichier JSON garde le genre d'une entrée en toutes lettres (`"track"` ou `"album"`), comme l'ancien `EntryKind` : le format ne
/// change pas.
mod entry_kind {
    use crate::bandcamp::ItemKind;
    use serde::{de, ser, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(kind: &ItemKind, serializer: S) -> Result<S::Ok, S::Error> {
        match kind {
            ItemKind::Track => serializer.serialize_str("track"),
            ItemKind::Album => serializer.serialize_str("album"),
            other => Err(ser::Error::custom(format!("genre d'entrée invalide : {}", other.label()))),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ItemKind, D::Error> {
        let text = String::deserialize(deserializer)?;
        match text.as_str() {
            "track" => Ok(ItemKind::Track),
            "album" => Ok(ItemKind::Album),
            other => Err(de::Error::unknown_variant(other, &["track", "album"])),
        }
    }
}

fn config_base() -> Result<PathBuf> {
    crate::fsutil::config_base().context("dossier de configuration introuvable (HOME non défini ?)")
}

fn db_path_in(base: &Path) -> PathBuf {
    base.join("bandoxyde").join("local_playlists.json")
}

fn load_in(base: &Path) -> Result<LocalDb> {
    let p = db_path_in(base);
    match fs::read(&p) {
        // Fichier absent = base vide ; illisible = erreur (jamais écrasé silencieusement).
        Ok(raw) => serde_json::from_slice(&raw).with_context(|| format!("{} illisible (format changé ?)", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LocalDb::default()),
        Err(e) => Err(e).with_context(|| format!("lecture de {} impossible", p.display())),
    }
}

/// Charge la base des playlists locales.
pub fn load() -> Result<LocalDb> {
    load_in(&config_base()?)
}

/// Écrit la base (écriture atomique, droits 0600). Privée : les opérations de `ops.rs` l'appellent sous `store_lock`, après avoir lu
/// la base dans le même cycle (voir `THREADS.md`, règle 1).
fn save_in(base: &Path, db: &LocalDb) -> Result<()> {
    // Écriture atomique, fichier créé directement en 0600 (plus de fenêtre où il serait lisible par tous).
    crate::fsutil::save_private_durable(&db_path_in(base), &serde_json::to_vec_pretty(db)?)?;
    Ok(())
}

fn clean_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        bail!("nom de playlist vide");
    }
    Ok(n.to_string())
}
