//! Login, logout and session check.

use crate::prelude::*;

/// Chooses the starting tab at the first result of the session check: Collection if the session is valid, Explorer
/// otherwise (the Player tab is empty at startup). No effect if the person has already changed tab (see `wire_start_tab`),
/// for example by starting an album, and no effect on later results (manual login or logout).
fn pick_start_tab(ui: &Ui, connected: bool) {
    if ui.start_tab_pending.replace(false) {
        ui.pages.view_stack.set_visible_child_name(if connected { TAB_COLLECTION } else { TAB_EXPLORER });
    }
}

/// Shows (logged in) or hides (logged out) the Feed, Collection and Wishlist tabs. On logout, if one of them is displayed,
/// we first switch to Explorer. To call before `pick_start_tab`, which may target the Collection tab.
fn set_account_tabs(ui: &Ui, connected: bool) {
    let Ui { pages: PageViews { view_stack, feed_view, col_view, wish_view, .. }, .. } = ui;
    let children = [feed_view.root.clone().upcast::<gtk::Widget>(), col_view.root.clone().upcast(), wish_view.root.clone().upcast()];
    if !connected {
        let current = view_stack.visible_child();
        if current.is_some_and(|c| children.contains(&c)) {
            view_stack.set_visible_child_name(TAB_EXPLORER);
        }
    }
    for child in &children {
        view_stack.page(child).set_visible(connected);
    }
}

/// Login, logout and session check.
pub(super) fn on_account(ui: &Ui, act: &Actions, ev: Event) {
    let Ui { toasts, state, window, tx, ev_tx, pages: PageViews { col_view, wish_view, pl_view, feed_view, view_stack, .. }, .. } = ui;
    let HeaderMenu { account_btn, account_item_label, account_status, .. } = ui.menu.as_ref();
    let Actions { request, request_playlists, request_feed, .. } = act;
    match ev {
        Event::ShowLogin => show_login(window, ev_tx.clone()),
        Event::NoAccount => {
            set_account_tabs(ui, false);
            pick_start_tab(ui, false);
            let _ = tx.send(Cmd::Identity(None));
            *state.identity.borrow_mut() = None;
            *state.fan.borrow_mut() = None;
            // Artist locations reveal the collection: background reader stopped, table emptied.
            col_view.locs.loc_read.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            col_view.locs.map.borrow_mut().clear();
            col_view.locs.loc_read.failed.borrow_mut().clear();
            col_view.locs.tag_read.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            col_view.locs.tags.borrow_mut().clear();
            col_view.locs.tag_read.failed.borrow_mut().clear();
            for lv in [&col_view, &wish_view] {
                lv.clear();
                lv.syncing.set(false);
                update_status(lv);
            }
            feed_view.clear();
            pl_view.clear_online(); // local playlists stay displayed
            pl_view.syncing.set(false);
            *pl_view.next_cursor.borrow_mut() = None;
            pl_view.more_btn.set_visible(false);
            pl_view.set_session(false);
            account_btn.set_tooltip_text(Some("Menu"));
            account_item_label.set_label("Log in");
            account_status.set_visible(false);
        }
        Event::Account(Ok(VerifiedAccount { fan, id, stored_in_file })) => {
            set_account_tabs(ui, true);
            pick_start_tab(ui, true);
            let _ = tx.send(Cmd::Identity(Some(id.clone())));
            account_btn.set_tooltip_text(Some(&format!("Menu · logged in: {}", fan.username)));
            account_item_label.set_label("Log out");
            account_status.set_label(&format!("Logged in as “{}”", fan.username));
            account_status.set_visible(true);
            toasts.add_toast(toast(&format!("Logged in as “{}”", fan.username)));
            // Same message as `bandoxyde login`: the cookie is a secret, the person must know it is in a file.
            if let Some(path) = stored_in_file {
                toasts.add_toast(toast(&format!("Keyring unavailable: cookie saved in {} (readable only by your user).", path.display())));
            }
            *state.identity.borrow_mut() = Some(id);
            *state.fan.borrow_mut() = Some(fan);
            for lv in [&col_view, &wish_view] {
                lv.clear();
                request(lv.kind, false);
            }
            pl_view.clear_online();
            pl_view.set_session(true);
            request_playlists(false);
            // The feed is only read when the tab is opened (see `wire_feed`), except if it is already displayed (login from that tab).
            feed_view.clear();
            if view_stack.visible_child_name().is_some_and(|n| n.as_str() == TAB_FEED) {
                request_feed(false);
            }
        }
        Event::Account(Err(msg)) => {
            pick_start_tab(ui, false);
            toasts.add_toast(toast(&msg));
        }
        _ => {}
    }
}
