//! `ListView` (a remote list: collection or wishlist), its status and the construction of the page.

use super::filters::{apply_filter, build_filter, build_filter_button};
use super::rows::build_row_factory;
use super::tree::{make_tree, schedule_regroup};
use super::workers::{location_progress, tag_progress};
use crate::prelude::*;

/// A remote list (collection or wishlist): full model in memory, but only
/// the visible rows are built (`ListView`), even with thousands of items.
pub(crate) struct ListView {
    pub(crate) kind: ListKind,
    /// Root of the page (the tab is only shown when logged in: see `set_account_tabs`).
    pub(crate) root: adw::Clamp,
    pub(crate) store: gtk::gio::ListStore,
    /// Addresses of the items of `store`, kept up to date by `replace_items` / `insert_items` / `remove_url` / `clear`
    /// (the store's only write points): `has_url` answers in O(1) instead of walking the whole list.
    urls: RefCell<HashSet<String>>,
    pub(crate) filter: gtk::CustomFilter,
    pub(crate) filtered: gtk::FilterListModel,
    /// Selection (none) set on the artists → items tree; its model is replaced on each regrouping.
    pub(crate) selection: gtk::NoSelection,
    /// One item per artist (`Group`), in display order.
    pub(super) groups: gtk::gio::ListStore,
    pub(super) tree: RefCell<gtk::TreeListModel>,
    /// The current tree was expanded automatically (active filter): its state is not the user's.
    pub(super) tree_autoexpanded: Cell<bool>,
    /// Artists (`fold` key) opened by the user outside a filter.
    pub(super) open: RefCell<HashSet<String>>,
    /// Fingerprint of the filtered list at the last regrouping.
    pub(super) last_sig: Cell<u64>,
    pub(super) regroup_pending: Cell<bool>,
    /// Artists sorted from A to Z (otherwise by last added).
    pub(super) sort_az: Cell<bool>,
    /// The next regrouping scrolls the list back to the top (order change).
    pub(super) scroll_reset: Cell<bool>,
    /// Action of an artist's ▶ button.
    pub(crate) play_artist: PlayArtist,
    /// Context menu of the rows (right click or ⋮ button).
    pub(crate) row_menu: RowMenu,
    pub(crate) view: gtk::ListView,
    pub(crate) search: gtk::SearchEntry,
    /// Free filter by the artist's location (in addition to the search), like the Explorer's “Location” field.
    pub(crate) loc: gtk::Entry,
    /// Free filter by the album's tag (read from each item's page, as needed).
    pub(crate) tag: gtk::Entry,
    pub(crate) refresh_btn: gtk::Button,
    /// Download the displayed list as mp3 (Collection only; hidden on Wishlist).
    pub(crate) dl_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    pub(crate) query: Rc<RefCell<String>>,
    /// “Location” query (already passed through `fold`).
    pub(crate) loc_query: Rc<RefCell<String>>,
    /// “Tag” query (already passed through `fold`).
    pub(crate) tag_query: Rc<RefCell<String>>,
    pub(crate) locs: Rc<LocFilter>,
    pub(crate) syncing: Cell<bool>,
}

impl ListView {
    /// True if an item of the list has the address `url` (O(1) lookup).
    pub(crate) fn has_url(&self, url: &str) -> bool {
        self.urls.borrow().contains(url)
    }

    /// Replaces the whole content of the list.
    pub(crate) fn replace_items(&self, items: Vec<Item>) {
        *self.urls.borrow_mut() = items.iter().filter_map(|it| it.url.clone()).collect();
        self.store.splice(0, self.store.n_items(), &wrap_entries(items));
    }

    /// Inserts `items` at position `at` (brought back to the end of the list if it exceeds it).
    pub(crate) fn insert_items(&self, at: usize, items: Vec<Item>) {
        self.urls.borrow_mut().extend(items.iter().filter_map(|it| it.url.clone()));
        let at = (at as u32).min(self.store.n_items());
        self.store.splice(at, 0, &wrap_entries(items));
    }

    /// Removes from the list all the items with address `url`.
    pub(crate) fn remove_url(&self, url: &str) {
        if !self.urls.borrow_mut().remove(url) {
            return;
        }
        let mut i = 0;
        while i < self.store.n_items() {
            let hit = self
                .store
                .item(i)
                .and_downcast::<glib::BoxedAnyObject>()
                .is_some_and(|o| o.borrow::<ListEntry>().url.as_deref() == Some(url));
            if hit {
                self.store.remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// Empties the list.
    pub(crate) fn clear(&self) {
        self.urls.borrow_mut().clear();
        self.store.remove_all();
    }
}

fn wrap_entries(items: Vec<Item>) -> Vec<glib::BoxedAnyObject> {
    items.into_iter().map(|it| glib::BoxedAnyObject::new(ListEntry::new(it))).collect()
}

/// Updates the list's status line (items displayed out of the total, artists, active filters).
pub(crate) fn update_status(lv: &ListView) {
    let total = lv.store.n_items();
    let shown = lv.filtered.n_items();
    let noun = |n: u32| if n == 1 { "item" } else { "items" };
    let loc_active = !lv.loc_query.borrow().is_empty();
    let tag_active = !lv.tag_query.borrow().is_empty();
    let artists = lv.groups.n_items();
    let mut base = if lv.query.borrow().is_empty() && !loc_active && !tag_active {
        format!("{artists} artist(s) · {total} {}", noun(total))
    } else {
        format!("{artists} artist(s) · {shown} of {total} {}", noun(total))
    };
    if loc_active {
        let (known, all) = location_progress(lv);
        if known < all {
            base = format!("{base} · locations read: {known}/{all} artists");
        }
    }
    if tag_active {
        let (known, unreadable, all) = tag_progress(lv);
        if known < all {
            base = if unreadable > 0 {
                format!("{base} · tags read: {known}/{all} ({unreadable} unreadable)")
            } else {
                format!("{base} · tags lus : {known}/{all}")
            };
        }
    }
    lv.status.set_label(&if lv.syncing.get() { format!("{base} · syncing…") } else { base });
}

/// Builds the page of a list (Collection or Wishlist depending on `kind`): bar, filters and virtualized list.
/// `cfg`: the configuration read once at startup (`main`); the page does not read `config.json` (GTK thread).
pub(crate) fn build_list_page(
    kind: ListKind,
    covers: Rc<CoverCache>,
    locs: Rc<LocFilter>,
    cfg: &bandoxyde::config::Config,
) -> Rc<ListView> {
    // Model: store → filter (search on ALL the items) → selection → view
    let query = Rc::new(RefCell::new(String::new()));
    let loc_query = Rc::new(RefCell::new(String::new()));
    let tag_query = Rc::new(RefCell::new(String::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = build_filter(&query, &loc_query, &tag_query, &locs);
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    // Then grouping by artist: filtered → artists (`regroup`) → artists/items tree → selection → view.
    let groups = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let tree = make_tree(&groups, false);
    let selection = gtk::NoSelection::new(Some(tree.clone()));
    let play_artist: PlayArtist = Rc::new(RefCell::new(None));
    let row_menu: RowMenu = Rc::new(RefCell::new(None));
    let sort_az = match kind {
        ListKind::Collection => cfg.collection_sort_az,
        ListKind::Wishlist => cfg.wishlist_sort_az,
    };

    let factory = build_row_factory(&covers, &play_artist, &row_menu);
    let view = gtk::ListView::new(Some(selection.clone()), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);

    // Page: filter + refresh, status, list
    let (search, loc, tag) = build_filter_fields("Search the whole list…");
    let sort_dd = gtk::DropDown::from_strings(&["Last added", "A → Z"]);
    sort_dd.set_selected(u32::from(sort_az));
    sort_dd.set_tooltip_text(Some("Artist order"));
    let refresh_btn = flat_icon_button("view-refresh-symbolic", "Resync the whole list with Bandcamp");
    let dl_btn = flat_icon_button(
        "folder-download-symbolic",
        "Download the displayed albums as mp3 (the whole collection when unfiltered), into the download folder",
    );
    dl_btn.set_visible(kind == ListKind::Collection);
    // Tag, location and artist order live in a popover (funnel button): the bar only keeps search + ↻.
    let filter_box = build_filter_button(&tag, &loc, Some(&sort_dd));
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&filter_box);
    top.append(&dl_btn);
    top.append(&refresh_btn);
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let scrolled = list_frame(&view);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&status);
    col.append(&scrolled);
    let root = page_clamp(&col);

    let lv = Rc::new(ListView {
        kind,
        root,
        store,
        urls: RefCell::new(HashSet::new()),
        filter,
        filtered,
        selection,
        groups,
        tree: RefCell::new(tree),
        tree_autoexpanded: Cell::new(false),
        open: RefCell::new(HashSet::new()),
        last_sig: Cell::new(0),
        regroup_pending: Cell::new(false),
        sort_az: Cell::new(sort_az),
        scroll_reset: Cell::new(false),
        play_artist,
        row_menu,
        view,
        search,
        loc,
        tag,
        refresh_btn,
        dl_btn,
        status,
        query,
        loc_query,
        tag_query,
        locs,
        syncing: Cell::new(false),
    });
    connect_signals(&lv, &sort_dd);
    lv
}

/// Hooks up the page's signals: artist order, regrouping after each change of the filtered list,
/// search, Location and Tag filters.
fn connect_signals(lv: &Rc<ListView>, sort_dd: &gtk::DropDown) {
    // Artist order: last added / A → Z (remembered in the config, one value per list).
    sort_dd.connect_selected_notify({
        let lv = lv.clone();
        move |d| {
            let az = d.selected() == 1;
            if lv.sort_az.replace(az) == az {
                return;
            }
            lv.scroll_reset.set(true);
            schedule_regroup(&lv);
            let wishlist = lv.kind == ListKind::Wishlist;
            spawn_save(move || bandoxyde::config::set_sort_az(wishlist, az));
        }
    });
    // Any change of the filtered list (search, location, tag, sync) restarts the grouping by artist.
    lv.filtered.connect_items_changed({
        let lv = lv.clone();
        move |_, _, _, _| schedule_regroup(&lv)
    });
    lv.search.connect_search_changed({
        let lv = lv.clone();
        move |s| {
            *lv.query.borrow_mut() = text::fold(s.text().trim());
            apply_filter(&lv);
        }
    });
    // Location filter: same principle, but the query is updated right away and the refiltering waits for the end of the
    // typing (reading the missing locations is launched, with the same debounce, by `wire_lists`).
    let debounce = Debounce::default();
    lv.loc.connect_changed(glib::clone!(
        #[strong]
        lv,
        move |e| {
            *lv.loc_query.borrow_mut() = text::fold(e.text().trim());
            let lv = lv.clone();
            debounce.call(FILTER_DEBOUNCE, move || apply_filter(&lv));
        }
    ));
    // Tag filter: same principle (reading the missing tags is launched by `wire_lists`).
    let debounce = Debounce::default();
    lv.tag.connect_changed(glib::clone!(
        #[strong]
        lv,
        move |e| {
            *lv.tag_query.borrow_mut() = text::fold(e.text().trim());
            let lv = lv.clone();
            debounce.call(FILTER_DEBOUNCE, move || apply_filter(&lv));
        }
    ));
}
