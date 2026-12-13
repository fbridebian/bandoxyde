//! Small shared widgets and icons: icon buttons (round or flat), list frame, page container, theme icons (with fallback),
//! time label, notification, stylesheet.

use crate::prelude::*;

/// Round button, borderless, carrying the icon `icon`.
pub(crate) fn icon_button(icon: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.add_css_class("circular");
    b
}

/// Flat button (borderless, not round) carrying the icon `icon`, with the tooltip `tip`: the action buttons of page bars and
/// rows. For a round button (playback bar), see `icon_button`.
pub(crate) fn flat_icon_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.set_tooltip_text(Some(tip));
    b
}

/// Flat button (borderless) carrying the label `label`: “Load more”, “Change…”, “Log in”. Centering, initial visibility and
/// tooltip are left to the caller. For an icon button, see `flat_icon_button`.
pub(crate) fn flat_label_button(label: &str) -> gtk::Button {
    let b = gtk::Button::with_label(label);
    b.add_css_class("flat");
    b
}

/// Frame of a page list (Collection, Wishlist, Feed, Playlists): scrolled window that takes the free height, with the `card` style.
pub(crate) fn list_frame(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(child).build();
    scrolled.add_css_class("card");
    scrolled
}

/// Maximum width of a page's content (see `page_clamp`).
const PAGE_MAX_WIDTH: i32 = 720;

/// Container of a tab's content: `child` centered, width limited to `PAGE_MAX_WIDTH`, with 12 px margins. Common to all
/// tabs, so that their lists have the same reading width.
pub(crate) fn page_clamp(child: &impl IsA<gtk::Widget>) -> adw::Clamp {
    adw::Clamp::builder().maximum_size(PAGE_MAX_WIDTH).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(child).build()
}

/// First icon name of `candidates` present in the current theme, otherwise `fallback`.
/// Standard icon names vary from one theme to another (e.g. `media-playlist-symbolic` does not exist in
/// Adwaita, hence a “missing image” icon in the tab): we try several names instead of assuming one.
pub(crate) fn first_available_icon(candidates: &[&'static str], fallback: &'static str) -> &'static str {
    let Some(theme) = gtk::gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d)) else {
        return fallback;
    };
    candidates.iter().copied().find(|name| theme.has_icon(name)).unwrap_or(fallback)
}

/// Icon of the “Playlists” tab (see `first_available_icon`).
pub(crate) fn playlists_tab_icon() -> &'static str {
    first_available_icon(
        &[
            "media-playlist-symbolic",             // Papirus, some GNOME/KDE themes
            "playlist-symbolic",                   // Recent Adwaita
            "media-playlist-consecutive-symbolic", // Adwaita (consecutive playback)
            "view-list-bullet-symbolic",
            "view-list-ordered-symbolic",
        ],
        "view-list-symbolic",
    )
}

/// Icon of the “Collection” tab: `folder-music-symbolic` is absent from older themes.
pub(crate) fn collection_tab_icon() -> &'static str {
    first_available_icon(&["folder-music-symbolic", "emblem-music-symbolic", "audio-x-generic-symbolic"], "folder-symbolic")
}

/// Icon of the “Feed” tab (see `first_available_icon`).
pub(crate) fn feed_tab_icon() -> &'static str {
    first_available_icon(&["application-rss+xml-symbolic", "rss-symbolic", "view-list-bullet-symbolic"], "view-list-symbolic")
}

/// Volume icon name (muted, low, medium, high) for a volume `v` between 0 and 1.
pub(crate) fn volume_icon(v: f64) -> &'static str {
    if v <= 0.001 {
        "audio-volume-muted-symbolic"
    } else if v < 0.34 {
        "audio-volume-low-symbolic"
    } else if v < 0.67 {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

/// Time label (elapsed / total): discreet, fixed-width digits, 5 characters wide.
pub(crate) fn time_label(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("dim-label");
    l.add_css_class("caption");
    l.add_css_class("numeric");
    l.set_width_chars(5);
    l
}

/// Cover and texts of an empty list row: the cover (48 px, waiting icon) and `txt`, the vertical box that holds the title
/// and the subtitle (small and greyed). Common base of the Collection, Explorer and Playlists rows: the caller places them in its row,
/// then fills them by walking through `txt`.
pub(crate) fn row_text() -> (gtk::Image, gtk::Box) {
    let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    img.set_pixel_size(48);
    let title = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    let sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    sub.add_css_class("dim-label");
    sub.add_css_class("caption");
    let txt = gtk::Box::new(gtk::Orientation::Vertical, 2);
    txt.set_hexpand(true);
    txt.set_valign(gtk::Align::Center);
    txt.append(&title);
    txt.append(&sub);
    (img, txt)
}

/// To call at the end of a row's `setup`, with the result of its `RowParts::from_row` (or `from_expander`) on the row just built.
/// The rows are bound by walking through their children in order, so a widget added or moved in the builder without the same change in
/// `from_row` would leave every row half filled, in silence. A mismatch is reported on stderr (`[ui]`) and fails an assertion in a
/// debug build: it shows at the first row displayed.
pub(crate) fn check_row_layout(found: bool, what: &str) {
    if !found {
        bandoxyde::diag::report("ui", format_args!("{what}: the widgets of the row are not in the order its `from_row` looks for"));
    }
    debug_assert!(found, "{what}: the widgets of the row are not in the order its `from_row` looks for");
}

pub(crate) const PLACEHOLDER_ICON: &str = "audio-x-generic-symbolic";

/// Loads the app's stylesheet (`style.css`, compiled into the binary) for all the windows.
pub(crate) fn load_css() {
    let Some(display) = gtk::gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

/// PLAIN TEXT notification. By default libadwaita reads the title as Pango markup: a message
/// containing `&` or `<` (an address with `?a=1&b=2`, a network error…) would then show up empty.
pub(crate) fn toast(msg: &str) -> adw::Toast {
    adw::Toast::builder().title(msg).use_markup(false).build()
}
