//! Explorer tab widgets outside the results list: discover filter area (`build_filter_widgets`: sort, period, tag, location and its
//! suggestions, refresh, ⤓), “All / Artists / Albums / Tracks” bar (`build_kind_bar`) and ⤓ button (`new_download_button`).

use crate::prelude::*;

/// Compact drop-down (a `GtkDropDown`, not an `AdwComboRow`): several fit on a single line.
fn combo_of_labels(labels: &[&str]) -> gtk::DropDown {
    let model = gtk::StringList::new(labels);
    gtk::DropDown::builder().model(&model).hexpand(true).build()
}

/// Widgets of the discover filter area (sort / period, tag, location with its suggestions, refresh).
pub(super) struct FilterWidgets {
    pub(super) filters: gtk::Box,
    pub(super) sort: gtk::DropDown,
    pub(super) time: gtk::DropDown,
    pub(super) tag: gtk::Entry,
    pub(super) loc: gtk::Entry,
    pub(super) loc_pop: gtk::Popover,
    pub(super) loc_list: gtk::ListBox,
    pub(super) refresh_btn: gtk::Button,
    /// ⤓: download the displayed results; on the ↻ row, far right.
    pub(super) dl_btn: gtk::Button,
}

/// ⤓ button of the Explorer results. It takes the free space of its row and sits to the right.
pub(super) fn new_download_button() -> gtk::Button {
    let btn = flat_icon_button(
        "folder-download-symbolic",
        "Download the displayed albums and tracks as mp3 (artists excluded), into the download folder",
    );
    btn.set_hexpand(true);
    btn.set_halign(gtk::Align::End);
    btn
}

pub(super) fn build_filter_widgets() -> FilterWidgets {
    let sort = combo_of_labels(&SORTS.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    sort.set_tooltip_text(Some("Sort"));
    // Initial sort: that of `DEFAULT_SORT`, found by its slug (and not by its rank in `SORTS`).
    sort.set_selected(SORTS.iter().position(|(slug, _)| *slug == DEFAULT_SORT).unwrap_or(0) as u32);
    let time = combo_of_labels(&TIME_WINDOWS.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    time.set_tooltip_text(Some("Period"));
    // Sort / period side by side on a single line, of equal width.
    let row1 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row1.set_homogeneous(true);
    row1.append(&sort);
    row1.append(&time);

    // The example text says right away that several tags are possible and how to separate them.
    let tag = gtk::Entry::builder().placeholder_text("Tags: ambient, drone…").width_request(190).build();
    tag.set_tooltip_text(Some("One or more tags or genres, separated by commas (e.g. dark ambient, drone)"));
    let loc = gtk::Entry::builder().placeholder_text("Location…").width_request(120).build();
    loc.set_tooltip_text(Some("Location: type a city and choose a suggestion (Enter = filter on the text)"));
    let loc_list = gtk::ListBox::new();
    loc_list.set_selection_mode(gtk::SelectionMode::None);
    loc_list.set_activate_on_single_click(true);
    loc_list.set_width_request(240);
    // autohide disabled: the field keeps focus while typing.
    let loc_pop = gtk::Popover::builder().autohide(false).has_arrow(false).position(gtk::PositionType::Bottom).child(&loc_list).build();
    loc_pop.set_parent(&loc);
    loc.connect_destroy({
        let pop = loc_pop.clone();
        move |_| pop.unparent()
    });
    // Esc closes the suggestions.
    let esc = gtk::EventControllerKey::new();
    esc.connect_key_pressed({
        let pop = loc_pop.clone();
        move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape && pop.is_visible() {
                pop.popdown();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    });
    loc.add_controller(esc);
    let refresh_btn = flat_icon_button("view-refresh-symbolic", "Rerun the discover search");
    let dl_btn = new_download_button();
    let row2 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row2.append(&tag);
    row2.append(&loc);
    row2.append(&refresh_btn);
    row2.append(&dl_btn);
    let filters = gtk::Box::new(gtk::Orientation::Vertical, 6);
    filters.append(&row1);
    filters.append(&row2);
    FilterWidgets { filters, sort, time, tag, loc, loc_pop, loc_list, refresh_btn, dl_btn }
}

/// “All / Artists / Albums / Tracks” bar (linked, hidden by default) and its buttons, with their kind.
pub(super) fn build_kind_bar() -> (gtk::Box, Vec<(Option<ItemKind>, gtk::ToggleButton)>) {
    let all_btn = gtk::ToggleButton::builder().label("All").active(true).build();
    let artists_btn = gtk::ToggleButton::with_label("Artists");
    let albums_btn = gtk::ToggleButton::with_label("Albums");
    let tracks_btn = gtk::ToggleButton::with_label("Tracks");
    artists_btn.set_group(Some(&all_btn));
    albums_btn.set_group(Some(&all_btn));
    tracks_btn.set_group(Some(&all_btn));
    let kind_bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    kind_bar.add_css_class("linked");
    kind_bar.set_halign(gtk::Align::Start);
    kind_bar.set_visible(false);
    kind_bar.append(&all_btn);
    kind_bar.append(&artists_btn);
    kind_bar.append(&albums_btn);
    kind_bar.append(&tracks_btn);
    let kind_btns = vec![
        (None, all_btn),
        (Some(ItemKind::Artist), artists_btn),
        (Some(ItemKind::Album), albums_btn),
        (Some(ItemKind::Track), tracks_btn),
    ];
    (kind_bar, kind_btns)
}
