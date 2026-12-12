//! All of the interface's mp3 downloads, into the configured download folder (`config::download_dir`):
//! - a single album (player header button, context menu): `download_page`. An album that is already downloaded first asks
//!   for confirmation (re-downloading replaces its files), whether it is in the configured folder or was left in an old one: it
//!   is then re-downloaded INTO its folder, without creating a second copy;
//! - a batch: `confirm_batch_download` (one confirmation), for all the albums of an artist (`confirm_artist_download`), the whole
//!   displayed Collection list (`download_displayed`), displayed Explorer results (`download_explorer_results`) or the
//!   albums of a playlist, local or account (`download_playlist_albums`). Albums already on disk (configured folder
//!   or old folder, see `offline::offline_roots`) are skipped;
//! - choosing the download folder: `choose_download_dir`.
//!
//! A single album and a batch follow the SAME path (`start_download` then `run_batch`, one album at a time in the background), hence the
//! same display: a banner at the top of the window with progress (album, then track) and a “Cancel” button (effective
//! after the current track, leaving nothing written for the interrupted album). Progress through `Event::BatchProgress`, end
//! through `Event::BatchDone`.
//!
//! Only one download (single or batch) at a time: `ui.download.downloading` serves as a lock, taken by `try_lock` and released by
//! the `Event::BatchDone` handler (see `handlers`). Reading the page and then writing to disk are
//! chained in one place only: `download_one`.
//!
//! Two files: `mod.rs` (here: entry points, confirmations, lock, banner) and `batch.rs` (background thread `run_batch`, `download_one`,
//! the `BatchSummary` summary).

mod batch;
#[cfg(test)]
mod tests;

use crate::prelude::*;
use batch::run_batch;
pub(crate) use batch::{progress_title, BatchSummary};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

/// Is a download already in progress (`ui.download.downloading`)? If so, warns the user. To call BEFORE opening a
/// confirmation dialog: no point asking for confirmation for a download that would be refused.
fn notify_if_busy(ui: &Ui) -> bool {
    if ui.download.downloading.get() {
        let _ = ui.ev_tx.try_send(Event::Info("A download is already in progress.".into()));
        return true;
    }
    false
}

/// Takes the `ui.download.downloading` lock: only one download at a time (single or batch). If another is already in progress,
/// warns the user and returns `false`.
fn try_lock(ui: &Ui) -> bool {
    if notify_if_busy(ui) {
        return false;
    }
    ui.download.downloading.set(true);
    true
}

/// Downloads the album of page `url` (album or track), entry point of all single-album downloads (header button,
/// context menu). Already downloaded, in the download folder or in an old one: asks for confirmation first,
/// since re-downloading replaces its files, and it happens in the root where the album is (no second copy).
pub(crate) fn download_page(ui: &Ui, url: String) {
    match ui.pages.offline_view.downloaded_page(&url) {
        None => start_download(vec![url], true, ui.pages.offline_view.download_dir(), ui),
        Some(page) => confirm_redownload(ui, url, page),
    }
}

/// Confirmation dialog for a re-download: “Download again” starts `start_download` in `page.root`.
fn confirm_redownload(ui: &Ui, url: String, page: offline::DownloadedPage) {
    if notify_if_busy(ui) {
        return;
    }
    let current = ui.pages.offline_view.download_dir();
    let mut body = format!("This album is already downloaded in {}. Downloading it again will replace its files.", page.dir.display());
    if page.root != current {
        body.push_str(&format!(" It stays in its current folder, which is no longer the download folder ({}).", current.display()));
    }
    let window = ui.window.clone();
    let ui = ui.clone();
    confirm_dialog(&window, "Album already downloaded", &body, "Download again", adw::ResponseAppearance::Suggested, move || {
        start_download(vec![url.clone()], true, page.root.clone(), &ui);
    });
}

/// Choice of the mp3 download folder (folder chooser): saved in ~/.config/bandoxyde/config.json.
/// Closing the chooser changes nothing.
pub(crate) fn choose_download_dir(ui: &Ui) {
    let dlg = gtk::FileDialog::builder()
        .title("mp3 download folder")
        .modal(true)
        .initial_folder(&gtk::gio::File::for_path(ui.pages.offline_view.download_dir()))
        .build();
    let ev_tx = ui.ev_tx.clone();
    dlg.select_folder(Some(&ui.window), None::<&gtk::gio::Cancellable>, move |res| {
        let Ok(file) = res else { return };
        let Some(p) = file.path() else { return };
        // Writing `config.json` (lock, fsync) happens in a thread: the result comes back through `Event::DownloadDirChanged`, a
        // success of which re-reads the Downloads tab (`Event::OfflineAlbums`), hence updates the folder kept in memory.
        spawn_event(&ev_tx, move || {
            Event::DownloadDirChanged(match bandoxyde::config::set_download_dir(&p) {
                Ok(()) => Ok(format!("Download folder: {}", p.display())),
                Err(e) => Err(err_text(e)), // the `Event::DownloadDirChanged` handler adds “Error: ”
            })
        });
    });
}

/// Starts the download of `urls` (album or track pages, without duplicates; a single one for a single album) in `root`
/// (the download folder, or the root of an album to re-download in place), with the progress banner. `force`:
/// also re-downloads albums already present (single album requested or confirmed); otherwise they are skipped, whether they are in `root`
/// or in another reading root. Refused if another download is in progress (rechecked here: it may have started
/// during the confirmation): the `downloading` lock also protects the banner.
fn start_download(urls: Vec<String>, force: bool, root: PathBuf, ui: &Ui) {
    if !try_lock(ui) {
        return;
    }
    ui.download.batch_stop.store(false, Ordering::Relaxed);
    let title = if urls.len() == 1 {
        "Download: reading the page…".to_string()
    } else {
        format!("Download: preparing {} album(s)…", urls.len())
    };
    ui.download.batch_banner.set_title(&title);
    ui.download.batch_banner.set_button_label(Some("Cancel"));
    ui.download.batch_banner.set_revealed(true);
    let identity = identity(&ui.state);
    let Ui { ev_tx, download: DownloadState { batch_stop: stop, .. }, .. } = ui.clone();
    thread::spawn(move || run_batch(urls, identity, root, stop, force, ev_tx));
}

/// Removes duplicates from `urls`, keeping the order.
fn dedup_urls(urls: Vec<String>) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    urls.into_iter().filter(|u| seen.insert(u.clone())).collect()
}

/// Text of a batch confirmation: `what` completes “The N …” (e.g. “album(s) by “X””).
fn batch_body(count: usize, what: &str, dir: &Path) -> String {
    format!(
        "The {count} {what} will be downloaded as mp3, one at a time, in the background, into the download folder ({}). \
         Albums already present (in this folder or an old download folder) are skipped. This may take a while, and Bandcamp may impose pauses. \
         You can cancel at any time from the banner at the top of the window.",
        dir.display()
    )
}

/// Entry point of every batch: removes duplicates, refuses if there is nothing to download or if a download is already in
/// progress, asks for confirmation (number of albums, folder, possible duration), then starts `start_download`. `heading` is
/// the dialog title; `what` completes “The N …” in its text.
fn confirm_batch_download(ui: &Ui, heading: &str, what: &str, urls: Vec<String>) {
    let urls = dedup_urls(urls);
    if urls.is_empty() {
        let _ = ui.ev_tx.try_send(Event::Info("No album to download.".into()));
        return;
    }
    if notify_if_busy(ui) {
        return;
    }
    let body = batch_body(urls.len(), what, &ui.pages.offline_view.download_dir());
    let window = ui.window.clone();
    let ui = ui.clone();
    confirm_dialog(&window, heading, &body, "Download", adw::ResponseAppearance::Suggested, move || {
        let root = ui.pages.offline_view.download_dir();
        start_download(urls.clone(), false, root, &ui);
    });
}

/// Downloads, after confirmation, the albums of an artist (menu of a list row or of the Explorer).
pub(crate) fn confirm_artist_download(ui: &Ui, artist: &str, urls: Vec<String>) {
    confirm_batch_download(ui, &format!("Download the albums by “{artist}”?"), &format!("album(s) by “{artist}”"), urls);
}

/// Downloads the items currently displayed in `lv` (the whole list if no filter), after confirmation.
pub(crate) fn download_displayed(ui: &Ui, lv: &ListView) {
    let urls: Vec<String> = list_entries(&lv.filtered).filter_map(|o| o.borrow::<ListEntry>().url.clone()).collect();
    confirm_batch_download(ui, "Download the list?", "item(s) of the displayed list (filters included)", urls);
}

/// Downloads, after confirmation, the albums and tracks displayed in the Explorer (search or discover results, Albums /
/// Tracks filter included). Artists are excluded: their albums are downloaded from their row's menu. Same path as
/// the Collection list (`download_displayed`): confirmation, refusal if a download is in progress, banner, summary.
pub(crate) fn download_explorer_results(ui: &Ui, explorer_view: &ExplorerView) {
    let urls: Vec<String> = (0..explorer_view.shown.n_items())
        .filter_map(|i| explorer_view.shown.item(i).and_downcast::<glib::BoxedAnyObject>())
        .filter_map(|o| {
            let r = o.borrow::<ExplorerRow>();
            if r.kind != ItemKind::Artist && bandcamp::is_https(&r.url) {
                Some(r.url.clone())
            } else {
                None
            }
        })
        .collect();
    let what = "album(s) or track(s) displayed in the Explorer (artists excluded)";
    confirm_batch_download(ui, "Download the results?", what, urls);
}

/// Downloads, after confirmation, the albums of a playlist (local or account). `what` designates it in the message
/// (“the playlist “X””); `urls`: album pages without duplicates (`offline_playlists::album_urls`, `Playlist::album_urls`).
pub(crate) fn download_playlist_albums(ui: &Ui, what: &str, urls: Vec<String>) {
    if urls.is_empty() {
        let _ = ui.ev_tx.try_send(Event::Info("No album to download in this playlist.".into()));
        return;
    }
    confirm_batch_download(ui, "Download the playlist's albums?", &format!("album(s) in {what}"), urls);
}
