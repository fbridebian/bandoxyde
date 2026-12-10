//! Already downloaded albums: re-reading from disk, the Downloads tab's list, deletion, merged queue
//! of several albums and lookup of a track's local file.

use super::index::{load_index_for_update, save_index, shared_index, title_key, IndexEntry};
use super::paths::MAX_ALBUM_JSON_BYTES;
use crate::bandcamp::{is_https, Album, Track};
use crate::fsutil::{file_url, read_file_capped};
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Relative path that stays inside the album's folder.
pub(super) fn is_safe_relative(p: &Path) -> bool {
    use std::path::Component;
    p.is_relative() && p.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Rebuilds an album from its downloaded folder (`album.json` + local files).
pub fn album_from_dir(dir: &Path) -> Result<Album> {
    let raw = read_file_capped(&dir.join("album.json"), MAX_ALBUM_JSON_BYTES, "album.json")
        .with_context(|| format!("{}: album.json unreadable", dir.display()))?;
    let mut album: Album = serde_json::from_slice(&raw).context("album.json unreadable")?;
    let mut tracks = vec![];
    for mut t in album.tracks {
        if let Some(f) = &t.local_file {
            // album.json is an ordinary (editable) file: never an absolute path or `..`.
            if !is_safe_relative(f) {
                continue;
            }
            let p = dir.join(f);
            if p.exists() {
                t.local_file = Some(p);
                tracks.push(t);
            }
        }
    }
    if tracks.is_empty() {
        bail!("no track on disk in {}", dir.display());
    }
    album.tracks = tracks;
    // Local cover takes priority for offline display.
    let cover = dir.join("cover.jpg");
    if cover.exists() {
        let u = file_url(&cover);
        album.info.art_url = Some(u.clone());
        for t in &mut album.tracks {
            t.art_url = Some(u.clone());
        }
    }
    Ok(album)
}

/// If `page_url` has already been downloaded in `root`, returns the album re-read from disk.
pub fn try_load_album(page_url: &str, root: &Path) -> Option<Album> {
    let entry = shared_index(root).albums.get(page_url)?.clone();
    album_from_dir(&entry.dir).ok()
}

/// Like `try_load_album`, in the first of the `roots` (usually `offline_roots()`) that contains `page_url`: the album re-read from
/// disk, with the root that provided it. An album left in the old download folder is therefore found; if two roots
/// contain it, the one passed first wins.
pub fn try_load_album_in_roots<'a>(page_url: &str, roots: &'a [PathBuf]) -> Option<(Album, &'a Path)> {
    roots.iter().find_map(|root| try_load_album(page_url, root).map(|album| (album, root.as_path())))
}

/// A downloaded album, as listed in the Downloads tab.
#[derive(Debug, Clone)]
pub struct OfflineAlbum {
    pub page_url: String,
    pub dir: PathBuf,
    pub title: String,
    pub artist: String,
    /// Tracks obtained (written to disk).
    pub tracks: usize,
    /// Tracks announced by the page at download time; 0 if unknown (see `IndexEntry::expected`).
    pub expected: usize,
    /// Space taken on disk by the files of the album's folder (bytes).
    pub bytes: u64,
    /// Download date (Unix seconds, from the index).
    pub at: u64,
    /// Local cover (`file://…/cover.jpg`), if the folder contains one.
    pub cover_url: Option<String>,
}

impl OfflineAlbum {
    /// Partly downloaded: the page announced more tracks than were obtained. False when we do not know
    /// how many to expect (album downloaded before this number was recorded).
    pub fn is_partial(&self) -> bool {
        self.expected > self.tracks
    }
}

/// Space taken by the files of folder `dir` (an album is flat: tracks, cover, `album.json`). Unreadable: 0.
fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    entries.filter_map(|e| e.ok()?.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

/// Sorts the albums for display, by artist (name folded by `text::fold`, like the interface's grouping: an artist's
/// albums follow each other). `recent_first` false: artists from A to Z, albums by title. True: the artist with an album
/// downloaded most recently first, and their albums from newest to oldest.
pub fn sort_albums(albums: &mut [OfflineAlbum], recent_first: bool) {
    if !recent_first {
        albums.sort_by_cached_key(|a| (crate::text::fold(&a.artist), a.title.to_lowercase(), a.dir.clone()));
        return;
    }
    let mut newest: HashMap<String, u64> = HashMap::new();
    for a in albums.iter() {
        let at = newest.entry(crate::text::fold(&a.artist)).or_insert(0);
        *at = (*at).max(a.at);
    }
    albums.sort_by_cached_key(|a| {
        let artist = crate::text::fold(&a.artist);
        let latest = newest.get(&artist).copied().unwrap_or(0);
        (std::cmp::Reverse(latest), artist, std::cmp::Reverse(a.at), a.title.to_lowercase(), a.dir.clone())
    });
}

/// Rank of an index page, to choose the one that represents an album: the album's page first (not a
/// track's), then alphabetical order so the choice is stable from one call to the next.
fn page_rank(url: &str) -> (bool, &str) {
    (crate::bandcamp::page_kind(url) != Some(crate::bandcamp::ItemKind::Album), url)
}

/// Albums downloaded in the `roots` (index of each root), sorted by artist then by title (`sort_albums`).
/// Entries whose folder has disappeared or no longer has an album.json are ignored; the same folder
/// appears only once (album downloaded via the album's page and via a track's), with the album's
/// page as `page_url` if the index knows it.
pub fn list_albums(roots: &[PathBuf]) -> Vec<OfflineAlbum> {
    let mut seen = HashSet::new();
    let mut out = vec![];
    for root in roots {
        let idx = shared_index(root);
        // The index has one entry per page (album + each track): they are grouped by folder. Keeping “the first
        // seen” would depend on the table order, which changes from one read to the next.
        let mut by_dir: HashMap<&Path, (&String, &IndexEntry)> = HashMap::new();
        for (url, e) in &idx.albums {
            by_dir
                .entry(e.dir.as_path())
                .and_modify(|cur| {
                    if page_rank(url) < page_rank(cur.0) {
                        *cur = (url, e);
                    }
                })
                .or_insert((url, e));
        }
        for (url, e) in by_dir.into_values() {
            if !seen.insert(e.dir.clone()) || !e.dir.join("album.json").is_file() {
                continue;
            }
            let cover = e.dir.join("cover.jpg");
            let cover_url = cover.is_file().then(|| file_url(&cover));
            out.push(OfflineAlbum {
                page_url: url.clone(),
                dir: e.dir.clone(),
                title: e.title.clone(),
                artist: e.artist.clone(),
                tracks: e.tracks,
                expected: e.expected,
                bytes: dir_bytes(&e.dir),
                at: e.at,
                cover_url,
            });
        }
    }
    sort_albums(&mut out, false);
    out
}

/// Deletes from disk the album downloaded in `dir` (folder, tracks, cover) and its entries in the index of each root.
/// Guards: `dir` must be **strictly inside** one of the `roots` and contain an `album.json`
/// (a corrupted index must never be able to cause another folder to be erased).
pub fn delete_album(dir: &Path, roots: &[PathBuf]) -> Result<()> {
    if dir.exists() {
        let canon = dir.canonicalize().with_context(|| format!("{} unreadable", dir.display()))?;
        let inside = roots.iter().filter_map(|r| r.canonicalize().ok()).any(|r| canon != r && canon.starts_with(&r));
        if !inside {
            bail!("{} is not in a download folder: deletion refused", dir.display());
        }
        if !canon.join("album.json").is_file() {
            bail!("{} does not look like a downloaded album (album.json missing): deletion refused", dir.display());
        }
        fs::remove_dir_all(&canon).with_context(|| format!("cannot delete {}", dir.display()))?;
    }
    let _guard = crate::fsutil::store_lock();
    for root in roots {
        let mut idx = load_index_for_update(root)?;
        let before = idx.albums.len();
        idx.albums.retain(|_, e| e.dir != dir);
        if idx.albums.len() != before {
            save_index(root, &idx)?;
        }
    }
    Ok(())
}

/// Deletes several albums (all those of an artist): each folder goes through the guards of `delete_album`, and a
/// failure does not interrupt the following ones. Returns the number of albums deleted and the errors encountered. The artist's
/// folder is removed in turn if it is then empty and strictly inside a root.
pub fn delete_albums(dirs: &[PathBuf], roots: &[PathBuf]) -> (usize, Vec<String>) {
    let (mut deleted, mut errors) = (0, vec![]);
    for dir in dirs {
        match delete_album(dir, roots) {
            Ok(()) => deleted += 1,
            Err(e) => errors.push(format!("{e:#}")),
        }
    }
    let canon_roots: Vec<PathBuf> = roots.iter().filter_map(|r| r.canonicalize().ok()).collect();
    let mut parents: Vec<&Path> = dirs.iter().filter_map(|d| d.parent()).collect();
    parents.sort();
    parents.dedup();
    for parent in parents {
        let Ok(p) = parent.canonicalize() else { continue };
        if canon_roots.iter().any(|r| p != *r && p.starts_with(r)) {
            let _ = fs::remove_dir(&p); // fails if files remain: the folder is then left as is
        }
    }
    (deleted, errors)
}

/// Merges several albums into a single queue (playing “all of an artist's albums”):
/// header named `title`, tracks renumbered in sequence. The merged header has no source page
/// (`info.url` is empty, as for a playlist), but each track keeps the address of its own album
/// (`album_url`): the interface uses it so that the header (♥, “+”, download) follows the album
/// of the track being played.
pub fn combine_albums(title: &str, albums: Vec<Album>) -> Option<Album> {
    let mut it = albums.into_iter();
    let first = it.next()?;
    let mut info = first.info.clone();
    let mut tracks = Vec::new();
    for mut a in std::iter::once(first).chain(it) {
        let page = a.info.url.clone();
        for t in &mut a.tracks {
            if t.album_url.is_none() && is_https(&page) {
                t.album_url = Some(page.clone());
            }
        }
        tracks.extend(a.tracks);
    }
    for (i, t) in tracks.iter_mut().enumerate() {
        t.number = i as u32 + 1;
    }
    info.url = String::new();
    info.page_album_url = None;
    info.title = title.to_string();
    info.release = None;
    info.tags = vec![];
    info.about = None;
    info.credits = None;
    info.track_count = tracks.len();
    info.duration_secs = tracks.iter().map(|t| t.duration_secs).sum();
    Some(Album { info, tracks })
}

/// Looks on disk (download index) for the mp3 file of a track loaded from the network.
///
/// Used at playback, before the network: the album may have been downloaded
/// while the queue comes from an online click (hence without `local_file`). An album is kept if one of the
/// track's pages is in the index, or if its title is that of the track's album; the track is
/// then found by title (then by number when the album was identified by its address).
pub fn find_local_track(t: &Track, roots: &[PathBuf]) -> Option<PathBuf> {
    let norm = |s: &str| s.trim().to_lowercase();
    let (want_album, want_title) = (title_key(&t.album), norm(&t.title));
    for root in roots {
        let idx = shared_index(root);
        // Candidate folders, each examined only once (the index has one entry per page: the same folder appears there several times).
        // First those of the track's pages (direct lookup: the track is then also found by its number), then those whose
        // album title is that of the track (reverse table `Index::by_title`: by title only). No traversal of the index.
        let mut candidates: Vec<(&Path, bool)> = Vec::new();
        for page in [t.url.as_deref(), t.album_url.as_deref()].into_iter().flatten() {
            if let Some(entry) = idx.albums.get(page) {
                let dir = entry.dir.as_path();
                if !candidates.iter().any(|(d, _)| *d == dir) {
                    candidates.push((dir, true));
                }
            }
        }
        if !want_album.is_empty() {
            for dir in idx.by_title.get(&want_album).into_iter().flatten() {
                if !candidates.iter().any(|(d, _)| *d == dir.as_path()) {
                    candidates.push((dir.as_path(), false));
                }
            }
        }
        for (dir, by_url) in candidates {
            let Ok(album) = album_from_dir(dir) else { continue };
            let found = album.tracks.iter().find(|x| norm(&x.title) == want_title).or_else(|| {
                if by_url {
                    album.tracks.iter().find(|x| x.number == t.number)
                } else {
                    None
                }
            });
            if let Some(f) = found.and_then(|x| x.local_file.clone()) {
                return Some(f);
            }
        }
    }
    None
}
