//! Explorer result rows: factory (`build_result_factory`), empty row (`build_result_row`) and binding to an `ExplorerRow`
//! (`bind_result_row`). Shared with the Feed tab, whose rows are also `ExplorerRow`s.

use crate::prelude::*;

/// Context menu target for the row `item`: an album, a track or an artist (whose albums are looked up
/// when the action is chosen, see `RowTarget::RemoteArtist`). `None` without a usable Bandcamp address.
fn xtarget_of(item: &gtk::ListItem) -> Option<RowTarget> {
    let obj = item.item().and_downcast::<glib::BoxedAnyObject>()?;
    let r = obj.borrow::<ExplorerRow>();
    if !bandcamp::is_https(&r.url) {
        return None;
    }
    Some(if r.kind == ItemKind::Artist {
        RowTarget::RemoteArtist { name: r.title.clone(), url: r.url.clone() }
    } else {
        RowTarget::Album { url: r.url.clone(), title: r.title.clone() }
    })
}

/// Factory of the result rows: cover | title + subtitle | ▶ | ⋮, right click on the row. Shared with the Feed tab
/// (`feed_page/`), whose rows are `ExplorerRow`s.
pub(crate) fn build_result_factory(covers: &Rc<CoverCache>, row_menu: &RowMenu, play_row: &PlayRow) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(glib::clone!(
        #[strong]
        row_menu,
        #[strong]
        play_row,
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let row = build_result_row(item, &row_menu, &play_row);
            check_row_layout(RowParts::from_row(&row).is_some(), "Explorer result row");
            item.set_child(Some(&row));
        }
    ));
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            bind_result_row(item, &covers);
        }
    });
    factory.connect_unbind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            if let Some(parts) = item.child().and_downcast::<gtk::Box>().and_then(|row| RowParts::from_row(&row)) {
                covers.show(&parts.img, None);
            }
        }
    });
    factory
}

/// The widgets of a result row that `bind_result_row` and the `unbind` of the factory use, found again in the row built by
/// `build_result_row`.
struct RowParts {
    img: gtk::Image,
    title: gtk::Label,
    sub: gtk::Label,
    play_btn: gtk::Button,
    /// The ⋮ button (shown only for a playable page, like ▶).
    more: gtk::Widget,
}

impl RowParts {
    /// Finds the widgets of a row built by `build_result_row` (`None` if the structure does not match). The order of the children is the
    /// contract with `build_result_row`: cover, (title, subtitle), ▶, ⋮. The `setup` of the factory checks it on the row it builds.
    fn from_row(row: &gtk::Box) -> Option<RowParts> {
        let img = row.first_child().and_downcast::<gtk::Image>()?;
        let txt = img.next_sibling().and_downcast::<gtk::Box>()?;
        let title = txt.first_child().and_downcast::<gtk::Label>()?;
        let sub = title.next_sibling().and_downcast::<gtk::Label>()?;
        let play_btn = txt.next_sibling().and_downcast::<gtk::Button>()?;
        let more = play_btn.next_sibling()?;
        Some(RowParts { img, title, sub, play_btn, more })
    }
}

/// Empty result row: cover, title and subtitle, ▶, ⋮ and right click. `item` is used to re-read the row on click
/// (the GTK row is recycled); `bind_result_row` fills it.
fn build_result_row(item: &gtk::ListItem, row_menu: &RowMenu, play_row: &PlayRow) -> gtk::Box {
    let (img, txt) = row_text();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(6);
    row.set_margin_bottom(6);
    row.set_margin_start(10);
    row.set_margin_end(12);
    row.append(&img);
    row.append(&txt);
    // ▶: plays the album / track, or all of an artist's albums (as in Collection and Wishlist).
    // The row is re-read on click (the GTK row is recycled).
    // The tooltip is set again on each binding (`bind_result_row`); this one is only the starting value.
    let play_btn = flat_icon_button("media-playback-start-symbolic", "Play");
    play_btn.set_valign(gtk::Align::Center);
    let weak = item.downgrade();
    play_btn.connect_clicked(glib::clone!(
        #[strong]
        play_row,
        move |_| {
            let Some(item) = weak.upgrade() else { return };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let (kind, url, title) = {
                let r = obj.borrow::<ExplorerRow>();
                (r.kind, r.url.clone(), r.title.clone())
            };
            let action = play_row.hook();
            if let (Some(f), true) = (action, bandcamp::is_https(&url)) {
                f(kind, url, title);
            }
        }
    ));
    row.append(&play_btn);
    // ⋮: context menu (play, add to the queue, local playlist, download, open on Bandcamp;
    // for an artist, all their albums).
    let more_btn = flat_icon_button("view-more-symbolic", "Actions (or right click on the row)");
    more_btn.set_valign(gtk::Align::Center);
    let weak = item.downgrade();
    more_btn.connect_clicked(glib::clone!(
        #[strong]
        row_menu,
        move |b| {
            let Some(item) = weak.upgrade() else { return };
            let Some(target) = xtarget_of(&item) else { return };
            let menu = row_menu.hook();
            if let Some(f) = menu {
                f(b.upcast_ref::<gtk::Widget>(), None, b, target);
            }
        }
    ));
    row.append(&more_btn);
    // Right click anywhere on the row: same menu, opened at the clicked point.
    let right_click = gtk::GestureClick::builder().button(3).build();
    let weak = item.downgrade();
    right_click.connect_pressed(glib::clone!(
        #[strong]
        row_menu,
        #[strong]
        more_btn,
        move |g, _, x, y| {
            let Some(item) = weak.upgrade() else { return };
            let Some(target) = xtarget_of(&item) else { return };
            let Some(widget) = g.widget() else { return };
            let menu = row_menu.hook();
            if let Some(f) = menu {
                g.set_state(gtk::EventSequenceState::Claimed);
                f(&widget, Some((x as i32, y as i32)), &more_btn, target);
            }
        }
    ));
    row.add_controller(right_click);
    row
}

/// Fills a row created by `build_result_row` with the result `item` (texts, ▶ / ⋮ depending on whether the page is playable, cover).
fn bind_result_row(item: &gtk::ListItem, covers: &CoverCache) {
    let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
    let Some(parts) = item.child().and_downcast::<gtk::Box>().and_then(|row| RowParts::from_row(&row)) else { return };
    let RowParts { img, title, sub, play_btn, more } = parts;
    let r = obj.borrow::<ExplorerRow>();
    let playable = bandcamp::is_https(&r.url);
    play_btn.set_visible(playable);
    play_btn.set_tooltip_text(Some(if r.kind == ItemKind::Artist { "Play all of this artist's albums" } else { "Play" }));
    more.set_visible(playable); // menu for albums, tracks and artists
    title.set_label(&r.title);
    sub.set_label(&r.sub);
    covers.show(&img, r.art.as_deref());
}
