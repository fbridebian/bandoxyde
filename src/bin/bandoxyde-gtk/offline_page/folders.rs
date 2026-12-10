//! Downloads tab, actions on album folders: play and add to the queue (from disk), open the folder,
//! delete from disk (with confirmation).

use crate::prelude::*;
use std::path::{Path, PathBuf};

/// Reads from disk (background thread) the albums of `dirs` and makes one of them: as is if there is only one, otherwise a queue merged
/// under `name` (all of an artist's albums). An unreadable album is skipped; none readable: the last one's error.
fn read_dirs(name: &str, dirs: &[PathBuf]) -> Result<Album, String> {
    let mut albums = vec![];
    let mut last_err = None;
    for d in dirs {
        match offline::album_from_dir(d) {
            Ok(a) => albums.push(a),
            Err(e) => last_err = Some(err_text(e)),
        }
    }
    if dirs.len() == 1 && albums.len() == 1 {
        return Ok(albums.remove(0));
    }
    offline::combine_albums(name, albums).ok_or_else(|| last_err.unwrap_or_else(|| "no readable album".into()))
}

/// Loads albums from disk, in the background, and sends the result in the event built by `wrap`
/// (`Event::Tracks` to play, `Event::Queue` to add to the queue). A failure becomes an error message.
fn load_dirs(ev_tx: &async_channel::Sender<Event>, name: String, dirs: Vec<PathBuf>, wrap: fn(Result<Album, String>) -> Event) {
    spawn_event(ev_tx, move || match read_dirs(&name, &dirs) {
        Ok(album) => wrap(Ok(album)),
        Err(msg) => Event::Error(msg),
    });
}

/// Plays albums from disk (a single album, or all of an artist's merged into one queue under `name`).
pub(crate) fn play_dirs(ev_tx: &async_channel::Sender<Event>, name: String, dirs: Vec<PathBuf>) {
    load_dirs(ev_tx, name, dirs, Event::Tracks);
}

/// Adds albums from disk to the end of the current queue, without replacing it.
pub(crate) fn enqueue_dirs(ev_tx: &async_channel::Sender<Event>, name: String, dirs: Vec<PathBuf>) {
    load_dirs(ev_tx, name, dirs, Event::Queue);
}

/// Asks for confirmation (`Destructive` dialog), then runs `job` in a background thread: the event it returns
/// (`Event::OfflineAlbumsChanged`) shows a message and rebuilds the list. `job` is cloned on each confirmation (the dialog
/// may receive several), hence `Clone`.
fn confirm_delete(
    window: &gtk::Window,
    ev_tx: &async_channel::Sender<Event>,
    heading: &str,
    body: &str,
    action: &str,
    job: impl Fn() -> Event + Clone + Send + 'static,
) {
    let ev_tx = ev_tx.clone();
    confirm_dialog(window, heading, body, action, adw::ResponseAppearance::Destructive, move || spawn_event(&ev_tx, job.clone()));
}

/// Asks for confirmation, then deletes from disk the album downloaded in `dir` (in the background).
/// The result arrives through `Event::OfflineAlbumsChanged`, which shows a message and rebuilds the list.
pub(crate) fn confirm_delete_album(window: &gtk::Window, ev_tx: &async_channel::Sender<Event>, title: &str, dir: &Path) {
    let body = format!(
        "“{title}” and its mp3 files will be erased from disk ({}). This cannot be undone; you can always download it again later.",
        dir.display()
    );
    let (title, dir) = (title.to_string(), dir.to_path_buf());
    confirm_delete(window, ev_tx, "Delete this album?", &body, "Delete", move || {
        let r = offline::delete_album(&dir, &offline::offline_roots()).map(|()| format!("“{title}” deleted from disk.")).map_err(err_text);
        Event::OfflineAlbumsChanged(r)
    });
}

/// Opens the folder `dir` in the file manager (the default application for folders). `window`: parent window.
pub(crate) fn open_folder(window: Option<&gtk::Window>, ev_tx: &async_channel::Sender<Event>, dir: &Path) {
    let ev_tx = ev_tx.clone();
    let file = gtk::gio::File::for_path(dir);
    gtk::FileLauncher::new(Some(&file)).launch(window, None::<&gtk::gio::Cancellable>, move |res| {
        if res.is_err() {
            let _ = ev_tx.try_send(Event::Error("Cannot open the folder in the file manager.".into()));
        }
    });
}

/// Asks for confirmation, then deletes from disk all of the artist's downloaded albums (in the background).
/// The result arrives through `Event::OfflineAlbumsChanged`, which shows a message and rebuilds the list.
pub(crate) fn confirm_delete_artist(window: &gtk::Window, ev_tx: &async_channel::Sender<Event>, artist: &str, dirs: &[PathBuf]) {
    let body = format!(
        "The {} downloaded album(s) by “{artist}” and their mp3 files will be erased from disk. \
         This cannot be undone; you can always download them again later.",
        dirs.len()
    );
    let (artist, dirs) = (artist.to_string(), dirs.to_vec());
    confirm_delete(window, ev_tx, "Delete this artist's albums?", &body, "Delete all", move || {
        let (deleted, errors) = offline::delete_albums(&dirs, &offline::offline_roots());
        let r = if errors.is_empty() {
            Ok(format!("{deleted} album(s) by “{artist}” deleted from disk."))
        } else {
            let failed = errors.len();
            Err(format!("{deleted} album(s) by “{artist}” deleted, {failed} failed: {}", errors.join("; ")))
        };
        Event::OfflineAlbumsChanged(r)
    });
}
