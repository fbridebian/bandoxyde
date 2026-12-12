//! Menus of the Downloads tab rows: albums and artists already on disk (playback without network, folder, deletion).

use super::Menu;
use crate::prelude::*;
use std::path::PathBuf;

/// Entries of a downloaded album's menu: play and add to the queue (from disk), local playlist, download again (if tracks
/// are missing), open the folder, open on Bandcamp (page address, from the index) and delete from disk.
pub(super) fn fill_offline_album_menu(menu: &Menu<'_>, album: offline::OfflineAlbum) {
    let ui = menu.ui.clone(); // owned value: `glib::clone!` does not apply to a reference
    let Ui { ev_tx, window, .. } = ui.clone();
    let partial = album.is_partial();
    let offline::OfflineAlbum { page_url, dir, title, artist, .. } = album;
    menu.item(
        "Play",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            title,
            #[strong]
            dir,
            move || play_dirs(&ev_tx, title.clone(), vec![dir.clone()])
        ),
    );
    menu.item(
        "Add to the queue",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            title,
            #[strong]
            dir,
            move || enqueue_dirs(&ev_tx, title.clone(), vec![dir.clone()])
        ),
    );
    if bandcamp::page_kind(&page_url).is_some() {
        let label = format!("{artist} – {title}");
        menu.add_to_local_playlist(vec![page_url.clone()], &label);
    }
    if partial {
        menu.item(
            "Download again",
            glib::clone!(
                #[strong]
                ui,
                #[strong]
                page_url,
                move || download_page(&ui, page_url.clone())
            ),
        );
    }
    menu.item(
        "Open the folder",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            #[strong]
            dir,
            move || open_folder(Some(window.upcast_ref::<gtk::Window>()), &ev_tx, &dir)
        ),
    );
    // Not redundant with `open_in_browser`, which also refuses it: this test hides the entry (a `page_url` comes from `album.json`,
    // possibly on a shared folder), rather than showing one that can only fail.
    if bandcamp::is_https(&page_url) {
        menu.open_on_bandcamp(page_url);
    }
    menu.separator();
    menu.item(
        "Delete from disk…",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            move || confirm_delete_album(window.upcast_ref::<gtk::Window>(), &ev_tx, &title, &dir)
        ),
    );
}

/// Entries of the menu of an artist of the Downloads tab (all their downloaded albums): play, add to the queue, local playlist,
/// open their folder, open on Bandcamp and delete everything from disk.
pub(super) fn fill_offline_artist_menu(menu: &Menu<'_>, name: String, albums: Vec<offline::OfflineAlbum>) {
    let Ui { ev_tx, window, .. } = menu.ui.clone();
    let dirs: Vec<PathBuf> = albums.iter().map(|a| a.dir.clone()).collect();
    let urls: Vec<String> = albums.iter().map(|a| a.page_url.clone()).filter(|u| bandcamp::page_kind(u).is_some()).collect();
    menu.item(
        "Play all the albums",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            dirs,
            move || play_dirs(&ev_tx, name.clone(), dirs.clone())
        ),
    );
    menu.item(
        "Add to the queue",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            dirs,
            move || enqueue_dirs(&ev_tx, name.clone(), dirs.clone())
        ),
    );
    if !urls.is_empty() {
        let label = format!("{} album(s) by {name}", urls.len());
        menu.add_to_local_playlist(urls, &label);
    }
    // The artist's folder: the parent of their albums (the first one if the albums are spread over several folders).
    if let Some(parent) = dirs.first().and_then(|d| d.parent()).map(PathBuf::from) {
        menu.item(
            "Open the artist's folder",
            glib::clone!(
                #[strong]
                window,
                #[strong]
                ev_tx,
                move || open_folder(Some(window.upcast_ref::<gtk::Window>()), &ev_tx, &parent)
            ),
        );
    }
    // Same here: the entry is only offered when one of the albums has a usable page (see the album menu above).
    if let Some(first) = albums.iter().map(|a| a.page_url.as_str()).find(|u| bandcamp::is_https(u)) {
        let page = bandcamp::origin_of(first);
        menu.open_on_bandcamp(page);
    }
    menu.separator();
    menu.item(
        "Delete all the albums…",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            move || confirm_delete_artist(window.upcast_ref::<gtk::Window>(), &ev_tx, &name, &dirs)
        ),
    );
}
