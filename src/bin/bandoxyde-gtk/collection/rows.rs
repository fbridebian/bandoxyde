//! List rows: context menu target and widget factory (level 0 = artist, level 1 = item).

use crate::prelude::*;

/// Context menu target for the row `item`: an album (or track), or all of an artist's items.
/// `None` if the row has no usable Bandcamp address.
fn target_of(item: &gtk::ListItem) -> Option<RowTarget> {
    let tree_row = item.item().and_downcast::<gtk::TreeListRow>()?;
    let obj = tree_row.item().and_downcast::<glib::BoxedAnyObject>()?;
    let node = obj.borrow::<Node>();
    let web = |u: &Option<String>| u.clone().filter(|u| bandcamp::is_https(u));
    match &*node {
        Node::Group(g) => {
            let urls: Vec<String> = g.items.iter().filter_map(|i| web(&i.url)).collect();
            (!urls.is_empty()).then(|| RowTarget::Artist { name: g.artist.clone(), urls })
        }
        Node::Item(it) => web(&it.url).map(|url| RowTarget::Album { url, title: it.title.clone() }),
    }
}

/// ▶ of the artist rows: plays all their albums. The row is re-read on click (the GTK row is recycled).
fn artist_play_button(item: &gtk::ListItem, play_artist: &PlayArtist) -> gtk::Button {
    let play_artist = play_artist.clone();
    let btn = flat_icon_button("media-playback-start-symbolic", "Play all of this artist's albums");
    btn.set_valign(gtk::Align::Center);
    let weak = item.downgrade();
    btn.connect_clicked(move |_| {
        let Some(item) = weak.upgrade() else { return };
        let Some(tree_row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
        let Some(obj) = tree_row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
        let (name, urls) = match &*obj.borrow::<Node>() {
            Node::Group(g) => (g.artist.clone(), g.items.iter().filter_map(|i| i.url.clone()).collect::<Vec<_>>()),
            Node::Item(_) => return,
        };
        let action = play_artist.hook();
        if let (Some(f), false) = (action, urls.is_empty()) {
            f(name, urls);
        }
    });
    btn
}

/// ⋮: context menu (play, add to the queue, local playlist, download, open on Bandcamp).
fn more_button(item: &gtk::ListItem, row_menu: &RowMenu) -> gtk::Button {
    let row_menu = row_menu.clone();
    let btn = flat_icon_button("view-more-symbolic", "Actions (or right click on the row)");
    btn.set_valign(gtk::Align::Center);
    let weak = item.downgrade();
    btn.connect_clicked(move |b| {
        let Some(item) = weak.upgrade() else { return };
        let Some(target) = target_of(&item) else { return };
        let menu = row_menu.hook();
        if let Some(f) = menu {
            f(b.upcast_ref::<gtk::Widget>(), None, b, target);
        }
    });
    btn
}

/// Right click anywhere on the row: same menu as `more_btn`, opened at the clicked point.
fn add_right_click_menu(expander: &gtk::TreeExpander, item: &gtk::ListItem, row_menu: &RowMenu, more_btn: &gtk::Button) {
    // Parameters received by reference: we own them before the closure (`glib::clone!` would clone the reference, see `CLAUDE.md`).
    let (row_menu, more_btn) = (row_menu.clone(), more_btn.clone());
    let right_click = gtk::GestureClick::builder().button(3).build();
    let weak = item.downgrade();
    right_click.connect_pressed(move |g, _, x, y| {
        let Some(item) = weak.upgrade() else { return };
        let Some(target) = target_of(&item) else { return };
        let Some(widget) = g.widget() else { return };
        let menu = row_menu.hook();
        if let Some(f) = menu {
            g.set_state(gtk::EventSequenceState::Claimed);
            f(&widget, Some((x as i32, y as i32)), &more_btn, target);
        }
    });
    expander.add_controller(right_click);
}

/// The widgets of a row that `bind_row` and `unbind_row` use, found again in the row built by `setup_row`.
struct RowParts {
    img: gtk::Image,
    title: gtk::Label,
    sub: gtk::Label,
    play: gtk::Image,
    play_btn: gtk::Button,
}

impl RowParts {
    /// Finds the widgets of a row built by `setup_row` (`None` if the structure does not match). The order of the children is the
    /// contract with `setup_row`: cover, (title, subtitle), play icon, ▶, ⋮. `setup_row` checks it on the row it builds.
    fn from_row(row: &gtk::Box) -> Option<RowParts> {
        let img = row.first_child().and_downcast::<gtk::Image>()?;
        let txt = img.next_sibling().and_downcast::<gtk::Box>()?;
        let play = txt.next_sibling().and_downcast::<gtk::Image>()?;
        let play_btn = play.next_sibling().and_downcast::<gtk::Button>()?;
        let title = txt.first_child().and_downcast::<gtk::Label>()?;
        let sub = title.next_sibling().and_downcast::<gtk::Label>()?;
        Some(RowParts { img, title, sub, play, play_btn })
    }
}

/// Builds the widgets of a row: [arrow] cover | title + subtitle | play icon | ▶ | ⋮. Their content comes from `bind_row`.
fn setup_row(item: &gtk::ListItem, play_artist: &PlayArtist, row_menu: &RowMenu) {
    let (img, txt) = row_text();
    let play = gtk::Image::from_icon_name("media-playback-start-symbolic");
    play.add_css_class("dim-label");
    let play_btn = artist_play_button(item, play_artist);
    let more_btn = more_button(item, row_menu);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(6);
    row.set_margin_bottom(6);
    row.set_margin_start(4);
    row.set_margin_end(4);
    row.append(&img);
    row.append(&txt);
    row.append(&play);
    row.append(&play_btn);
    row.append(&more_btn);
    check_row_layout(RowParts::from_row(&row).is_some(), "Collection / Wishlist row");
    let expander = gtk::TreeExpander::new();
    expander.set_child(Some(&row));
    add_right_click_menu(&expander, item, row_menu, &more_btn);
    item.set_child(Some(&expander));
}

/// Fills `item`'s row from its node: artist (cover of their last item, number of items) or item (title, kind).
fn bind_row(item: &gtk::ListItem, covers: &CoverCache) {
    let Some(tree_row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
    let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
    expander.set_list_row(Some(&tree_row));
    let Some(obj) = tree_row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
    let Some(parts) = expander.child().and_downcast::<gtk::Box>().and_then(|row| RowParts::from_row(&row)) else { return };
    let RowParts { img, title, sub, play, play_btn } = parts;
    let node = obj.borrow::<Node>();
    match &*node {
        Node::Group(g) => {
            let n = g.items.len();
            title.set_label(&g.artist);
            title.add_css_class("heading");
            sub.set_label(&format!("{n} {}", if n == 1 { "item" } else { "items" }));
            img.set_pixel_size(48);
            play.set_visible(false);
            play_btn.set_visible(true);
            covers.show(&img, g.cover.as_deref()); // downloaded only for the visible rows
        }
        Node::Item(it) => {
            title.set_label(&it.title);
            title.remove_css_class("heading");
            sub.set_label(it.kind.label());
            img.set_pixel_size(40);
            play.set_visible(true);
            play_btn.set_visible(false);
            covers.show(&img, it.art_url.as_deref());
        }
    }
}

/// Detaches the row from its node (the widget is recycled) and frees its cover.
fn unbind_row(item: &gtk::ListItem, covers: &CoverCache) {
    let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
    expander.set_list_row(None);
    if let Some(parts) = expander.child().and_downcast::<gtk::Box>().and_then(|row| RowParts::from_row(&row)) {
        covers.show(&parts.img, None);
    }
}

/// Row factory: [arrow] cover | title + subtitle | play icon. Level 0 = artist (cover of their last
/// item, number of items), level 1 = item (title, kind); a click on an item loads it.
pub(super) fn build_row_factory(covers: &Rc<CoverCache>, play_artist: &PlayArtist, row_menu: &RowMenu) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(glib::clone!(
        #[strong]
        play_artist,
        #[strong]
        row_menu,
        move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                setup_row(item, &play_artist, &row_menu);
            }
        }
    ));
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                bind_row(item, &covers);
            }
        }
    });
    factory.connect_unbind({
        let covers = covers.clone();
        move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                unbind_row(item, &covers);
            }
        }
    });
    factory
}
