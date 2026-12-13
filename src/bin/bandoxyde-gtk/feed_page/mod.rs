//! Feed tab (read-only): new releases from followed artists and suggestions (“suggested in the category …”), taken from the
//! account feed. The rows, their ▶ and their context menu are the Explorer's (`build_result_factory`); the stories are kept in
//! memory (`FeedView::stories`) and the store, filtered like Collection / Wishlist (`gtk::FilterListModel`, which keeps the scroll
//! position when a tag or a location has just been read), only shows those that pass the “All / Releases / Suggestions” filter,
//! the search and the Tag and Location fields of the filter button. Tags and locations are those of Collection and Wishlist (`LocFilter`, same
//! background readers, same disk cache).
//! The feed is read when the tab is first opened (see `wire_feed`), not at startup: it costs no request as long as it is not
//! consulted.

mod filter;
#[cfg(test)]
mod tests;

use crate::prelude::*;
pub(crate) use filter::FeedFilter;
use filter::{build_filter, FeedMeta, FeedQueries, MetaTable};

/// “Feed” tab.
pub(crate) struct FeedView {
    /// Root of the page (the tab is only shown when logged in: see `set_account_tabs`).
    pub(crate) root: adw::Clamp,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) more_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    /// Filter buttons, with their value.
    pub(crate) filter_btns: Vec<(FeedFilter, gtk::ToggleButton)>,
    /// Free search in the stories read (Ctrl+F and Esc: see `wiring/shortcuts.rs`).
    pub(crate) search: gtk::SearchEntry,
    /// Fields of the filter popover: artist location and album tag (read from their pages, as needed: see `wire_feed`).
    pub(crate) loc: gtk::Entry,
    pub(crate) tag: gtk::Entry,
    /// All the rows (`ExplorerRow`, the Explorer's), filtered or not.
    store: gtk::gio::ListStore,
    filter: gtk::CustomFilter,
    /// The rows that pass the filter: those the list displays.
    filtered: gtk::FilterListModel,
    pub(crate) view: gtk::ListView,
    /// Action of the ▶ button of the rows and context menu: set afterwards by `wire_feed`.
    pub(crate) play_row: PlayRow,
    pub(crate) row_menu: RowMenu,
    /// Filter queries, read by `filter`.
    q: Rc<FeedQueries>,
    /// Table of the stories of the store, read by `filter`.
    meta: Rc<RefCell<MetaTable>>,
    /// Locations and tags read (the Collection and Wishlist table).
    locs: Rc<LocFilter>,
    /// All the stories read, filtered or not (without duplicates: same page and same kind).
    stories: RefCell<Vec<Story>>,
    /// `older_than` of the next page (`None`: nothing more to load).
    next: Cell<Option<i64>>,
    /// Feed entries the parser could not read, since the start of the read (a high number signals a changed format).
    skipped: Cell<usize>,
    /// A read is in progress (`set_loading`).
    pub(crate) loading: Cell<bool>,
    /// A first page has arrived: opening the tab does not restart the read.
    pub(crate) loaded: Cell<bool>,
    /// Number of the read in force: a response arriving after a logout (`clear`) is dropped (`Event::Feed`).
    pub(crate) generation: Generation,
}

/// Number of stories of each kind, as text: “30 releases, 12 suggestions”. A kind with no story is left out; the stories that are neither
/// (see `StoryKind::Other`) are counted as “other”.
fn kind_counts(stories: &[Story]) -> String {
    let (mut releases, mut suggestions, mut other) = (0_usize, 0_usize, 0_usize);
    for s in stories {
        match s.kind {
            StoryKind::Release => releases += 1,
            StoryKind::Suggestion => suggestions += 1,
            StoryKind::Other => other += 1,
        }
    }
    [(releases, "release", "releases"), (suggestions, "suggestion", "suggestions"), (other, "other", "other")]
        .into_iter()
        .filter(|(n, _, _)| *n > 0)
        .map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Text that says why a story is in the feed.
fn story_sub(s: &Story) -> String {
    let why = s.reason();
    if s.artist.is_empty() {
        why
    } else {
        format!("{} · {why}", s.artist)
    }
}

/// Explorer row for a story.
fn row_of(s: &Story) -> ExplorerRow {
    ExplorerRow { title: s.title.clone(), sub: story_sub(s), url: s.url.clone(), art: s.art_url.clone(), kind: s.item }
}

fn wrap(rows: impl Iterator<Item = ExplorerRow>) -> Vec<glib::BoxedAnyObject> {
    rows.map(glib::BoxedAnyObject::new).collect()
}

impl FeedView {
    /// Address of the displayed row `pos` (click on a row).
    pub(crate) fn url_at(&self, pos: u32) -> Option<String> {
        let obj = self.filtered.item(pos).and_downcast::<glib::BoxedAnyObject>()?;
        let url = obj.borrow::<ExplorerRow>().url.clone();
        Some(url)
    }

    /// `older_than` of the next page, if there is one.
    pub(crate) fn next_token(&self) -> Option<i64> {
        self.next.get()
    }

    /// Store row for story `s`, whose `meta` table teaches what the filters need to know (to do BEFORE inserting the
    /// row in the store: insertion evaluates the filter).
    fn register(&self, s: &Story) -> ExplorerRow {
        let row = row_of(s);
        self.meta.borrow_mut().entry(row.url.clone()).or_default().push((row.sub.clone(), FeedMeta::of(s)));
        row
    }

    /// The type, search, location or tag changed (in any way): re-evaluates the rows and scrolls the list back up.
    fn refilter(&self) {
        self.filter.changed(gtk::FilterChange::Different);
        if self.filtered.n_items() > 0 {
            self.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // results from the top
        }
        self.update_status();
    }

    /// Changes the filter (All / Releases / Suggestions).
    pub(crate) fn set_filter(&self, filter: FeedFilter) {
        self.q.kind.set(filter);
        self.refilter();
    }

    /// Is a “Location” field filled in?
    pub(crate) fn loc_active(&self) -> bool {
        !self.q.place.borrow().is_empty()
    }

    /// Is a “Tag” field filled in?
    pub(crate) fn tag_active(&self) -> bool {
        !self.q.tag.borrow().is_empty()
    }

    /// Keys of the artists of the stories read (the locations to read for the “Location” filter), with duplicates.
    pub(crate) fn artist_keys(&self) -> Vec<String> {
        self.stories.borrow().iter().filter_map(|s| locations::artist_key(&s.url)).collect()
    }

    /// Addresses of the stories read (the tags to read for the “Tag” filter).
    pub(crate) fn tag_urls(&self) -> Vec<String> {
        self.stories.borrow().iter().map(|s| s.url.clone()).collect()
    }

    /// A location has just been read (or its failure noted): it can only add matches, so only the dropped rows are
    /// re-evaluated (the scroll position stays).
    pub(crate) fn loc_read(&self) {
        if self.loc_active() {
            self.filter.changed(gtk::FilterChange::LessStrict);
        }
        self.update_status();
    }

    /// Tags have just been read (or their failure noted): same principle as `loc_read`.
    pub(crate) fn tag_read(&self) {
        if self.tag_active() {
            self.filter.changed(gtk::FilterChange::LessStrict);
        }
        self.update_status();
    }

    /// A read starts (`true`) or ends (`false`): buttons and status text.
    pub(crate) fn set_loading(&self, loading: bool) {
        self.loading.set(loading);
        self.refresh_btn.set_sensitive(!loading);
        self.more_btn.set_sensitive(!loading);
        self.update_status();
    }

    /// A page of the feed has arrived: `append` adds it at the end (“Load more”), otherwise it replaces everything.
    pub(crate) fn show_page(&self, page: FeedPage, append: bool) {
        self.loaded.set(true);
        let next = page.next_older_than();
        self.next.set(next);
        self.more_btn.set_visible(next.is_some());
        if append {
            self.skipped.set(self.skipped.get() + page.skipped);
        } else {
            self.skipped.set(page.skipped);
        }
        let mut known: HashSet<(String, StoryKind)> =
            if append { self.stories.borrow().iter().map(|s| (s.url.clone(), s.kind)).collect() } else { HashSet::new() };
        let fresh: Vec<Story> = page.stories.into_iter().filter(|s| known.insert((s.url.clone(), s.kind))).collect();
        if !append {
            self.stories.borrow_mut().clear();
            self.meta.borrow_mut().clear();
            self.store.remove_all();
        }
        let rows = wrap(fresh.iter().map(|s| self.register(s)));
        self.store.splice(self.store.n_items(), 0, &rows);
        self.stories.borrow_mut().extend(fresh);
        self.update_status();
    }

    /// Clears the page (logout, other account) and drops any read in progress.
    pub(crate) fn clear(&self) {
        self.generation.next();
        self.stories.borrow_mut().clear();
        self.meta.borrow_mut().clear();
        self.store.remove_all();
        self.next.set(None);
        self.skipped.set(0);
        self.loaded.set(false);
        self.more_btn.set_visible(false);
        self.set_loading(false);
    }

    /// (artists whose location is read, distinct artists) among the stories: progress of the location reads.
    fn location_progress(&self) -> (usize, usize) {
        let map = self.locs.map.borrow();
        let keys: HashSet<String> = self.artist_keys().into_iter().collect();
        (keys.iter().filter(|k| map.contains_key(k.as_str())).count(), keys.len())
    }

    /// (tags read, unreadable pages, distinct addresses) among the stories: progress of the tag reads.
    fn tag_progress(&self) -> (usize, usize, usize) {
        let (map, failed) = (self.locs.tags.borrow(), self.locs.tag_read.failed.borrow());
        let urls: HashSet<String> = self.tag_urls().into_iter().collect();
        let known = urls.iter().filter(|u| map.contains_key(u.as_str())).count();
        let unreadable = urls.iter().filter(|u| !map.contains_key(u.as_str()) && failed.contains(u.as_str())).count();
        (known, unreadable, urls.len())
    }

    /// Status text: number of stories (displayed out of total, then loaded ones by kind), read in progress, locations and tags read,
    /// unrecognized entries.
    pub(crate) fn update_status(&self) {
        let total = self.stories.borrow().len();
        let shown = self.filtered.n_items() as usize;
        let mut text = if total == 0 {
            if self.loading.get() {
                "Loading the feed…".to_string()
            } else if self.loaded.get() {
                "No story recognized in the feed.".to_string()
            } else {
                String::new()
            }
        } else if shown == total {
            format!("{total} feed item(s) ({})", kind_counts(&self.stories.borrow()))
        } else {
            format!("{shown} of {total} feed item(s) ({})", kind_counts(&self.stories.borrow()))
        };
        if self.loading.get() && total > 0 {
            text.push_str(" · loading…");
        }
        if total > 0 && self.loc_active() {
            let (known, all) = self.location_progress();
            if known < all {
                text.push_str(&format!(" · locations read: {known}/{all} artists"));
            }
        }
        if total > 0 && self.tag_active() {
            let (known, unreadable, all) = self.tag_progress();
            if known < all {
                text.push_str(&if unreadable > 0 {
                    format!(" · tags read: {known}/{all} ({unreadable} unreadable)")
                } else {
                    format!(" · tags read: {known}/{all}")
                });
            }
        }
        if self.skipped.get() > 0 {
            text.push_str(&format!(" · {} unrecognized entries, see “bandoxyde feed --raw”", self.skipped.get()));
        }
        self.status.set_tooltip_text(Some(&text));
        self.status.set_label(&text);
    }
}

/// Builds the page: search, filters (tag, location) and ↻ at the top, type and status, story list, “Load more”.
/// `locs`: locations and tags of Collection and Wishlist, shared.
pub(crate) fn build_feed_page(covers: Rc<CoverCache>, locs: Rc<LocFilter>) -> Rc<FeedView> {
    let row_menu: RowMenu = Rc::new(RefCell::new(None));
    let play_row: PlayRow = Rc::new(RefCell::new(None));
    // Model: store (all stories) → filter (type, search, location, tag) → list.
    let q = Rc::new(FeedQueries::new());
    let meta: Rc<RefCell<MetaTable>> = Rc::new(RefCell::new(HashMap::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = build_filter(&q, &meta, &locs);
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let factory = build_result_factory(&covers, &row_menu, &play_row);
    let view = gtk::ListView::new(Some(gtk::NoSelection::new(Some(filtered.clone()))), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);

    let all_btn = gtk::ToggleButton::builder().label("All").active(true).build();
    let releases_btn = gtk::ToggleButton::with_label("Releases");
    let suggestions_btn = gtk::ToggleButton::with_label("Suggestions");
    releases_btn.set_group(Some(&all_btn));
    suggestions_btn.set_group(Some(&all_btn));
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("linked");
    bar.append(&all_btn);
    bar.append(&releases_btn);
    bar.append(&suggestions_btn);
    let filter_btns = vec![(FeedFilter::All, all_btn), (FeedFilter::Releases, releases_btn), (FeedFilter::Suggestions, suggestions_btn)];

    // Search, tag and location as in Collection and Wishlist: the bar keeps the search + ↻, the filter button opens a popover.
    let (search, loc, tag) = build_filter_fields("Search the feed…");
    let filter_box = build_filter_button(&tag, &loc, None);
    let refresh_btn = flat_icon_button("view-refresh-symbolic", "Reload the feed from Bandcamp");
    let status = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&filter_box);
    top.append(&refresh_btn);
    let kinds = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    kinds.append(&bar);
    kinds.append(&status);
    let more_btn = flat_label_button("Load more");
    more_btn.set_halign(gtk::Align::Center);
    more_btn.set_visible(false);
    let scrolled = list_frame(&view);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&kinds);
    col.append(&scrolled);
    col.append(&more_btn);
    let root = page_clamp(&col);
    let fv = Rc::new(FeedView {
        root,
        refresh_btn,
        more_btn,
        status,
        filter_btns,
        search,
        loc,
        tag,
        store,
        filter,
        filtered,
        view,
        play_row,
        row_menu,
        q,
        meta,
        locs,
        stories: RefCell::new(vec![]),
        next: Cell::new(None),
        skipped: Cell::new(0),
        loading: Cell::new(false),
        loaded: Cell::new(false),
        generation: Generation::default(),
    });
    connect_signals(&fv);
    fv
}

/// Hooks up the search and the Location and Tag fields (same principle as `collection/view.rs`): the query is updated right away,
/// the refiltering of Location and Tag waits for the end of the typing (reading the missing locations and tags is started, with the same
/// debouncing, by `wire_feed`).
fn connect_signals(fv: &Rc<FeedView>) {
    let fv = fv.clone();
    fv.search.connect_search_changed(glib::clone!(
        #[strong]
        fv,
        move |s| {
            *fv.q.words.borrow_mut() = text::fold(s.text().trim());
            fv.refilter();
        }
    ));
    let debounce = Debounce::default();
    fv.loc.connect_changed(glib::clone!(
        #[strong]
        fv,
        move |e| {
            *fv.q.place.borrow_mut() = text::fold(e.text().trim());
            let fv = fv.clone();
            debounce.call(FILTER_DEBOUNCE, move || fv.refilter());
        }
    ));
    let debounce = Debounce::default();
    fv.tag.connect_changed(glib::clone!(
        #[strong]
        fv,
        move |e| {
            *fv.q.tag.borrow_mut() = text::fold(e.text().trim());
            let fv = fv.clone();
            debounce.call(FILTER_DEBOUNCE, move || fv.refilter());
        }
    ));
}
