//! Download index (`<root>/index.json`): page URL → folder, with an in-memory copy
//! re-read only when the file changes.

use crate::lock::lock_or_recover;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

/// Entry of the download index (`index.json`): album folder on disk, title, artist, date and track count.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexEntry {
    pub dir: PathBuf,
    pub title: String,
    pub artist: String,
    pub at: u64,
    /// Tracks obtained and written to disk.
    pub tracks: usize,
    /// Tracks the page announced at download time. 0: unknown (album downloaded before this field was added), hence never
    /// flagged as incomplete. Greater than `tracks`: partly downloaded (see `OfflineAlbum::is_partial`).
    #[serde(default)]
    pub expected: usize,
}

/// Download index: page URL (album or track) -> folder.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Index {
    #[serde(default)]
    pub albums: HashMap<String, IndexEntry>,
    /// Reverse table “album title (trimmed, lowercase: `title_key`) → folders”, for `find_local_track` (no walk through the
    /// whole index for each track). Derived from `albums`, never written to `index.json`; filled only by `shared_index`:
    /// an `Index` read to be modified (`load_index_for_update`) does not carry it.
    #[serde(skip)]
    pub(super) by_title: HashMap<String, Vec<PathBuf>>,
}

/// Key of the reverse table `Index::by_title`: trimmed, lowercase title.
pub(super) fn title_key(title: &str) -> String {
    title.trim().to_lowercase()
}

/// Reverse table album title → folders (sorted, without duplicates: the index has one entry per page, album and tracks).
fn build_by_title(albums: &HashMap<String, IndexEntry>) -> HashMap<String, Vec<PathBuf>> {
    let mut by_title: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for entry in albums.values() {
        let dirs = by_title.entry(title_key(&entry.title)).or_default();
        if !dirs.contains(&entry.dir) {
            dirs.push(entry.dir.clone());
        }
    }
    for dirs in by_title.values_mut() {
        dirs.sort();
    }
    by_title
}

fn index_path(root: &Path) -> PathBuf {
    root.join("index.json")
}

/// Read cap of `index.json` (one entry per album page and per track page, a few hundred bytes each). The file lives in the download folder,
/// which may be a shared folder (NAS): like `album.json`, it must be an ordinary file and is read in memory only below this size.
const MAX_INDEX_BYTES: u64 = 64 << 20;

/// Reads `<root>/index.json` to CONSULT it; missing, unreadable, over `MAX_INDEX_BYTES` or not an ordinary file: empty index. To
/// modify it and then rewrite it, use `load_index_for_update`: an unreadable index must never be overwritten without a trace.
pub fn load_index(root: &Path) -> Index {
    crate::fsutil::load_json_capped(&index_path(root), MAX_INDEX_BYTES, "index.json").unwrap_or_default()
}

/// Reads `<root>/index.json` to modify it (read → modify → rewrite cycle, under `store_lock`). Missing: empty index. Unreadable:
/// set aside as `index.json.corrupt-<date>` then empty index (the albums stay on disk; the Downloads tab's list
/// re-reads them). Over `MAX_INDEX_BYTES` or not an ordinary file: an error, and the file is left alone (refused, not damaged: it is
/// never overwritten). See `fsutil::load_json_for_update_capped`.
pub(super) fn load_index_for_update(root: &Path) -> Result<Index> {
    crate::fsutil::load_json_for_update_capped(&index_path(root), MAX_INDEX_BYTES, "index.json")
}

pub(super) fn save_index(root: &Path, idx: &Index) -> Result<()> {
    fs::create_dir_all(root)?;
    // atomic write 0600 (unique tmp: concurrent downloads possible)
    crate::fsutil::write_atomic_durable(&index_path(root), &serde_json::to_vec_pretty(idx)?)?;
    index_cache().remove(root); // the in-memory copy is stale
    Ok(())
}

/// Fingerprint of the index file (modification date + size): changes as soon as it is rewritten, by this process or another.
type IndexStamp = (SystemTime, u64);
type CachedIndex = (IndexStamp, Arc<Index>);
static INDEX_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedIndex>>> = OnceLock::new();

fn index_cache() -> MutexGuard<'static, HashMap<PathBuf, CachedIndex>> {
    lock_or_recover(INDEX_CACHE.get_or_init(Default::default))
}

fn index_stamp(root: &Path) -> Option<IndexStamp> {
    let m = fs::metadata(index_path(root)).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Read-only index (with its reverse table by album title), kept in memory and re-read only if the file has changed. Track reading, the
/// preloading and the batch download loop consult it very often: without this, each call
/// re-reads and re-parses the whole `index.json`. To modify the index, use `load_index_for_update` (own copy) under `store_lock`.
pub fn shared_index(root: &Path) -> Arc<Index> {
    let Some(stamp) = index_stamp(root) else {
        index_cache().remove(root); // file missing: empty index, nothing to keep
        return Arc::new(Index::default());
    };
    if let Some((cached_stamp, idx)) = index_cache().get(root) {
        if *cached_stamp == stamp {
            return idx.clone();
        }
    }
    // Read outside the lock. The fingerprint was taken before: if the file changes in the meantime, it will be
    // different on the next call and the index will be re-read (never the reverse).
    let mut idx = load_index(root);
    idx.by_title = build_by_title(&idx.albums);
    let idx = Arc::new(idx);
    index_cache().insert(root.to_path_buf(), (stamp, idx.clone()));
    idx
}

/// True if this page URL has already been downloaded in `root`.
pub fn is_downloaded(page_url: &str, root: &Path) -> bool {
    shared_index(root).albums.contains_key(page_url)
}

/// Folder in which this page URL was downloaded in `root` (according to the index), if any.
pub fn downloaded_dir(page_url: &str, root: &Path) -> Option<PathBuf> {
    shared_index(root).albums.get(page_url).map(|e| e.dir.clone())
}

/// A downloaded page: the root (download folder) whose index lists it, and the album's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedPage {
    pub root: PathBuf,
    pub dir: PathBuf,
}

/// All the pages downloaded in one of the `roots` (usually `offline_roots()`: configured folder, then default folder):
/// page URL → root and album folder (according to the indexes). A page present in several roots keeps the first
/// of the list. For a caller that must test “already downloaded?” repeatedly without touching the disk (the interface keeps a
/// copy, see `Event::OfflineAlbums`): to read in a background thread, then consult in memory.
pub fn downloaded_pages(roots: &[PathBuf]) -> HashMap<String, DownloadedPage> {
    let mut pages = HashMap::new();
    for root in roots {
        for (url, e) in &shared_index(root).albums {
            pages.entry(url.clone()).or_insert_with(|| DownloadedPage { root: root.clone(), dir: e.dir.clone() });
        }
    }
    pages
}
