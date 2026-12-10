//! Downloads tab, list rows: an artist's expandable group, an album's row, ⋮ button and right click.

use super::{album_subtitle, artist_subtitle, counted, AlbumGroup, AlbumRow};
use crate::prelude::*;

/// ⋮ button of a row: opens the menu of `target` under the button (see `make_offline_menu`).
fn more_button(menu: &OfflineMenu, target: OfflineTarget) -> gtk::Button {
    let menu = menu.clone();
    let btn = flat_icon_button("view-more-symbolic", "Actions (or right click on the row)");
    btn.set_valign(gtk::Align::Center);
    btn.connect_clicked(move |b| {
        let open = menu.borrow().clone();
        if let Some(open) = open {
            open(b.upcast_ref::<gtk::Widget>(), None, b, target.clone());
        }
    });
    btn
}

/// Right click on `row`: same menu as the `more` button, opened at the clicked point. `skip`: child rows of `row` whose click
/// does not concern it (an artist's albums, in their expandable row).
fn add_right_click(row: &impl IsA<gtk::Widget>, menu: OfflineMenu, more: gtk::Button, target: OfflineTarget, skip: Vec<gtk::Widget>) {
    let right_click = gtk::GestureClick::builder().button(3).build();
    right_click.connect_pressed(glib::clone!(
        #[strong]
        more,
        move |g, _, x, y| {
            let Some(widget) = g.widget() else { return };
            if let Some(hit) = widget.pick(x, y, gtk::PickFlags::DEFAULT) {
                if skip.iter().any(|s| hit == *s || hit.is_ancestor(s)) {
                    return;
                }
            }
            let open = menu.borrow().clone();
            if let Some(open) = open {
                g.set_state(gtk::EventSequenceState::Claimed);
                open(&widget, Some((x as i32, y as i32)), &more, target.clone());
            }
        }
    ));
    row.add_controller(right_click);
}

/// Expandable row of an artist with their downloaded albums (`items`: consecutive albums of the same artist). It is expanded if
/// the artist (folded name) is in `open`. Suffixes: ▶ (play all their albums) and ⋮ (menu).
pub(super) fn build_artist_group(
    items: &[offline::OfflineAlbum],
    open: &HashSet<String>,
    ev_tx: &async_channel::Sender<Event>,
    covers: &Rc<CoverCache>,
    menu: &OfflineMenu,
) -> AlbumGroup {
    let artist_name = items[0].artist.clone();
    let row = adw::ExpanderRow::builder().title(glib::markup_escape_text(&artist_name)).subtitle(artist_subtitle(items)).build();
    let artist_img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    artist_img.set_pixel_size(48);
    covers.show(&artist_img, items.iter().find_map(|a| a.cover_url.as_deref()));
    row.add_prefix(&artist_img);
    let play_all = flat_icon_button("media-playback-start-symbolic", "Play all the downloaded albums of this artist");
    play_all.set_valign(gtk::Align::Center);
    let dirs: Vec<_> = items.iter().map(|a| a.dir.clone()).collect();
    play_all.connect_clicked(glib::clone!(
        #[strong]
        ev_tx,
        #[strong]
        artist_name,
        move |_| play_dirs(&ev_tx, artist_name.clone(), dirs.clone())
    ));
    row.add_suffix(&play_all);
    let target = OfflineTarget::Artist { name: artist_name.clone(), albums: items.to_vec() };
    let more = more_button(menu, target.clone());
    row.add_suffix(&more);

    let mut rows = vec![];
    let mut pending: Vec<(gtk::Image, String)> = vec![];
    for a in items {
        let arow = build_album_row(a, ev_tx, menu, &mut pending);
        row.add_row(&arow);
        rows.push(AlbumRow { row: arow, hay: text::fold(&format!("{} {}", a.title, a.artist)), tracks: a.tracks, bytes: a.bytes });
    }
    // Right click on an album opens the album's menu, not the artist's.
    let album_rows = rows.iter().map(|r| r.row.clone().upcast::<gtk::Widget>()).collect();
    add_right_click(&row, menu.clone(), more, target, album_rows);
    // Album covers: loaded on first expansion only.
    let pending = RefCell::new(pending);
    row.connect_expanded_notify(glib::clone!(
        #[strong]
        covers,
        move |r| {
            if r.is_expanded() {
                for (img, url) in pending.take() {
                    covers.show(&img, Some(&url));
                }
            }
        }
    ));
    let folded_artist = text::fold(&artist_name);
    row.set_expanded(open.contains(&folded_artist));
    AlbumGroup { row, artist: folded_artist, albums: rows }
}

/// “Incomplete” badge of a partly downloaded album.
fn partial_badge(a: &offline::OfflineAlbum) -> gtk::Label {
    let badge = gtk::Label::new(Some("Incomplete"));
    badge.add_css_class("caption");
    badge.add_css_class("partial-badge");
    badge.set_valign(gtk::Align::Center);
    badge.set_tooltip_text(Some(&format!(
        "Partly downloaded: {} of {}. “Download again” in the album's ⋮ menu fetches the missing tracks.",
        counted(a.tracks, "track", "tracks"),
        a.expected
    )));
    badge
}

/// Row of a downloaded album: a click plays it; ▶ (indicator) and ⋮ (menu), preceded by the “Incomplete” badge if tracks are
/// missing. Its cover is added to `pending`: it is only loaded when the artist is expanded.
fn build_album_row(
    a: &offline::OfflineAlbum,
    ev_tx: &async_channel::Sender<Event>,
    menu: &OfflineMenu,
    pending: &mut Vec<(gtk::Image, String)>,
) -> adw::ActionRow {
    let arow = adw::ActionRow::builder().title(glib::markup_escape_text(&a.title)).subtitle(album_subtitle(a)).activatable(true).build();
    arow.set_tooltip_text(Some(&a.dir.display().to_string()));
    let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    img.set_pixel_size(40);
    if let Some(u) = &a.cover_url {
        pending.push((img.clone(), u.clone()));
    }
    arow.add_prefix(&img);
    if a.is_partial() {
        arow.add_suffix(&partial_badge(a));
    }
    arow.add_suffix(&gtk::Image::from_icon_name("media-playback-start-symbolic"));
    let target = OfflineTarget::Album(a.clone());
    let more = more_button(menu, target.clone());
    arow.add_suffix(&more);
    add_right_click(&arow, menu.clone(), more, target, vec![]);
    let (name, dir) = (a.title.clone(), a.dir.clone());
    arow.connect_activated(glib::clone!(
        #[strong]
        ev_tx,
        move |_| play_dirs(&ev_tx, name.clone(), vec![dir.clone()])
    ));
    arow
}
