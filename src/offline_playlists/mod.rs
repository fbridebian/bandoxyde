//! **Local** playlists: the user names a playlist and adds a track
//! (page URL `/track/…`) or a whole album (page URL `/album/…`) to it.
//!
//! JSON storage in `~/.config/bandoxyde/local_playlists.json` (mode 0600,
//! atomic write). Entries are *page* URLs, not stream URLs:
//! signed streaming URLs expire, pages do not. On playback, each
//! entry is resolved into tracks by reloading its page, like a direct album.
//!
//! Contents (public names are re-exported explicitly below):
//! - here: `LocalEntry` / `LocalPlaylist` / `LocalDb`, reading the file (`load`; its writing is private and goes through `ops.rs`,
//!   under lock), `album_urls`;
//! - `ops.rs`: create, add, remove, move, rename and read (`create`, `add_entry`, `add_entries`, `remove_entry`, `move_entry`,
//!   `move_playlist`, `remove_playlist`, `rename`, `get`) ;
//! - `resolve.rs`: `entry_from_url` (page → entry) and `load_as_album` (playlist → playable tracks, pages reloaded in parallel).

use crate::bandcamp::{self, ItemKind};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

mod ops;
mod resolve;
#[cfg(test)]
mod tests;

pub use ops::{add_entries, add_entry, create, get, move_entry, move_playlist, remove_entry, remove_playlist, rename, MoveDir};
pub use resolve::{entry_from_url, load_as_album};

/// Album pages to download for the `entries` of a local playlist: the album of an “album” entry, the original album of a
/// track (`album_url`, or the track's page when it gives none), without duplicates.
pub fn album_urls(entries: &[LocalEntry]) -> Vec<String> {
    bandcamp::unique_page_urls(entries.iter().map(|e| match (e.kind, &e.album_url) {
        (ItemKind::Track, Some(album)) => album.clone(),
        _ => e.url.clone(),
    }))
}

/// An added item: a Bandcamp page + a preview (title/artist/cover) for display.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalEntry {
    #[serde(with = "entry_kind")]
    pub kind: ItemKind,
    pub url: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub art_url: Option<String>,
    /// Original album when the entry is a track (read at the root of `data-tralbum`).
    #[serde(default)]
    pub album_url: Option<String>,
}

/// Local playlist: a name and its entries (addresses of album or track pages).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlaylist {
    pub name: String,
    #[serde(default)]
    pub entries: Vec<LocalEntry>,
    #[serde(default)]
    pub created_at: u64,
}

/// Content of the local playlists file: the playlists, in display order.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct LocalDb {
    #[serde(default)]
    pub playlists: Vec<LocalPlaylist>,
}

/// The JSON file keeps an entry's kind spelled out (`"track"` or `"album"`), like the old `EntryKind`: the format does not
/// change.
mod entry_kind {
    use crate::bandcamp::ItemKind;
    use serde::{de, ser, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(kind: &ItemKind, serializer: S) -> Result<S::Ok, S::Error> {
        match kind {
            ItemKind::Track => serializer.serialize_str("track"),
            ItemKind::Album => serializer.serialize_str("album"),
            other => Err(ser::Error::custom(format!("invalid entry kind: {}", other.label()))),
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
    crate::fsutil::config_base().context("configuration folder not found (HOME not set?)")
}

fn db_path_in(base: &Path) -> PathBuf {
    base.join("bandoxyde").join("local_playlists.json")
}

fn load_in(base: &Path) -> Result<LocalDb> {
    let p = db_path_in(base);
    match fs::read(&p) {
        // File missing = empty database; unreadable = error (never silently overwritten).
        Ok(raw) => serde_json::from_slice(&raw).with_context(|| format!("{} unreadable (format changed?)", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LocalDb::default()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", p.display())),
    }
}

/// Loads the local playlists database.
pub fn load() -> Result<LocalDb> {
    load_in(&config_base()?)
}

/// Writes the database (atomic write, mode 0600). Private: the operations of `ops.rs` call it under `store_lock`, after reading
/// the database in the same cycle (see `THREADS.md`, rule 1).
fn save_in(base: &Path, db: &LocalDb) -> Result<()> {
    // Atomic write, file created directly as 0600 (no more window where it would be readable by everyone).
    crate::fsutil::save_private_durable(&db_path_in(base), &serde_json::to_vec_pretty(db)?)?;
    Ok(())
}

fn clean_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        bail!("empty playlist name");
    }
    Ok(n.to_string())
}
