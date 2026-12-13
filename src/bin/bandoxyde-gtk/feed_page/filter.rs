//! Feed tab filters: the “All / Releases / Suggestions” bar (`FeedFilter`), the queries read on each evaluation
//! (`FeedQueries`), what the filter knows about each story (`FeedMeta`, `MetaTable`) and the store filter (`build_filter`).
//! No widget here apart from `gtk::CustomFilter`; the view and its rows are in `mod.rs`.

use crate::prelude::*;

/// Filter of the “All / Releases / Suggestions” bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeedFilter {
    All,
    Releases,
    Suggestions,
}

impl FeedFilter {
    /// Does a story of this kind pass the filter?
    pub(super) fn keeps(self, kind: StoryKind) -> bool {
        match self {
            FeedFilter::All => true,
            FeedFilter::Releases => kind == StoryKind::Release,
            FeedFilter::Suggestions => kind == StoryKind::Suggestion,
        }
    }
}

/// Feed filter queries, read on each evaluation of the filter (the three texts are already passed through `fold`; empty = no condition).
pub(super) struct FeedQueries {
    pub(super) kind: Cell<FeedFilter>,
    /// Free search (title, artist, category).
    pub(super) words: RefCell<String>,
    /// The artist's location.
    pub(super) place: RefCell<String>,
    /// The album's tag.
    pub(super) tag: RefCell<String>,
}

impl FeedQueries {
    pub(super) fn new() -> Self {
        Self {
            kind: Cell::new(FeedFilter::All),
            words: RefCell::new(String::new()),
            place: RefCell::new(String::new()),
            tag: RefCell::new(String::new()),
        }
    }
}

/// What the filters know about a story, computed only once when it arrives.
pub(super) struct FeedMeta {
    kind: StoryKind,
    /// Search text (title, artist, category), passed through `fold`.
    hay: String,
    /// Address of the story's page: key of its tags.
    url: String,
    /// Key of its artist (`locations::artist_key`): key of its location; `None` without a usable address.
    artist_key: Option<String>,
}

impl FeedMeta {
    pub(super) fn of(s: &Story) -> Self {
        let category = s.category.as_deref().unwrap_or_default();
        Self {
            kind: s.kind,
            hay: text::fold(&format!("{} {} {category}", s.title, s.artist)),
            url: s.url.clone(),
            artist_key: locations::artist_key(&s.url),
        }
    }
}

/// `FeedMeta` of the store rows: row address → (text of its explanation line, `FeedMeta`). Two rows with the same address
/// (release and suggestion of the same album) are told apart by their explanation (`story_sub`).
pub(super) type MetaTable = HashMap<String, Vec<(String, FeedMeta)>>;

/// True if the story passes the requested type, search, location and tag. A location or tags not yet read do not match
/// as soon as a location or a tag is requested (as in Collection and Wishlist).
pub(super) fn story_matches(m: &FeedMeta, q: &FeedQueries, locs: &LocFilter) -> bool {
    q.kind.get().keeps(m.kind)
        && text::words_match(&m.hay, &q.words.borrow())
        && artist_location_matches(m.artist_key.as_deref(), &q.place.borrow(), locs)
        && url_tags_match(Some(m.url.as_str()), &q.tag.borrow(), locs)
}

/// Store filter: finds each row's story in `meta`, then `story_matches`. A row unknown to the table is kept.
pub(super) fn build_filter(q: &Rc<FeedQueries>, meta: &Rc<RefCell<MetaTable>>, locs: &Rc<LocFilter>) -> gtk::CustomFilter {
    gtk::CustomFilter::new(glib::clone!(
        #[strong]
        q,
        #[strong]
        meta,
        #[strong]
        locs,
        move |obj| {
            let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
            let row = o.borrow::<ExplorerRow>();
            let table = meta.borrow();
            let Some(m) = table.get(row.url.as_str()).and_then(|v| v.iter().find(|e| e.0 == row.sub)).map(|e| &e.1) else {
                return true;
            };
            story_matches(m, &q, &locs)
        }
    ))
}
