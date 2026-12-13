//! Collection, Wishlist, account playlists and the background readers of locations and tags.

use crate::prelude::*;

/// Background readers: artist locations and album tags (results, ends of reads, resuming the pending keys).
pub(super) fn on_bg_reads(ui: &Ui, ev: Event) {
    let Ui { toasts, ev_tx, pages: PageViews { col_view, wish_view, feed_view, .. }, .. } = ui;
    match ev {
        Event::CachesLoaded(tables) => {
            col_view.locs.merge_cached(tables);
            for lv in [col_view, wish_view] {
                if !lv.loc_query.borrow().is_empty() || !lv.tag_query.borrow().is_empty() {
                    // Unknown values were filtered out: the ones that just arrived can only add matches.
                    lv.filter.changed(gtk::FilterChange::LessStrict);
                }
                update_status(lv);
            }
            feed_view.loc_read();
            feed_view.tag_read();
        }
        Event::Location(origin, result) => {
            let locs = &col_view.locs; // same table for Collection and Wishlist
            match result {
                Ok(loc) => {
                    let raw = loc.unwrap_or_default();
                    let folded = text::fold(&raw);
                    locs.map.borrow_mut().insert(origin, (raw, folded));
                }
                Err(_) => {
                    locs.loc_read.failed.borrow_mut().insert(origin);
                }
            }
            for lv in [col_view, wish_view] {
                if !lv.loc_query.borrow().is_empty() {
                    // A location read can only add matches (unknown = filtered out): only the items
                    // that were dropped are re-evaluated.
                    lv.filter.changed(gtk::FilterChange::LessStrict);
                }
                update_status(lv);
            }
            feed_view.loc_read();
        }
        Event::Tags(url, result) => {
            let locs = &col_view.locs;
            match result {
                Ok(t) => {
                    locs.tags.borrow_mut().insert(url, fold_tags(&t));
                }
                Err(_) => {
                    locs.tag_read.failed.borrow_mut().insert(url);
                }
            }
            for lv in [col_view, wish_view] {
                if !lv.tag_query.borrow().is_empty() {
                    // Same principle as for locations: tags read only add matches.
                    lv.filter.changed(gtk::FilterChange::LessStrict);
                }
                update_status(lv);
            }
            feed_view.tag_read();
        }
        Event::TagsDone { aborted, last_error } => {
            col_view.locs.tag_read.busy.set(false);
            if aborted {
                let cause = last_error.map(|e| format!(" Last error: {e}.")).unwrap_or_default();
                let retry = "Edit the “Tag” field to retry.";
                toasts.add_toast(toast(&format!("Tag reading interrupted (network errors).{cause} {retry}")));
                col_view.locs.tag_read.failed.borrow_mut().clear();
            } else {
                sync_tags(col_view, wish_view, feed_view, ev_tx);
            }
            update_status(col_view);
            update_status(wish_view);
            feed_view.update_status();
        }
        Event::LocationsDone { aborted } => {
            col_view.locs.loc_read.busy.set(false);
            if aborted {
                toasts.add_toast(toast("Location reading interrupted (network errors). Edit the “Location” field to retry."));
                col_view.locs.loc_read.failed.borrow_mut().clear(); // the next attempt starts from scratch
            } else {
                // A “Location” field edited during the read may have left artists waiting.
                sync_locations(col_view, wish_view, feed_view, ev_tx);
            }
            update_status(col_view);
            update_status(wish_view);
            feed_view.update_status();
        }
        _ => {}
    }
}

/// Collection, Wishlist and account playlists.
pub(super) fn on_lists(ui: &Ui, ev: Event) {
    let Ui { toasts, state, offline_prefetched, pages: PageViews { col_view, wish_view, pl_view, .. }, .. } = ui;
    match ev {
        Event::ListMsg { kind, msg, account_generation } => {
            // Late message from a session already closed (logged out, even if another login followed): ignored.
            if state.identity.borrow().is_none() || library::generation() != account_generation {
                return;
            }
            let lv = if kind == ListKind::Collection { &col_view } else { &wish_view };
            match msg {
                Msg::Replace(items) => lv.replace_items(items),
                Msg::Insert { at, items } => lv.insert_items(at, items),
            }
            update_status(lv);
            // The collection may arrive after the displayed album: the “owned” icon must follow too.
            sync_header_buttons(ui);
        }
        Event::SyncDone { kind, result } => {
            let lv = if kind == ListKind::Collection { &col_view } else { &wish_view };
            lv.syncing.set(false);
            lv.refresh_btn.set_sensitive(true);
            update_status(lv);
            match result {
                Err(msg) => toasts.add_toast(toast(&msg)),
                Ok(()) => {
                    // Offline cache: after a successful sync, pre-downloads in the
                    // background the album infos + covers (once per session).
                    if !offline_prefetched.replace(true) {
                        if let Some((id, fan)) = session(state) {
                            spawn_save(move || {
                                library::prefetch_offline(Some(&id), fan.id, library::DEFAULT_PREFETCH_MAX);
                                Ok(())
                            });
                        }
                    }
                }
            }
        }
        Event::Playlists { page, append } => {
            // Late message from a session already closed: ignored.
            if state.identity.borrow().is_none() {
                return;
            }
            match page {
                Ok(PlaylistPage { items, next_cursor }) => {
                    if append {
                        pl_view.append_online(items);
                    } else {
                        pl_view.replace_online(items);
                    }
                    pl_view.more_btn.set_visible(next_cursor.is_some());
                    *pl_view.next_cursor.borrow_mut() = next_cursor;
                }
                Err(msg) => toasts.add_toast(toast(&msg)),
            }
            pl_view.syncing.set(false);
            pl_view.refresh_btn.set_sensitive(true);
            update_playlist_status(pl_view);
        }
        Event::PlaylistTracks { url, result } => pl_view.fill_tracks(&url, result),
        Event::PlaylistAlbums(result) => match result {
            Ok((title, urls)) => download_playlist_albums(ui, &format!("the playlist “{title}”"), urls),
            Err(msg) => toasts.add_toast(toast(&msg)),
        },
        _ => {}
    }
}
