//! Background work of the downloads: `run_batch` (thread that downloads the albums one after the other), `download_one` (reading the page
//! then writing to disk: the only place where the two are chained), the `BatchSummary` summary (end message) and the progress texts.
//! The entry points (confirmations, `downloading` lock, banner) are in `mod.rs`.

use crate::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Consecutive failures (other than a permanently inaccessible page) after which a batch stops.
const BATCH_MAX_FAILS: u32 = 5;

/// Summary of a batch download, sent to the interface at the end (`Event::BatchDone`).
pub(crate) struct BatchSummary {
    pub(crate) downloaded: usize,
    /// Albums already on disk (download folder or old folder).
    pub(crate) skipped: usize,
    /// Failed albums (details in the terminal, `[batch]` line).
    pub(crate) failed: usize,
    pub(crate) cancelled: bool,
    /// Cause of the stop after repeated failures (network down, rate limiting…) or of an internal error (panic).
    pub(crate) aborted: Option<String>,
    /// Albums downloaded but incomplete (some tracks failed; also counted in `downloaded`).
    pub(crate) partial: usize,
    /// Albums on disk but not recorded in the download index (also counted in `downloaded`): see `offline::DownloadedAlbum::index_error`.
    pub(crate) unindexed: usize,
    /// Cause of the last failed album (shown when there is only one).
    pub(crate) failure: Option<String>,
    /// End message of the last downloaded album (reused as is when the batch contained only one).
    pub(crate) last_ok: Option<String>,
}

impl BatchSummary {
    /// End message (toast). A batch of a single successful album reuses the message of a single album (title, folder, tracks).
    pub(crate) fn message(&self) -> String {
        let only_one_ok = self.downloaded == 1 && self.skipped == 0 && self.failed == 0 && !self.cancelled && self.aborted.is_none();
        if only_one_ok {
            if let Some(m) = &self.last_ok {
                return m.clone();
            }
        }
        let head = if self.cancelled {
            "Download cancelled".to_string()
        } else if let Some(cause) = &self.aborted {
            format!("Download interrupted ({cause})")
        } else if self.downloaded == 0 && self.failed > 0 {
            "Download failed".to_string()
        } else if self.failed > 0 || self.partial > 0 || self.unindexed > 0 {
            "Download finished with errors".to_string()
        } else {
            "Download finished".to_string()
        };
        let mut parts = vec![];
        if self.downloaded > 0 {
            parts.push(format!("{} album(s) downloaded", self.downloaded));
        }
        if self.skipped > 0 {
            parts.push(format!("{} already present", self.skipped));
        }
        if self.partial > 0 {
            parts.push(format!("{} incomplete (missing tracks, details in the terminal)", self.partial));
        }
        if self.unindexed > 0 {
            parts.push(format!("{} not added to the download index (details in the terminal)", self.unindexed));
        }
        match (&self.failure, self.failed) {
            (_, 0) => {}
            (Some(cause), 1) => parts.push(format!("1 failed ({cause})")),
            (_, n) => parts.push(format!("{n} failed (details in the terminal)")),
        }
        if parts.is_empty() {
            parts.push("0 album(s) downloaded".to_string());
        }
        format!("{head}: {}.", parts.join(", "))
    }
}

/// Banner title during a download: “Download: <label>” for a single album, “Download 3/12:
/// <label>” for a batch.
pub(crate) fn progress_title(index: usize, total: usize, label: &str) -> String {
    if total <= 1 {
        format!("Download: {label}")
    } else {
        format!("Download {index}/{total}: {label}")
    }
}

/// End message of a downloaded album: folder and tracks obtained, out of the page's tracks if some are missing.
pub(super) fn album_message(title: &str, dir: &Path, saved: usize, total: usize) -> String {
    if saved >= total {
        format!("“{title}” downloaded: {} ({saved} mp3 track(s))", dir.display())
    } else {
        format!("“{title}” partly downloaded: {} ({saved} of {total} track(s), details in the terminal)", dir.display())
    }
}

/// Sentence added to the end message of an album that is on disk but could not be recorded in the download index.
pub(super) fn index_note(cause: &str) -> String {
    format!(" It was not added to the download index ({cause}): download it again to repair that.")
}

/// Downloads the album of page `url` into `root`: reads the page (with the `identity` cookie if logged in), then writes tracks,
/// cover and info. `report` receives the progress label: “Artist – Album” once the page is read, then
/// “… (track n/N)” before each track. A requested stop (`stop`) is taken into account between two tracks (`DownloadCancelled`).
/// Returns the album and the write report (folder, tracks obtained and failed). Called from a background thread.
fn download_one(
    url: &str,
    identity: Option<&str>,
    root: &Path,
    report: &dyn Fn(String),
    stop: &AtomicBool,
) -> anyhow::Result<(Album, offline::DownloadedAlbum)> {
    let album = bandcamp::fetch_album_auth(url, identity)?;
    let name = format!("{} – {}", album.info.artist, album.info.title);
    report(name.clone());
    let downloaded = offline::download_album_with(&album, root, &mut |n, total| {
        report(format!("{name} (track {n}/{total})"));
        !stop.load(Ordering::Relaxed)
    })?;
    Ok((album, downloaded))
}

/// Background thread: downloads the albums one after the other (a single one for a single album). Stops on request (`stop`, checked
/// between two tracks: the interrupted album is not written) or after `BATCH_MAX_FAILS` consecutive failures; a permanently
/// inaccessible page (404, album removed…) does not count as an outage. `force`: see `start_download`. Without `force`, an album present
/// in any reading root (`offline_roots`, read here: background thread) is skipped.
pub(super) fn run_batch(
    urls: Vec<String>,
    identity: Option<String>,
    root: PathBuf,
    stop: Arc<AtomicBool>,
    force: bool,
    ev_tx: async_channel::Sender<Event>,
) {
    let total = urls.len();
    let roots = offline::offline_roots();
    // The summary goes out when the guard is dropped, even after a panic (cause “internal error” as long as the loop
    // has not run to the end): the banner and the `downloading` lock are always released by `BatchDone`.
    let pessimistic = BatchSummary {
        downloaded: 0,
        skipped: 0,
        failed: 0,
        cancelled: false,
        aborted: Some(INTERNAL_ERROR.into()),
        partial: 0,
        unindexed: 0,
        failure: None,
        last_ok: None,
    };
    let mut summary = DoneGuard::new(&ev_tx, pessimistic, Event::BatchDone);
    let mut aborted: Option<String> = None;
    let (mut fails, mut last_error) = (0_u32, None::<String>);
    for (i, url) in urls.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }
        if !force && (offline::is_downloaded(url, &root) || roots.iter().any(|r| offline::is_downloaded(url, r))) {
            summary.skipped += 1;
            continue;
        }
        let _ = ev_tx.send_blocking(Event::BatchProgress { index: i + 1, total, label: url.clone() });
        let report = |label: String| {
            let _ = ev_tx.send_blocking(Event::BatchProgress { index: i + 1, total, label });
        };
        let result = (|| -> anyhow::Result<(String, bool, bool)> {
            let (album, dl) = download_one(url, identity.as_deref(), &root, &report, &stop)?;
            let mut message = album_message(&album.info.title, &dl.dir, dl.saved, album.tracks.len());
            if let Some(cause) = &dl.index_error {
                message.push_str(&index_note(cause)); // on disk: a success, but one the person must hear about
            }
            Ok((message, !dl.failed.is_empty(), dl.index_error.is_some()))
        })();
        match result {
            Ok((message, partial, unindexed)) => {
                fails = 0;
                summary.downloaded += 1;
                summary.partial += usize::from(partial);
                summary.unindexed += usize::from(unindexed);
                summary.last_ok = Some(message);
            }
            Err(e) if e.downcast_ref::<offline::DownloadCancelled>().is_some() => {
                summary.cancelled = true; // interrupted album: neither downloaded nor failed
                break;
            }
            Err(e) => {
                let msg = err_text(e);
                eprintln!("[batch] {url}: {msg}");
                summary.failed += 1;
                summary.failure = Some(msg.clone());
                if !is_permanent_page_error(&msg) {
                    fails += 1;
                    last_error = Some(msg);
                }
                if fails >= BATCH_MAX_FAILS {
                    aborted = last_error.take();
                    break;
                }
            }
        }
        if i + 1 < total {
            bandcamp::bulk_pause(); // discreet: Bandcamp limits the volume of requests (pointless after the last album)
        }
    }
    summary.aborted = aborted; // normal end: the summary is sent when `summary` is dropped
}
