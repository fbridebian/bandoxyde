//! Window wiring: account, starting tab, header menu, download of the displayed album.

use crate::prelude::*;

/// Account entry of the menu (login / logout) and session check at startup.
pub(crate) fn wire_account(ui: &Ui) {
    let Ui { state, window, ev_tx, pages: PageViews { col_view, .. }, .. } = ui.clone();
    let HeaderMenu { account_btn, account_item, .. } = ui.menu.as_ref().clone();
    // Background readers of locations and tags: stopped as soon as “Log out” is clicked (see `Event::NoAccount`, which also stops them).
    let readers_stop = [col_view.locs.loc_read.stop.clone(), col_view.locs.tag_read.stop.clone()];
    // --- Account: header menu entry (login / logout) and check at startup
    account_item.connect_clicked(glib::clone!(
        #[strong]
        state,
        #[strong]
        window,
        #[strong]
        ev_tx,
        #[strong]
        readers_stop,
        move |_| {
            account_btn.popdown();
            if state.identity.borrow().is_none() {
                return show_login(&window, ev_tx.clone());
            }
            let who = state.fan.borrow().as_ref().map(|f| f.username.clone()).unwrap_or_default();
            confirm_dialog(
                &window,
                &format!("Logged in as “{who}”"),
                concat!(
                    "Logging out deletes the cookie saved on this computer, ",
                    "as well as the lists, tags, locations, album infos and covers kept in cache."
                ),
                "Log out",
                adw::ResponseAppearance::Destructive,
                glib::clone!(
                    #[strong]
                    ev_tx,
                    #[strong]
                    readers_stop,
                    move || {
                        for stop in &readers_stop {
                            stop.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        // Keyring (D-Bus: may wait for an unlock) and deletion of the account caches:
                        // never on the interface thread, or the window would freeze. A cookie that could not be
                        // deleted is reported (it would come back at the next launch); the session still ends anyway.
                        spawn_events(&ev_tx, |ev_tx| {
                            let cookie = secrets::delete();
                            library::clear();
                            if let Err(e) = cookie {
                                let _ = ev_tx.send_blocking(Event::Info(format!("Logged out, but {}", err_text(e))));
                            }
                            let _ = ev_tx.send_blocking(Event::NoAccount);
                        });
                    }
                ),
            );
        }
    ));
    spawn_event(&ev_tx, || match secrets::load() {
        None => Event::NoAccount,
        Some(id) => match Account::new(&id).fan() {
            Ok((fan, _)) => Event::Account(Ok(VerifiedAccount { fan, id, stored_in_file: None })),
            Err(e) => Event::Account(Err(format!("Bandcamp session refused ({e:#}). Log in again."))),
        },
    });
}

/// As soon as the displayed tab changes (click, shortcut, playing an album…), the starting tab is no longer to be chosen: see `pick_start_tab`.
pub(crate) fn wire_start_tab(ui: &Ui) {
    let Ui { start_tab_pending, pages: PageViews { view_stack, .. }, .. } = ui.clone();
    view_stack.connect_visible_child_name_notify(glib::clone!(
        #[strong]
        start_tab_pending,
        move |_| start_tab_pending.set(false)
    ));
}

/// “Keyboard shortcuts” and “About” entries of the header menu.
pub(crate) fn wire_menu(ui: &Ui) {
    let Ui { window, .. } = ui.clone();
    let HeaderMenu { account_btn, shortcuts_item, about_item, .. } = ui.menu.as_ref().clone();
    shortcuts_item.connect_clicked(glib::clone!(
        #[strong]
        account_btn,
        #[strong]
        window,
        move |_| {
            account_btn.popdown();
            show_shortcuts(&window);
        }
    ));
    about_item.connect_clicked(glib::clone!(
        #[strong]
        account_btn,
        #[strong]
        window,
        move |_| {
            account_btn.popdown();
            show_about(&window);
        }
    ));
}

/// mp3 download of the displayed album and download folder (header menu entry).
pub(crate) fn wire_downloads(ui: &Ui) {
    let ui = ui.clone(); // owned value: `glib::clone!` does not apply to a reference
    let Ui {
        queue: QueueView { album_header, .. },
        playback: PlaybackState { current_page_url, .. },
        download: DownloadState { batch_banner, batch_stop, .. },
        ..
    } = ui.clone();
    let HeaderMenu { account_btn, dir_item, .. } = ui.menu.as_ref().clone();
    // --- Download (single album or batch): the banner's button requests the stop (effective after the current track).
    batch_banner.connect_button_clicked(glib::clone!(
        #[strong]
        batch_banner,
        move |_| {
            batch_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            batch_banner.set_title("Cancelling after the current track…");
            batch_banner.set_button_label(None);
        }
    ));
    // --- Explorer: the ⤓ button downloads the displayed results (same confirmation and same banner as the other batches).
    // Two buttons, one action: the discover's (filters row) and the search's (All / Albums / Tracks row).
    for btn in [&ui.pages.explorer_view.dl_btn, &ui.pages.explorer_view.kind_dl_btn] {
        btn.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| download_explorer_results(&ui, &ui.pages.explorer_view)
        ));
    }
    // --- Download of the displayed album as mp3 (offline), into the download folder
    album_header.dl_btn.connect_clicked(glib::clone!(
        #[strong]
        current_page_url,
        #[strong]
        ui,
        move |_| {
            let url = current_page_url.borrow().clone();
            if bandcamp::page_kind(&url).is_none() {
                return;
            }
            download_page(&ui, url);
        }
    ));
    // --- mp3 download folder (header menu entry)
    dir_item.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |_| {
            account_btn.popdown();
            choose_download_dir(&ui);
        }
    ));
}
