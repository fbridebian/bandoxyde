//! Explorer tab: global search, discovery by tag/location/period, an artist's albums.

mod filter_widgets;
mod result_rows;

use crate::prelude::*;
use filter_widgets::{build_filter_widgets, build_kind_bar, new_download_button, FilterWidgets};
pub(crate) use result_rows::build_result_factory;

/// Row displayed in the Explorer tab (search result or discover item).
#[derive(Clone)]
pub(crate) struct ExplorerRow {
    pub(crate) title: String,
    pub(crate) sub: String,
    pub(crate) url: String,
    pub(crate) art: Option<String>,
    pub(crate) kind: ItemKind,
}

/// Action of a row's ▶ button: (kind, address, title). Set afterwards by `wire_explorer`.
pub(crate) type PlayRow = LateHook<Rc<dyn Fn(ItemKind, String, String)>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExplorerMode {
    Search,
    Discover,
}

/// When a client-side filter is active (the period, or a typed location without a chosen suggestion: a chosen location is filtered by the
/// server, `geoname_id`), we sweep up to this number of pages to get meaningful results.
pub(crate) const MAX_AUTO_PAGES: u32 = 5;

/// ... or up to this number of rows kept by the filters (the sweep stops at whichever threshold comes first).
pub(crate) const MAX_AUTO_ROWS: usize = 45;

/// Explorer row from a discover item.
pub(crate) fn xrow_from_discover(it: &discover::DiscoverItem) -> ExplorerRow {
    let mut sub = it.artist.clone();
    for e in [&it.genre, &it.location].into_iter().flatten() {
        if !sub.is_empty() {
            sub.push_str(" · ");
        }
        sub.push_str(e);
    }
    if let Some(r) = &it.released {
        if !sub.is_empty() {
            sub.push_str(" · ");
        }
        sub.push_str(&r.long_date());
    }
    ExplorerRow {
        title: it.title.clone(),
        sub,
        url: it.url.clone(),
        art: it.art_url.clone(),
        // Kind from the path alone: the address may be that of the artist's personal domain (`page_kind` would refuse it).
        kind: bandcamp::path_kind(&it.url).unwrap_or(ItemKind::Album),
    }
}

/// “Explorer” tab: Bandcamp global search + discover (sort/tag/location/period).
pub(crate) struct ExplorerView {
    pub(crate) page: gtk::ScrolledWindow,
    pub(crate) search: gtk::SearchEntry,
    pub(crate) filters: gtk::Box,
    pub(crate) sort: gtk::DropDown,
    pub(crate) time: gtk::DropDown,
    pub(crate) tag: gtk::Entry,
    pub(crate) loc: gtk::Entry,
    /// Location suggestions under the “Location” field (`geoname_search` lookup) and their current list.
    pub(crate) loc_pop: gtk::Popover,
    pub(crate) loc_list: gtk::ListBox,
    pub(crate) loc_places: Rc<RefCell<Vec<discover::Place>>>,
    /// Location chosen from the suggestions (GeoNames ID, 0 = none: the text alone filters client-side).
    pub(crate) loc_id: Rc<Cell<u64>>,
    /// True while the field's text is being written programmatically (not typed by the person).
    pub(crate) loc_silent: Rc<Cell<bool>>,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) more_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    /// ⤓ button of the discover filters row: downloads the displayed results as mp3 (see `download_explorer_results`).
    pub(crate) dl_btn: gtk::Button,
    /// “All / Artists / Albums / Tracks” row + its own ⤓ button (`kind_dl_btn`, same action as `dl_btn`): visible in
    /// search, where the discover filters (hence `dl_btn`) are hidden.
    pub(crate) kind_row: gtk::Box,
    pub(crate) kind_dl_btn: gtk::Button,
    /// All the results; `shown` is the filtered view of them (album / track type in artist view).
    pub(crate) store: gtk::gio::ListStore,
    pub(crate) shown: gtk::FilterListModel,
    pub(crate) view: gtk::ListView,
    /// “All / Artists / Albums / Tracks” bar, visible for a search (not for discover).
    pub(crate) kind_bar: gtk::Box,
    /// Buttons of the bar, with their kind (`None`: all).
    pub(crate) kind_btns: Vec<(Option<ItemKind>, gtk::ToggleButton)>,
    /// Kind chosen in the bar (`None`: all). In a search, it goes to the server (see `request_search`);
    /// in an artist's view (full list already loaded), it only filters the display.
    pub(crate) kind_mode: Rc<Cell<Option<ItemKind>>>,
    /// True when the displayed list is an artist's (albums + tracks).
    pub(crate) artist_view: Rc<Cell<bool>>,
    pub(crate) kind_filter: gtk::CustomFilter,
    /// Action of the rows' ▶ button (play the album / track, or all of an artist's albums).
    pub(crate) play_row: PlayRow,
    /// Context menu of the rows (right click or ⋮ button), the same as Collection / Wishlist's.
    /// Set afterwards by `wire_explorer`.
    pub(crate) row_menu: RowMenu,
    /// Generation of the requests of the tab (search, artist view, discover): the answer of an older request is dropped
    /// (`Event::Explorer::generation`).
    pub(crate) request_gen: Generation,
}

/// Status label of the search results / artist view, taking the Albums / Tracks filter into account.
pub(crate) fn search_status(store: &gtk::gio::ListStore, shown: &gtk::FilterListModel) -> String {
    let (n, shown) = (store.n_items(), shown.n_items());
    if shown == n {
        format!("{n} result(s)")
    } else {
        format!("{shown} of {n} result(s)")
    }
}

/// Fills and opens the list of location suggestions (closes it if it is empty).
pub(crate) fn fill_places(explorer_view: &ExplorerView, places: Vec<discover::Place>) {
    while let Some(c) = explorer_view.loc_list.first_child() {
        explorer_view.loc_list.remove(&c);
    }
    for p in &places {
        let label =
            gtk::Label::builder().label(&p.fullname).xalign(0.0).margin_top(6).margin_bottom(6).margin_start(8).margin_end(8).build();
        explorer_view.loc_list.append(&label);
        // A non-focusable row: clicking it does not take focus away from the field.
        if let Some(row) = explorer_view.loc_list.last_child() {
            row.set_focusable(false);
        }
    }
    if places.is_empty() {
        explorer_view.loc_pop.popdown();
    } else {
        explorer_view.loc_pop.popup();
    }
    *explorer_view.loc_places.borrow_mut() = places;
}

/// Builds the Explorer tab: global search, discover filters (sort, tag, location, period), status, results list and “Load more”
/// (under the list, as in the Feed tab).
/// `search`: the search field of the window header (see `build_header` in `ui/header.rs`), not a field of the page.
pub(crate) fn build_explorer_page(covers: Rc<CoverCache>, search: gtk::SearchEntry) -> Rc<ExplorerView> {
    let FilterWidgets { filters, sort, time, tag, loc, loc_pop, loc_list, refresh_btn, dl_btn } = build_filter_widgets();

    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    status.set_hexpand(true);
    let more_btn = flat_label_button("Load more");
    more_btn.set_halign(gtk::Align::Center);
    more_btn.set_visible(false);

    let row_menu: RowMenu = Rc::new(RefCell::new(None));
    let play_row: PlayRow = Rc::new(RefCell::new(None));
    // Results list (search or discover, same row model).
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    // Filter by kind (`None`: all).
    // Search: the kind is requested from the server; artist view: local filter (no “Artists” button).
    let kind_mode: Rc<Cell<Option<ItemKind>>> = Rc::new(Cell::new(None));
    let artist_view = Rc::new(Cell::new(false));
    let (kind_bar, kind_btns) = build_kind_bar();
    let kind_dl_btn = new_download_button();
    let kind_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    kind_row.append(&kind_bar);
    kind_row.append(&kind_dl_btn);
    kind_row.set_visible(false);
    let kind_filter = gtk::CustomFilter::new(glib::clone!(
        #[strong]
        kind_mode,
        #[strong]
        artist_view,
        move |o| {
            let Some(m) = kind_mode.get() else { return true };
            if !artist_view.get() {
                return true; // in a search, the server has already filtered: nothing to do here
            }
            o.downcast_ref::<glib::BoxedAnyObject>().map(|o| o.borrow::<ExplorerRow>().kind == m).unwrap_or(true)
        }
    ));
    let shown = gtk::FilterListModel::new(Some(store.clone()), Some(kind_filter.clone()));
    let selection = gtk::NoSelection::new(Some(shown.clone()));
    let factory = build_result_factory(&covers, &row_menu, &play_row);
    let view = gtk::ListView::new(Some(selection), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();

    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&filters);
    col.append(&kind_row);
    col.append(&status);
    col.append(&scrolled);
    col.append(&more_btn); // under the list, as in the Feed tab
    let clamp = page_clamp(&col);
    let page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();
    for (m, btn) in &kind_btns {
        let m = *m;
        btn.connect_toggled(glib::clone!(
            #[strong]
            kind_mode,
            #[strong]
            kind_filter,
            #[strong]
            status,
            #[strong]
            store,
            #[strong]
            shown,
            move |b| {
                if !b.is_active() {
                    return;
                }
                kind_mode.set(m);
                kind_filter.changed(gtk::FilterChange::Different);
                status.set_label(&search_status(&store, &shown));
            }
        ));
    }
    Rc::new(ExplorerView {
        page,
        search,
        filters,
        sort,
        time,
        tag,
        loc,
        loc_pop,
        loc_list,
        loc_places: Rc::new(RefCell::new(vec![])),
        loc_id: Rc::new(Cell::new(0)),
        loc_silent: Rc::new(Cell::new(false)),
        refresh_btn,
        more_btn,
        status,
        dl_btn,
        kind_row,
        kind_dl_btn,
        store,
        shown,
        view,
        kind_bar,
        kind_btns,
        kind_mode,
        artist_view,
        kind_filter,
        play_row,
        row_menu,
        request_gen: Generation::default(),
    })
}
