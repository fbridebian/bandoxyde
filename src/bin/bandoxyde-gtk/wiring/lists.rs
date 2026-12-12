//! Wiring of the list pages: Collection and Wishlist, Downloads, Playlists.

use crate::prelude::*;

/// Reads in the background the missing locations or tags (`sync`: `sync_locations` or `sync_tags`) when `entry` changes.
/// Same debounce as the refiltering: the read only starts once typing has ended. Shared with the Feed tab (`wire_feed`).
pub(super) fn connect_debounced_sync(
    entry: &gtk::Entry,
    ui: &Ui,
    sync: fn(&ListView, &ListView, &FeedView, &async_channel::Sender<Event>),
) {
    let Ui { ev_tx, pages: PageViews { col_view, wish_view, feed_view, .. }, .. } = ui.clone();
    let debounce = Debounce::default();
    entry.connect_changed(glib::clone!(
        #[strong]
        col_view,
        #[strong]
        wish_view,
        #[strong]
        feed_view,
        #[strong]
        ev_tx,
        move |_| {
            debounce.call(
                FILTER_DEBOUNCE,
                glib::clone!(
                    #[strong]
                    col_view,
                    #[strong]
                    wish_view,
                    #[strong]
                    feed_view,
                    #[strong]
                    ev_tx,
                    move || {
                        sync(&col_view, &wish_view, &feed_view, &ev_tx);
                    }
                ),
            );
        }
    ));
}

/// Collection and Wishlist: refresh and click on a row.
pub(crate) fn wire_lists(ui: &Ui, act: &Actions) {
    let ui = ui.clone(); // owned value: `glib::clone!` does not apply to a reference
    spawn_event(&ui.ev_tx, || Event::CachesLoaded(read_cached_tables())); // locations and tags of the disk cache, off the GTK thread
    let Ui { pages: PageViews { col_view, wish_view, .. }, .. } = ui.clone();
    let Actions { load_url, load_artist, request, .. } = act.clone();
    let row_menu = make_row_menu(&ui, act); // context menu (right click / ⋮) of the rows
    for lv in [col_view, wish_view] {
        let kind = lv.kind;
        lv.row_menu.set_hook(row_menu.clone());
        // ▶ button of the artist rows.
        lv.play_artist.set_hook(load_artist.clone());
        // “Location” and “Tag” fields: missing values are read in the background (see `sync_locations` and `sync_tags`).
        // These handlers are connected after those of `build_list_page`, which have already updated the query.
        connect_debounced_sync(&lv.loc, &ui, sync_locations);
        connect_debounced_sync(&lv.tag, &ui, sync_tags);
        lv.refresh_btn.connect_clicked(glib::clone!(
            #[strong]
            request,
            move |_| request(kind, true)
        ));
        if kind == ListKind::Collection {
            lv.dl_btn.connect_clicked(glib::clone!(
                #[strong]
                ui,
                #[strong]
                lv,
                move |_| download_displayed(&ui, &lv)
            ));
        }
        lv.view.connect_activate(glib::clone!(
            #[strong]
            lv,
            #[strong]
            load_url,
            move |_, pos| {
                let Some(row) = lv.selection.item(pos).and_downcast::<gtk::TreeListRow>() else { return };
                if row.depth() == 0 {
                    row.set_expanded(!row.is_expanded()); // artist: expand / collapse
                    return;
                }
                let Some(obj) = row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
                let url = match &*obj.borrow::<Node>() {
                    Node::Item(it) => it.url.clone(),
                    Node::Group(_) => None,
                };
                if let Some(u) = url {
                    load_url(u);
                }
            }
        ));
    }
}

/// Downloads tab: context menu of the rows (right click, ⋮) and “Change…” button of the download folder.
pub(crate) fn wire_offline(ui: &Ui) {
    let ui = ui.clone(); // owned value: `glib::clone!` does not apply to a reference
    let offline_view = ui.pages.offline_view.clone();
    offline_view.menu.set_hook(make_offline_menu(&ui));
    offline_view.change_btn.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |_| choose_download_dir(&ui)
    ));
}

/// Playlists tab: refresh and pagination of the account's playlists, click on a row (local or account playlist), creation
/// of a local playlist and actions of their rows (see `local_playlists.rs`).
pub(crate) fn wire_playlists(ui: &Ui, act: &Actions) {
    let ui = ui.clone(); // owned value: `glib::clone!` does not apply to a reference
    let Ui { ev_tx, pages: PageViews { pl_view, .. }, .. } = ui.clone();
    let Actions { load_playlist, load_playlist_tracks, request_playlists, download_playlist, play_local, download_local, .. } = act.clone();
    pl_view.load_tracks.set_hook(load_playlist_tracks);
    pl_view.download_playlist.set_hook(download_playlist);
    pl_view.local_hook.set_hook(Rc::new(glib::clone!(
        #[strong]
        ui,
        move |action: LocalAction| handle_local_action(&ui, &download_local, action)
    )));
    pl_view.refresh_btn.connect_clicked(glib::clone!(
        #[strong]
        request_playlists,
        move |_| request_playlists(false)
    ));
    pl_view.more_btn.connect_clicked(glib::clone!(
        #[strong]
        request_playlists,
        move |_| request_playlists(true)
    ));
    // Click on a playlist (or on one of its tracks or entries): loads the playlist into the player. On a read error:
    // retry.
    pl_view.view.connect_activate(glib::clone!(
        #[strong]
        pl_view,
        #[strong]
        load_playlist,
        #[strong]
        play_local,
        move |_, pos| {
            let Some(row) = pl_view.tree.item(pos).and_downcast::<gtk::TreeListRow>() else { return };
            let Some(obj) = row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            if let PlNode::Failed { url, .. } = &*obj.borrow::<PlNode>() {
                pl_view.show_loading(url);
                return;
            }
            match play_target(&row) {
                Some(PlayTarget::Online(url)) if !url.is_empty() => load_playlist(url),
                Some(PlayTarget::Local(name)) => play_local(name),
                _ => {}
            }
        }
    ));
    // --- Creating a local playlist (“+” button of the top bar)
    let create_local: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[strong]
        pl_view,
        #[strong]
        ev_tx,
        move || {
            let name = pl_view.new_entry.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            pl_view.new_entry.set_text("");
            pl_view.create_menu.popdown();
            if !pl_view.shows_local() {
                pl_view.all_btn.set_active(true); // the new playlist must be visible, even if only the account's were displayed
            }
            let n = name.clone();
            run_local(&ev_tx, move || offline_playlists::create(&n), move |()| format!("Playlist “{name}” created"));
        }
    ));
    pl_view.create_btn.connect_clicked(glib::clone!(
        #[strong]
        create_local,
        move |_| create_local()
    ));
    pl_view.new_entry.connect_activate(move |_| create_local());
}
