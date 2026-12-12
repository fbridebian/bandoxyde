//! Writing an album to disk: mp3 tracks, cover, `album.json`, atomic placement and index update.

use super::albums::album_from_dir;
use super::index::{load_index_for_update, save_index, IndexEntry};
use super::paths::{album_dir_for, sanitize};
use crate::bandcamp::{self, Album, Track};
use crate::diag;
use crate::fsutil::now_secs;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// Result of writing an album: its folder, the tracks obtained and those that failed.
#[derive(Debug, Clone)]
pub struct DownloadedAlbum {
    pub dir: PathBuf,
    /// mp3 tracks written to disk.
    pub saved: usize,
    /// Failed tracks (empty or unreadable stream), “title (cause)”. Empty: all the tracks were obtained.
    pub failed: Vec<String>,
    /// Why the album could not be recorded in the download index (`index.json`), if that failed. The album is then on disk but
    /// `is_downloaded` says no and the Downloads tab does not list it: downloading it again repairs the index. `None`: indexed.
    pub index_error: Option<String>,
}

/// Album download interrupted at the caller's request (see `download_album_with`): nothing was written or modified.
/// To recognize with `error.downcast_ref::<DownloadCancelled>()`.
#[derive(Debug)]
pub struct DownloadCancelled;

impl std::fmt::Display for DownloadCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("download cancelled")
    }
}

impl std::error::Error for DownloadCancelled {}

/// Folder next to `dir` reserved for writing or backup (`.{name}.part`, `.{name}.old`). The leading dot is what protects it from
/// collisions: `sanitize` removes leading dots, so no album can bear this name (an album “Foo.part” has
/// the folder `Foo.part`, never `.Foo.part`), whereas `Foo.part` would collide with the temporary folder of album “Foo”.
pub(super) fn sibling_for(dir: &Path, suffix: &str) -> PathBuf {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dir.with_file_name(format!(".{name}.{suffix}"))
}

/// Replaces `dir` with `staging` (the new complete album). The old content is only deleted once the
/// new one is in place; if the placement fails, the old album is put back as it was.
pub(super) fn swap_into_place(staging: &Path, dir: &Path) -> Result<()> {
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent)?;
    }
    if !dir.exists() {
        return fs::rename(staging, dir).with_context(|| format!("cannot put {} in place", dir.display()));
    }
    let backup = sibling_for(dir, "old");
    let _ = fs::remove_dir_all(&backup); // leftover of an interrupted swap
    fs::rename(dir, &backup).with_context(|| format!("{} could not be set aside", dir.display()))?;
    if let Err(e) = fs::rename(staging, dir) {
        let _ = fs::rename(&backup, dir); // we put the old album back
        return Err(e).with_context(|| format!("cannot put {} in place (old album kept)", dir.display()));
    }
    let _ = fs::remove_dir_all(&backup);
    Ok(())
}

/// Temporary folder for writing an album (see `sibling_for`): deleted when the guard is dropped, whether the download fails,
/// is cancelled or makes the thread panic, except after `disarm` (the folder is then in place). Only this folder goes: never an album
/// already present.
struct Staging {
    path: PathBuf,
    armed: bool,
}

impl Staging {
    /// Creates the empty folder `path`; a leftover from an interrupted download is deleted first (we start from scratch).
    fn create(path: PathBuf) -> Result<Self> {
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).with_context(|| format!("cannot create {}", path.display()))?;
        Ok(Self { path, armed: true })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    /// The folder is in place (`swap_into_place` succeeded): dropping no longer deletes it.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Downloads an album as mp3 into `<root>/<Artist>/<Album>/` and updates the index.
/// Returns the folder created. Failed tracks are reported but do not prevent
/// the others from being downloaded.
pub fn download_album(album: &Album, root: &Path) -> Result<DownloadedAlbum> {
    download_album_with(album, root, &mut |_, _| true)
}

/// Like `download_album`, with progress: `progress(n, total)` is called before each track (`n` starting at 1) and returns
/// `false` to cancel. Cancelling deletes the temporary folder and returns `DownloadCancelled`: an album already present and
/// the index are not touched. A cancellation requested during the last track is not seen: the album is then finished.
/// Once the album is in place, a failure to update the index is not an error: the album is on disk, so the result carries it in
/// `DownloadedAlbum::index_error` (and the failure is traced on stderr).
pub fn download_album_with(album: &Album, root: &Path, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<DownloadedAlbum> {
    let dir = album_dir_for(&album.info, root);
    // Everything is written to a neighboring temporary folder, then put in place in one go: an interruption
    // (disk full, power cut) never leaves a truncated album, and an already downloaded album is
    // never touched until the new one is complete.
    let mut staging = Staging::create(sibling_for(&dir, "part"))?; // deleted on exit, unless the placement succeeded

    let mut ok = 0usize;
    let mut errors: Vec<String> = vec![];
    let mut tracks: Vec<Track> = vec![];
    for (i, t) in album.tracks.iter().enumerate() {
        if !progress(i + 1, album.tracks.len()) {
            return Err(anyhow::Error::new(DownloadCancelled));
        }
        let fname = format!("{:02} - {}.mp3", t.number, sanitize(&t.title));
        let dest = staging.path().join(&fname);
        match bandcamp::download(&t.stream_url) {
            Ok(bytes) if !bytes.is_empty() => {
                fs::write(&dest, &bytes).with_context(|| format!("cannot write {}", dest.display()))?;
                let mut t = t.clone();
                t.local_file = Some(PathBuf::from(&fname)); // relative to the album's folder
                t.quality = "local".to_string();
                tracks.push(t);
                ok += 1;
            }
            Ok(_) => errors.push(format!("{} (empty stream)", t.title)),
            Err(e) => errors.push(format!("{} ({e:#})", t.title)),
        }
    }
    let detail = if errors.is_empty() { String::new() } else { format!(": {}", errors.join(" ; ")) };
    if ok == 0 {
        bail!("no track downloaded for “{}”{detail}", album.info.title);
    }
    // An already present and more complete album is not replaced by an incomplete version.
    let existing = album_from_dir(&dir).map(|a| a.tracks.len()).unwrap_or(0);
    if existing > ok {
        bail!("incomplete download ({ok}/{} tracks): the album already present ({existing} tracks) is kept{detail}", album.tracks.len());
    }

    // Local cover (for offline display): optional, so a failure to download or to write it never fails the album. Same cap and
    // same image check as the cover cache (`covers::download_image`), which also refuses an address that is not https.
    if let Some(art) = &album.info.art_url {
        if let Ok(bytes) = crate::covers::download_image(art) {
            let _ = fs::write(staging.path().join("cover.jpg"), bytes);
        }
    }

    // album.json: the complete album (info + tracks with their local files).
    let mut saved = album.clone();
    saved.tracks = tracks;
    fs::write(staging.path().join("album.json"), serde_json::to_vec_pretty(&saved)?).context("cannot write album.json")?;
    swap_into_place(staging.path(), &dir)?;
    staging.disarm();

    // From here the album is on disk: an index failure is reported in the result, not returned as a failed download.
    let index_error = index_album(root, &dir, album, &saved.tracks, ok);

    if !errors.is_empty() {
        diag::report("download", format_args!("{} track(s) failed: {}", errors.len(), errors.join("; ")));
    }
    Ok(DownloadedAlbum { dir, saved: ok, failed: errors, index_error })
}

/// Records the album in the download index: its page, its original album page (downloaded via a track page) and each track's page
/// point to `dir`. Returns the cause if that fails (traced on stderr): the album is already in place, so this is not a download failure.
/// The lock is held for the whole read → modify → write cycle: a download finished at the same time must not overwrite the update.
pub(super) fn index_album(root: &Path, dir: &Path, album: &Album, tracks: &[Track], saved: usize) -> Option<String> {
    let record = || -> Result<()> {
        let _guard = crate::fsutil::store_lock();
        let mut idx = load_index_for_update(root)?;
        let entry = IndexEntry {
            dir: dir.to_path_buf(),
            title: album.info.title.clone(),
            artist: album.info.artist.clone(),
            at: now_secs(),
            tracks: saved,
            expected: album.tracks.len(),
        };
        idx.albums.insert(album.info.url.clone(), entry.clone());
        if let Some(u) = &album.info.page_album_url {
            idx.albums.insert(u.clone(), entry.clone());
        }
        for t in tracks {
            if let Some(u) = &t.url {
                idx.albums.insert(u.clone(), entry.clone());
            }
        }
        save_index(root, &idx)
    };
    let cause = format!("{:#}", record().err()?);
    diag::report("download", format_args!("{} is on disk but could not be added to the index: {cause}", dir.display()));
    Some(cause)
}
