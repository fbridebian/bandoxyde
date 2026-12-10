//! Wiring of the Feed tab: menu and ▶ of the rows, click on a row, filter, background reading of locations and tags, refresh,
//! “Load more” and reading on the tab's first opening.

use super::lists::connect_debounced_sync;
use crate::prelude::*;

/// Feed tab: everything is read-only (nothing is written to the account by the feed itself; the rows' menu keeps its
/// usual actions: play, add to the queue or to a local playlist, wishlist, download).
pub(crate) fn wire_feed(ui: &Ui, act: &Actions) {
    let Ui { pages: PageViews { feed_view, view_stack, .. }, .. } = ui.clone();
    let Actions { load_url, request_feed, .. } = act.clone();
    *feed_view.row_menu.borrow_mut() = Some(make_row_menu(ui, act));
    // ▶: stories are albums or tracks, never artists.
    let play_row: Rc<dyn Fn(ItemKind, String, String)> = Rc::new(glib::clone!(
        #[strong]
        load_url,
        move |_: ItemKind, url: String, _: String| load_url(url)
    ));
    *feed_view.play_row.borrow_mut() = Some(play_row);
    // Click on a row: playback.
    feed_view.view.connect_activate(glib::clone!(
        #[strong]
        feed_view,
        #[strong]
        load_url,
        move |_, pos| {
            if let Some(url) = feed_view.url_at(pos) {
                load_url(url);
            }
        }
    ));
    // “Location” and “Tag” fields: missing values are read in the background (see `sync_locations` and `sync_tags`, readers shared by
    // Collection, Wishlist and Feed). These handlers are connected after those of `build_feed_page`, which have already updated the query.
    connect_debounced_sync(&feed_view.loc, ui, sync_locations);
    connect_debounced_sync(&feed_view.tag, ui, sync_tags);
    for (filter, btn) in &feed_view.filter_btns {
        let filter = *filter;
        btn.connect_toggled(glib::clone!(
            #[strong]
            feed_view,
            move |b| {
                if b.is_active() {
                    feed_view.set_filter(filter);
                }
            }
        ));
    }
    feed_view.refresh_btn.connect_clicked(glib::clone!(
        #[strong]
        request_feed,
        move |_| request_feed(false)
    ));
    feed_view.more_btn.connect_clicked(glib::clone!(
        #[strong]
        request_feed,
        move |_| request_feed(true)
    ));
    // First opening of the tab: reading the feed. Without a session, `request_feed` does nothing (the tab is then hidden);
    // after an error, reopening the tab retries.
    view_stack.connect_visible_child_name_notify(glib::clone!(
        #[strong]
        feed_view,
        move |stack| {
            if stack.visible_child_name().is_some_and(|n| n.as_str() == TAB_FEED) && !feed_view.loaded.get() {
                request_feed(false);
            }
        }
    ));
}
