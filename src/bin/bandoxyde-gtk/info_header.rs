//! Header of the Player tab: cover, title, artist, date, tags, “About”, actions.

use crate::prelude::*;

pub(crate) const COVER_SIZE: i32 = 200;

/// Info block of the Player tab: cover, title, artist, date, tags, link, “About”.
pub(crate) struct AlbumHeader {
    pub(crate) root: gtk::Box, // hidden as long as no album is loaded
    pub(crate) cover: gtk::Image,
    pub(crate) title: gtk::Label,
    /// Artist name: clickable -> Explorer tab with their albums.
    pub(crate) artist: gtk::Button,
    pub(crate) meta: gtk::Label,
    pub(crate) tags: gtk::Label,
    pub(crate) link: gtk::Label,
    pub(crate) about_list: gtk::ListBox,
    pub(crate) about_row: adw::ExpanderRow,
    pub(crate) about_text: gtk::Label,
    /// “+”: add the displayed album to a local playlist.
    pub(crate) add_btn: gtk::Button,
    /// ♥: add the displayed album to the Bandcamp wishlist, or remove it if it is already there (logged-in account).
    /// First of the row of icons, before “+” and download.
    pub(crate) wish_btn: gtk::Button,
    /// “Already owned” badge (album present in the Collection): takes the place of the ♥, which no longer makes sense
    /// (the wishlist is for listing albums to buy). Not clickable; hidden otherwise.
    pub(crate) owned_icon: gtk::Image,
    /// Download the displayed album as mp3 (offline playback). Check mark in accent color if the album is already in the
    /// download folder (see `set_download_state`).
    pub(crate) dl_btn: gtk::Button,
}

/// Wishlist heart icon (same family everywhere: header button and Wishlist tab).
/// Filled if the album is in the wishlist, otherwise outline; falls back to `emblem-favorite-symbolic` if the theme has neither.
pub(crate) fn wish_icon(wished: bool) -> &'static str {
    if wished {
        first_available_icon(&["heart-filled-symbolic", "emblem-favorite-symbolic"], "emblem-favorite-symbolic")
    } else {
        first_available_icon(
            &["heart-outline-thick-symbolic", "heart-outline-symbolic", "emblem-favorite-symbolic"],
            "emblem-favorite-symbolic",
        )
    }
}

/// “Album already owned” icon: the Collection tab's, so that the two answer each other; distinct from the ♥ (wishlist)
/// and from the download check mark.
pub(crate) fn owned_icon_name() -> &'static str {
    collection_tab_icon()
}

/// Tooltips of the ♥: the album is not in the wishlist (a click adds it) / it is (a click removes it).
const WISH_ADD_TIP: &str = "Add this album to the Bandcamp wishlist";
const WISH_REMOVE_TIP: &str = "Remove this album from the Bandcamp wishlist";

/// Look of the ♥: filled and in accent color if the album is in the wishlist (a click removes it), otherwise greyed outline.
pub(crate) fn set_wish_state(btn: &gtk::Button, wished: bool) {
    let name = wish_icon(wished);
    let tip = if wished { WISH_REMOVE_TIP } else { WISH_ADD_TIP };
    btn.set_icon_name(name);
    btn.set_tooltip_text(Some(tip));
    // Visible difference whatever the icon theme: many themes have no “outline” heart, and the
    // `emblem-favorite-symbolic` fallback would then be the same filled drawing in both states. Absent from the
    // wishlist = greyed (dimmed), present = opaque and in accent color.
    btn.set_opacity(if wished { 1.0 } else { 0.45 });
    if wished {
        btn.add_css_class("accent");
    } else {
        btn.remove_css_class("accent");
    }
}

/// Tooltip of the download button when the album is not yet downloaded.
const DOWNLOAD_TIP: &str = "Download the album as mp3 into the download folder (offline playback)";

/// Look of the download button: arrow towards a folder as long as the album is not downloaded; once
/// downloaded (`downloaded_in` = its folder), check mark in accent color and tooltip “Already downloaded in …”.
pub(crate) fn set_download_state(btn: &gtk::Button, downloaded_in: Option<&std::path::Path>) {
    match downloaded_in {
        Some(dir) => {
            btn.set_icon_name(first_available_icon(&["emblem-ok-symbolic", "object-select-symbolic"], "folder-download-symbolic"));
            btn.set_tooltip_text(Some(&format!("Already downloaded in {}", dir.display())));
            btn.add_css_class("accent");
        }
        None => {
            btn.set_icon_name("folder-download-symbolic");
            btn.set_tooltip_text(Some(DOWNLOAD_TIP));
            btn.remove_css_class("accent");
        }
    }
}

/// Puts the header's download button back in step with the downloaded albums (displayed album, current download
/// folder). Reads the in-memory copy of the Downloads tab (`OfflineView::downloaded_dir`), not the disk: this function runs on
/// the GTK thread, on each `sync_header_buttons` (hence on each sync message).
fn refresh_download_btn(h: &AlbumHeader, current_page_url: &str, local: &OfflineView) {
    let dir = if current_page_url.is_empty() { None } else { local.downloaded_dir(current_page_url) };
    set_download_state(&h.dl_btn, dir.as_deref());
}

/// Puts the header's ♥ back in step with the wishlist and the collection (displayed album, lists loaded):
/// - in the wishlist: filled ♥ (a click removes it);
/// - already in the collection (and not in the wishlist): no more ♥, the “owned” icon in its place;
/// - otherwise: greyed outline ♥ (a click adds it to the wishlist).
fn refresh_wish_btn(h: &AlbumHeader, current_page_url: &str, wish: &ListView, col: &ListView) {
    let known = !current_page_url.is_empty();
    let wished = known && wish.has_url(current_page_url);
    let owned = known && !wished && col.has_url(current_page_url);
    set_wish_state(&h.wish_btn, wished);
    h.wish_btn.set_visible(!owned);
    h.owned_icon.set_visible(owned);
}

/// **Single point** for the state of the header buttons (♥ / “owned”, “+”, download): sensitivity depending on whether
/// the displayed album has a Bandcamp page (`ui.playback.current_page_url`), ♥ according to the wishlist and the collection, download
/// button according to the downloaded albums (in-memory copy, see `Event::OfflineAlbums`). To call again after any change of displayed album, of list (wishlist, collection) or of
/// download folder; never set these buttons by hand elsewhere.
pub(crate) fn sync_header_buttons(ui: &Ui) {
    let h = &ui.queue.album_header;
    let url = ui.playback.current_page_url.borrow();
    let has_page = !url.is_empty();
    h.add_btn.set_sensitive(has_page);
    h.dl_btn.set_sensitive(has_page);
    h.wish_btn.set_sensitive(has_page);
    refresh_wish_btn(h, &url, &ui.pages.wish_view, &ui.pages.col_view);
    refresh_download_btn(h, &url, &ui.pages.offline_view);
}

/// Info text label (left-aligned, wrapping) with the CSS classes `classes`.
pub(crate) fn info_label(classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

/// Builds the album header: cover, title, artist, date, tags, “About”, credits and buttons.
pub(crate) fn build_album_header() -> AlbumHeader {
    let cover = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    cover.set_pixel_size(COVER_SIZE);
    let frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    frame.add_css_class("card");
    frame.set_overflow(gtk::Overflow::Hidden); // coins arrondis
    frame.set_valign(gtk::Align::Start);
    frame.append(&cover);

    let title = info_label(&["title-2"]);
    let artist = gtk::Button::with_label("");
    artist.add_css_class("title-4");
    artist.add_css_class("flat");
    artist.set_halign(gtk::Align::Start);
    artist.set_tooltip_text(Some("See this artist's albums (Explorer tab)"));
    // A button's label does not wrap by default: its minimum width is that of the whole name,
    // and a long artist name (default 620 px window) widens the whole page, hence a horizontal
    // scroll. Wrapping makes the name compressible. (`set_label` keeps this same internal label.)
    if let Some(label) = artist.child().and_downcast::<gtk::Label>() {
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_xalign(0.0);
    }
    let meta = info_label(&["dim-label"]);
    let tags = info_label(&["dim-label", "caption"]);
    let link = info_label(&[]); // text link: aligns with the other lines
    link.set_margin_top(4);
    link.set_visible(false);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    texts.append(&title);
    texts.append(&artist);
    texts.append(&meta);
    texts.append(&tags);
    texts.append(&link);

    let add_btn = flat_icon_button("list-add-symbolic", "Add this album to a local playlist");
    add_btn.set_valign(gtk::Align::Start);
    add_btn.set_sensitive(false);
    let wish_btn = flat_icon_button(wish_icon(false), WISH_ADD_TIP);
    wish_btn.set_valign(gtk::Align::Start);
    wish_btn.set_sensitive(false);
    let owned_icon = gtk::Image::from_icon_name(owned_icon_name());
    owned_icon.set_size_request(34, 34); // same footprint as a flat button: the row does not move
    owned_icon.set_valign(gtk::Align::Start);
    owned_icon.add_css_class("accent");
    owned_icon.set_tooltip_text(Some("Already in your collection"));
    owned_icon.set_visible(false);
    let dl_btn = flat_icon_button("folder-download-symbolic", DOWNLOAD_TIP);
    dl_btn.set_valign(gtk::Align::Start);
    dl_btn.set_sensitive(false);
    set_wish_state(&wish_btn, false);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    top.append(&frame);
    top.append(&texts);
    top.append(&wish_btn);
    top.append(&owned_icon);
    top.append(&add_btn);
    top.append(&dl_btn);

    let about_text = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .margin_top(8)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let about_row = adw::ExpanderRow::builder().title("About").build();
    about_row.add_row(&about_text);
    let about_list = gtk::ListBox::new();
    about_list.add_css_class("boxed-list");
    about_list.set_selection_mode(gtk::SelectionMode::None);
    about_list.append(&about_row);
    about_list.set_visible(false);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 16);
    root.append(&top);
    root.append(&about_list);
    root.set_visible(false);
    AlbumHeader { root, cover, title, artist, meta, tags, link, about_list, about_row, about_text, add_btn, wish_btn, owned_icon, dl_btn }
}

/// Fills the header with `info` and shows it; missing fields are hidden.
pub(crate) fn set_album(h: &AlbumHeader, info: &AlbumInfo, covers: &CoverCache) {
    h.root.set_visible(true);
    let show = |l: &gtk::Label, text: &str| {
        l.set_label(text);
        l.set_visible(!text.is_empty());
    };
    show(&h.title, if info.title.is_empty() { "(untitled)" } else { &info.title });
    h.artist.set_label(&info.artist);
    h.artist.set_visible(!info.artist.is_empty());
    show(&h.meta, &info.meta_line());
    show(&h.tags, &info.tags.join(" · "));
    covers.show(&h.cover, info.art_url.as_deref());
    if bandcamp::is_https(&info.url) {
        let url = glib::markup_escape_text(&info.url);
        h.link.set_markup(&format!("<a href=\"{url}\">Open on Bandcamp</a>"));
        h.link.set_visible(true);
    } else {
        h.link.set_visible(false);
    }
    let mut about = info.about.clone().unwrap_or_default();
    if let Some(c) = &info.credits {
        if !about.is_empty() {
            about.push_str("\n\n");
        }
        about.push_str("Credits\n");
        about.push_str(c);
    }
    h.about_text.set_label(&about);
    h.about_list.set_visible(!about.is_empty());
    h.about_row.set_expanded(false);
}
