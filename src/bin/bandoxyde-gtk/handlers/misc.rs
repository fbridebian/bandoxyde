//! Errors, notifications, downloads, Explorer, Feed, local playlists and covers.

use crate::prelude::*;

/// Errors, notifications, Explorer, local playlists and covers.
pub(super) fn on_misc(ui: &Ui, act: &Actions, ev: Event) {
    let Ui { toasts, covers, pages: PageViews { explorer_view, .. }, download: DownloadState { downloading, batch_banner, .. }, .. } = ui;
    let Actions { rebuild_albums, rebuild_playlists, request, load_artist, .. } = act;
    match ev {
        Event::Error(msg) | Event::Info(msg) => {
            toasts.add_toast(toast(&msg));
        }
        Event::Wishlisted { added, url, result } => {
            match result {
                Ok(title) if added => {
                    toasts.add_toast(toast(&format!("“{title}” added to your wishlist.")));
                    request(ListKind::Wishlist, false); // the Wishlist tab picks up the new item
                }
                Ok(title) => {
                    // Removal: it is also removed from the displayed list (the disk cache already was, by the thread).
                    ui.pages.wish_view.remove_url(&url);
                    update_status(&ui.pages.wish_view);
                    toasts.add_toast(toast(&format!("“{title}” removed from your wishlist.")));
                }
                Err(msg) => {
                    let what = if added { "Adding to the wishlist" } else { "Removing from the wishlist" };
                    toasts.add_toast(toast(&format!("{what} failed: {msg}")));
                }
            }
            sync_header_buttons(ui); // also re-enables the ♥ (disabled during the request)
        }
        Event::BatchProgress { index, total, label } => {
            batch_banner.set_title(&progress_title(index, total, &label));
        }
        Event::BatchDone(summary) => {
            batch_banner.set_revealed(false);
            downloading.set(false);
            if summary.downloaded > 0 {
                rebuild_albums(); // Downloads tab up to date
            }
            toasts.add_toast(toast(&summary.message()));
        }
        Event::DownloadDirChanged(result) => {
            if result.is_ok() {
                rebuild_albums(); // the folder changed: Downloads tab up to date
            }
            let (Ok(msg) | Err(msg)) = result; // a toast is a sentence of its own: no “Error: ” prefix (CLAUDE.md, “Conventions”)
            toasts.add_toast(toast(&msg));
        }
        Event::ArtistUrls { name, result } => match result {
            Ok(urls) if !urls.is_empty() => load_artist(name, urls),
            Ok(_) => toasts.add_toast(toast(&format!("No album found for “{name}”."))),
            Err(msg) => toasts.add_toast(toast(&msg)),
        },
        Event::Feed { generation, page, append } => {
            // Response of a read launched before a logout: dropped.
            if !ui.pages.feed_view.generation.is_current(generation) {
                return;
            }
            ui.pages.feed_view.set_loading(false);
            match page {
                Ok(page) => ui.pages.feed_view.show_page(page, append),
                Err(msg) => toasts.add_toast(toast(&format!("Feed: {msg}"))),
            }
        }
        // Answer of an older request (a newer search, artist view or discover was started since): ignored.
        Event::Explorer { generation, .. } if !explorer_view.request_gen.is_current(generation) => {}
        Event::Explorer { mode, page, result, append, artist, .. } => on_explorer(ui, mode, page, result, append, artist),
        Event::Places { query, result } => {
            // Stale response (the text changed since the request): ignored.
            if explorer_view.loc.text().trim() != query {
                return;
            }
            match result {
                Ok(places) => fill_places(explorer_view, places),
                Err(msg) => toasts.add_toast(toast(&msg)),
            }
        }
        Event::Local(result) => {
            if result.is_ok() {
                rebuild_playlists(); // an error changed nothing: nothing to re-read
            }
            let (Ok(msg) | Err(msg)) = result; // a toast is a sentence of its own: no “Error: ” prefix (CLAUDE.md, “Conventions”)
            toasts.add_toast(toast(&msg));
        }
        Event::LocalPlaylists { generation, result } => {
            // A more recent read is on its way: this one is stale.
            if !ui.pages.pl_view.local_gen.is_current(generation) {
                return;
            }
            match result {
                Ok(playlists) => ui.pages.pl_view.replace_local(playlists),
                Err(e) => toasts.add_toast(toast(&format!("Local playlists unreadable: {e}"))),
            }
        }
        Event::OfflineAlbumsChanged(result) => {
            rebuild_albums(); // even after an error: a batch deletion may have partly succeeded
            let (Ok(msg) | Err(msg)) = result; // a toast is a sentence of its own: no “Error: ” prefix (CLAUDE.md, “Conventions”)
            toasts.add_toast(toast(&msg));
        }
        Event::OfflineAlbums { albums, dir, downloaded } => {
            ui.pages.offline_view.show(albums, dir, downloaded);
            // Every change to the downloaded albums (download, deletion, other folder) goes through here:
            // the header's download button follows.
            sync_header_buttons(ui);
        }
        Event::Cover(url, bytes) => covers.arrived(url, bytes),
        Event::CoverFailed(url) => covers.failed(&url),
        _ => {}
    }
}

/// Explorer results (search, discover, an artist's view): visible filters, store rows, status.
fn on_explorer(ui: &Ui, mode: ExplorerMode, page: u32, result: Result<(Vec<ExplorerRow>, u64), String>, append: bool, artist: bool) {
    // Update deferred to idle: avoids modifying the view during the
    // presentation of a frame (Gdk “discarded frame” warning on tab change).
    let Ui { toasts, pages: PageViews { explorer_view, .. }, explorer: ExplorerState { discover_next_page, .. }, .. } = ui.clone();
    glib::idle_add_local_once(move || {
        explorer_view.filters.set_visible(mode == ExplorerMode::Discover);
        // All / Artists / Albums / Tracks filter: for any search. An artist's view has no
        // “Artists” button (it only lists albums and tracks): if it was active, back to “All”.
        explorer_view.artist_view.set(artist && mode == ExplorerMode::Search);
        explorer_view.kind_bar.set_visible(mode == ExplorerMode::Search);
        explorer_view.kind_row.set_visible(mode == ExplorerMode::Search);
        for (k, b) in &explorer_view.kind_btns {
            if *k == Some(ItemKind::Artist) {
                b.set_visible(!explorer_view.artist_view.get());
            }
        }
        if explorer_view.artist_view.get() && explorer_view.kind_mode.get() == Some(ItemKind::Artist) {
            explorer_view.kind_btns[0].1.set_active(true);
        }
        explorer_view.kind_filter.changed(gtk::FilterChange::Different);
        match result {
            Ok((rows, total)) => {
                let wrap = |items: Vec<ExplorerRow>| items.into_iter().map(glib::BoxedAnyObject::new).collect::<Vec<_>>();
                if append {
                    let at = explorer_view.store.n_items();
                    explorer_view.store.splice(at, 0, &wrap(rows));
                } else {
                    explorer_view.store.splice(0, explorer_view.store.n_items(), &wrap(rows));
                }
                discover_next_page.set(page);
                let n = explorer_view.store.n_items();
                // discover_web gives no total: “unknown” (pages remain) or 0 (finished).
                let total_unknown = total == discover::TOTAL_UNKNOWN || (total == 0 && n > 0);
                explorer_view.status.set_label(&match mode {
                    ExplorerMode::Search => search_status(&explorer_view.store, &explorer_view.shown),
                    ExplorerMode::Discover if total_unknown => format!("{n} shown"),
                    ExplorerMode::Discover => format!("{n} shown of {total}"),
                });
                explorer_view.more_btn.set_visible(mode == ExplorerMode::Discover && (n as u64) < total);
            }
            Err(msg) => {
                explorer_view.status.set_label(&format!("Error: {msg}"));
                toasts.add_toast(toast(&msg));
            }
        }
    });
}
