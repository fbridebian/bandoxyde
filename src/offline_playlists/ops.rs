//! Operations on local playlists: create, add, remove, move (entries and playlists), rename, read. Each exists in two
//! versions: `xxx_in(base, …)` works in a given folder (testable), `xxx(…)` in the configuration folder. Every read →
//! modify → write cycle takes the `store_lock`.

use super::{clean_name, config_base, load_in, save_in, LocalEntry, LocalPlaylist};
use crate::bandcamp;
use crate::fsutil::now_secs;
use anyhow::{bail, Context, Result};
use std::path::Path;

pub(super) fn create_in(base: &Path, name: &str) -> Result<()> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    if db.playlists.iter().any(|p| p.name == name) {
        bail!("the playlist “{name}” already exists");
    }
    db.playlists.push(LocalPlaylist { name, entries: vec![], created_at: now_secs() });
    save_in(base, &db)
}

/// Creates an empty local playlist.
pub fn create(name: &str) -> Result<()> {
    create_in(&config_base()?, name)
}

/// Adds `entries` to the playlist `name` in one read → modify → write cycle (a single durable write). Returns
/// `(added, already_there)`: a page already in the playlist, or repeated in `entries`, counts as already there. Pages are compared by
/// `bandcamp::page_key`, so the same page with a `?query`, a `#fragment` or a trailing `/` is not added twice; the entry keeps the
/// address it was given.
pub(super) fn add_entries_in(base: &Path, name: &str, entries: Vec<LocalEntry>, create_if_missing: bool) -> Result<(usize, usize)> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    if !db.playlists.iter().any(|p| p.name == name) {
        if !create_if_missing {
            bail!("playlist “{name}” not found (create it first)");
        }
        db.playlists.push(LocalPlaylist { name: name.clone(), entries: vec![], created_at: now_secs() });
    }
    let Some(pl) = db.playlists.iter_mut().find(|p| p.name == name) else {
        bail!("playlist “{name}” not found"); // created just above if missing
    };
    let (mut added, mut already) = (0, 0);
    for entry in entries {
        let key = bandcamp::page_key(&entry.url);
        if pl.entries.iter().any(|e| bandcamp::page_key(&e.url) == key) {
            already += 1; // no duplicate
        } else {
            pl.entries.push(entry);
            added += 1;
        }
    }
    if added > 0 {
        save_in(base, &db)?;
    }
    Ok((added, already))
}

/// Adds several entries to a playlist with a single write. Returns `(added, already_there)`.
/// With `create_if_missing`, the playlist is created if it does not exist.
pub fn add_entries(name: &str, entries: Vec<LocalEntry>, create_if_missing: bool) -> Result<(usize, usize)> {
    add_entries_in(&config_base()?, name, entries, create_if_missing)
}

pub(super) fn add_entry_in(base: &Path, name: &str, entry: LocalEntry, create_if_missing: bool) -> Result<bool> {
    Ok(add_entries_in(base, name, vec![entry], create_if_missing)?.0 > 0)
}

/// Adds an entry to a playlist. `Ok(false)` = the page was already there (same `bandcamp::page_key`).
/// With `create_if_missing`, the playlist is created if it does not exist.
pub fn add_entry(name: &str, entry: LocalEntry, create_if_missing: bool) -> Result<bool> {
    add_entry_in(&config_base()?, name, entry, create_if_missing)
}

/// Index of an entry from the selector (exact URL or 1-based number, optional `#`).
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
        bail!("playlist “{name}” not found");
    };
    let Some(i) = resolve_entry_index(&pl.entries, selector) else { return Ok(false) };
    pl.entries.remove(i);
    save_in(base, &db)?;
    Ok(true)
}

/// Removes an entry: by exact URL, or by 1-based number (`"3"` or `"#3"`).
pub fn remove_entry(name: &str, selector: &str) -> Result<bool> {
    remove_entry_in(&config_base()?, name, selector)
}

/// Direction of a move for `move_entry` / `move_playlist`.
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
        _ => return Ok(Some(i)), // already at the limit
    };
    pl.entries.swap(i, j);
    save_in(base, &db)?;
    Ok(Some(j))
}

/// Moves an entry one step (up/down) within its playlist. `Ok(Some(i))` = new position (0-based),
/// `Ok(None)` = playlist or entry not found.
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

/// Moves a playlist one step (up/down) in the list of local playlists.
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

/// Deletes a whole playlist. `Ok(false)` = it did not exist.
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
        bail!("playlist “{old}” not found");
    }
    if db.playlists.iter().any(|p| p.name == new) {
        bail!("the playlist “{new}” already exists");
    }
    if let Some(pl) = db.playlists.iter_mut().find(|p| p.name == old) {
        pl.name = new;
    }
    save_in(base, &db)
}

/// Renames a local playlist.
pub fn rename(old: &str, new: &str) -> Result<()> {
    rename_in(&config_base()?, old, new)
}

pub(super) fn get_in(base: &Path, name: &str) -> Result<LocalPlaylist> {
    let db = load_in(base)?;
    db.playlists.into_iter().find(|p| p.name == name.trim()).with_context(|| format!("local playlist “{}” not found", name.trim()))
}

/// A playlist by its name.
pub fn get(name: &str) -> Result<LocalPlaylist> {
    get_in(&config_base()?, name)
}
