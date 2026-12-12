//! Download paths: offline playback directories, safe file names, an album's folder.

use crate::bandcamp::{Album, AlbumInfo};
use crate::fsutil::read_file_capped;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// Roots consulted for offline playback: the configured download directory
/// first, then the app's default directory if different
/// (albums downloaded before a setting change are still found). Called very often (each local cover, each
/// preloaded track): the setting comes from the in-memory copy of `config::load`, re-read only when `config.json` changes.
pub fn offline_roots() -> Vec<PathBuf> {
    let mut roots = vec![crate::config::download_dir()];
    if let Ok(def) = crate::fsutil::data_root() {
        if !roots.contains(&def) {
            roots.push(def);
        }
    }
    roots
}

/// Usable download folder for `raw`, to save in `config.json` or to pass to `download_album`: path made
/// absolute (by `std::path::absolute`, relative to the current folder: a relative path would give another result when the app is
/// launched from the `.desktop`), folder created if missing, then a write test (a sentinel file created and immediately deleted).
pub fn prepare_download_dir(raw: &Path) -> Result<PathBuf> {
    let dir = std::path::absolute(raw).with_context(|| format!("invalid path: {}", raw.display()))?;
    fs::create_dir_all(&dir).with_context(|| format!("cannot create the folder {}", dir.display()))?;
    let probe = dir.join(format!(".bandoxyde-write-test-{}", std::process::id()));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .with_context(|| format!("the folder {} is not writable", dir.display()))?;
    let _ = fs::remove_file(&probe); // the sentinel file is only for the test: a failure to delete it prevents nothing
    Ok(dir)
}

/// Safe file/folder name (no separators, no trailing dots, bounded length).
pub fn sanitize(name: &str) -> String {
    let mut s: String = name.chars().map(|c| if "/\\:*?\"<>|".contains(c) || c.is_control() { '_' } else { c }).collect();
    s = s.trim().trim_matches('.').trim().to_string();
    if s.is_empty() {
        s = "unnamed".to_string();
    }
    let s: String = s.chars().take(80).collect();
    truncate_bytes(&s, MAX_NAME_BYTES)
}

/// Cap (in bytes) of a folder or file name: 255 bytes at most on most file systems,
/// and some margin must be kept for “NN - ”, “.mp3”, the “(2)” suffixes and the
/// temporary files. 80 characters take up to 320 if they are all 4 bytes (emojis).
pub(super) const MAX_NAME_BYTES: usize = 200;

/// Cuts `s` to at most `max` bytes, never cutting a character in two.
fn truncate_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].trim_end().to_string()
}

/// Read cap of an `album.json` (the info of the album and its tracks: much less than a cover). A shared folder (NAS) may
/// contain anything under this name, and reading happens entirely in memory: an oversized file is refused, not loaded.
pub(super) const MAX_ALBUM_JSON_BYTES: u64 = 8 << 20;

/// Does this folder already contain THIS album (according to its `album.json`)?
fn dir_is_album(dir: &Path, info: &AlbumInfo) -> bool {
    let Ok(raw) = read_file_capped(&dir.join("album.json"), MAX_ALBUM_JSON_BYTES, "album.json") else { return false };
    let Ok(saved) = serde_json::from_slice::<Album>(&raw) else { return false };
    let mine = [Some(info.url.as_str()), info.page_album_url.as_deref()];
    let theirs = [Some(saved.info.url.as_str()), saved.info.page_album_url.as_deref()];
    mine.iter().flatten().any(|m| theirs.iter().flatten().any(|t| t == m))
}

/// Folder of an album: `<root>/<Artist>/<Album>`, suffixed “(2)”, “(3)”… if that name is already taken by
/// ANOTHER album (two different names can become identical once cleaned: “AC/DC” and “AC:DC”,
/// or two releases of the same title). An already downloaded album always finds its own folder.
pub fn album_dir_for(info: &AlbumInfo, root: &Path) -> PathBuf {
    let artist_dir = root.join(sanitize(&info.artist));
    let name = sanitize(&info.title);
    for n in 1..=99u32 {
        let candidate = artist_dir.join(if n == 1 { name.clone() } else { format!("{name} ({n})") });
        if !candidate.exists() || dir_is_album(&candidate, info) {
            return candidate;
        }
    }
    artist_dir.join(format!("{name} (100)")) // unlikely: 99 albums of the same name
}
