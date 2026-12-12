//! Collection / Wishlist filters: store entries (with precomputed search text), text + location + tag filter,
//! typing debounce and funnel button.

use super::tree::schedule_regroup;
use crate::prelude::*;

/// Item of the Collection / Wishlist store: the item and what the filters derive from it (its search text,
/// `library::search_text`, and its artist's key), computed once at insertion — the filter, called for
/// each item on every keystroke, then only does a substring search, with no allocation.
/// Dereferences to `Item`.
pub(crate) struct ListEntry {
    pub(crate) item: Item,
    hay: String,
    /// Artist key (`locations::artist_key`); `None` if the item has no usable address.
    pub(crate) artist_key: Option<String>,
}

impl ListEntry {
    /// Wraps an item with its normalized search text and its artist's key, computed only once.
    pub(crate) fn new(item: Item) -> Self {
        let hay = library::search_text(&item);
        let artist_key = item.url.as_deref().and_then(locations::artist_key);
        Self { item, hay, artist_key }
    }
}

impl std::ops::Deref for ListEntry {
    type Target = Item;
    fn deref(&self) -> &Item {
        &self.item
    }
}

/// Delay without typing before applying a text filter (Location, Tag): each application refilters the whole list.
pub(crate) const FILTER_DEBOUNCE: Duration = Duration::from_millis(250);

/// Debounce: `call` only runs `f` after `delay` with no new call (a more recent call cancels the previous one).
/// Same principle as the interface's other debounces (generation counter), without keeping a `SourceId`.
#[derive(Clone, Default)]
pub(crate) struct Debounce(Rc<Cell<u32>>);

impl Debounce {
    /// Runs `f` after `delay`, unless `call` is called again in the meantime: only the last call counts.
    pub(crate) fn call(&self, delay: Duration, f: impl FnOnce() + 'static) {
        let id = self.0.get().wrapping_add(1);
        self.0.set(id);
        let generation = self.0.clone();
        glib::timeout_add_local_once(delay, move || {
            if generation.get() == id {
                f();
            }
        });
    }
}

/// Walks a Collection / Wishlist model (the store, or the filtered list): its objects, in order. Each
/// holds a `ListEntry` (`obj.borrow::<ListEntry>()`); an object of another type is ignored.
pub(crate) fn list_entries<M: glib::prelude::IsA<gtk::gio::ListModel>>(model: &M) -> impl Iterator<Item = glib::BoxedAnyObject> + '_ {
    (0..model.n_items()).filter_map(move |i| model.item(i).and_downcast::<glib::BoxedAnyObject>())
}

/// Store filter: free search (on ALL the items), artist location and album tag, combined. The three
/// queries are read on each evaluation (they have already been passed through `fold`); `changed` restarts the filtering.
pub(super) fn build_filter(
    query: &Rc<RefCell<String>>,
    loc_query: &Rc<RefCell<String>>,
    tag_query: &Rc<RefCell<String>>,
    locs: &Rc<LocFilter>,
) -> gtk::CustomFilter {
    gtk::CustomFilter::new(glib::clone!(
        #[strong]
        query,
        #[strong]
        loc_query,
        #[strong]
        tag_query,
        #[strong]
        locs,
        move |obj| {
            let (q, lq, tq) = (query.borrow(), loc_query.borrow(), tag_query.borrow());
            if q.is_empty() && lq.is_empty() && tq.is_empty() {
                return true;
            }
            let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
            entry_matches(&o.borrow::<ListEntry>(), q.as_str(), lq.as_str(), tq.as_str(), &locs)
        }
    ))
}

/// True if `e` satisfies the free search, the location and the tag all at once (queries already passed through `fold`, empty = no condition).
fn entry_matches(e: &ListEntry, query: &str, loc_query: &str, tag_query: &str, locs: &LocFilter) -> bool {
    text::words_match(&e.hay, query) && location_matches(e, loc_query, locs) && tag_matches(&e.item, tag_query, locs)
}

/// True if the location of `it`'s artist contains all the words of the query (already passed through `fold`).
/// An artist whose location is not (yet) known does not match as soon as a location is requested.
fn location_matches(e: &ListEntry, folded_query: &str, locs: &LocFilter) -> bool {
    artist_location_matches(e.artist_key.as_deref(), folded_query, locs)
}

/// True if the location of the artist with key `artist_key` (`locations::artist_key`) contains all the words of the query (already passed through
/// `fold`). Without a key, or if the location is not (yet) read: no match as soon as a location is requested. Shared with the Feed.
pub(crate) fn artist_location_matches(artist_key: Option<&str>, folded_query: &str, locs: &LocFilter) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    let Some(key) = artist_key else { return false };
    let map = locs.map.borrow();
    let Some((_, folded)) = map.get(key) else { return false };
    folded_query.split_whitespace().all(|w| folded.contains(w))
}

/// Tags of an item in the form stored in memory: passed through `fold`, separated by spaces.
pub(crate) fn fold_tags(tags: &[String]) -> String {
    text::fold(&tags.join(" "))
}

/// True if the tags of `it` contain all the words of the query (already passed through `fold`).
/// An item whose tags are not (yet) read does not match as soon as a tag is requested.
fn tag_matches(it: &Item, folded_query: &str, locs: &LocFilter) -> bool {
    url_tags_match(it.url.as_deref(), folded_query, locs)
}

/// True if the tags of page `url` contain all the words of the query (already passed through `fold`). Without an address, or if the tags
/// are not (yet) read: no match as soon as a tag is requested. Shared with the Feed.
pub(crate) fn url_tags_match(url: Option<&str>, folded_query: &str, locs: &LocFilter) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    let Some(url) = url else { return false };
    locs.tags.borrow().get(url).is_some_and(|t| tags::matches(t, folded_query))
}

/// Applies the filter queries (search, location, tag) already updated: refilters the list, regroups by artist and
/// scrolls the results back to the top.
pub(super) fn apply_filter(lv: &Rc<ListView>) {
    lv.filter.changed(gtk::FilterChange::Different);
    schedule_regroup(lv); // even if the filtered list does not change, the artists expand/collapse according to the filter
    if lv.filtered.n_items() > 0 {
        lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // results from the top
    }
    update_status(lv);
}

/// Name of the funnel icon: `funnel-symbolic` (recent Adwaita), otherwise an older icon.
fn filter_icon_name() -> &'static str {
    let theme = gtk::gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d));
    match theme {
        Some(t) if t.has_icon("funnel-symbolic") => "funnel-symbolic",
        Some(t) if t.has_icon("view-filter-symbolic") => "view-filter-symbolic",
        _ => "edit-find-symbolic",
    }
}

/// Filter fields shared by Collection, Wishlist and Feed, with their tooltips: `(search, location, tag)`. `placeholder` says what the
/// search covers. Location and tag go in `build_filter_button`, the search stays in the page's bar.
pub(crate) fn build_filter_fields(placeholder: &str) -> (gtk::SearchEntry, gtk::Entry, gtk::Entry) {
    let search = gtk::SearchEntry::builder().placeholder_text(placeholder).hexpand(true).build();
    let loc = gtk::Entry::builder().placeholder_text("Location…").hexpand(true).build();
    loc.set_tooltip_text(Some("Filter by the artist's location (e.g. “France”, “Berlin”). Locations are read from each artist's page."));
    let tag = gtk::Entry::builder().placeholder_text("Tag…").hexpand(true).build();
    tag.set_tooltip_text(Some(
        "Filter by the album's tag (e.g. “ambient”, “jazz”). Tags are read from each album's page: it takes a while the first time.",
    ));
    (search, loc, tag)
}

/// Funnel button + popover (Tag, Location, and the artist order if `sort_dd` is given: the Feed has none). A dot appears
/// on the button as long as a filter (tag or location) is active. Returns the container to place in the bar (button + dot).
/// The fields come from `build_filter_fields`: the popover receives them as parameters, without creating them.
pub(crate) fn build_filter_button(tag: &gtk::Entry, loc: &gtk::Entry, sort_dd: Option<&gtk::DropDown>) -> gtk::Overlay {
    let idle_tip = if sort_dd.is_some() { "Filters: tag, location, artist order" } else { "Filters: tag, location" };
    let label = |text: &str| {
        let l = gtk::Label::builder().label(text).xalign(0.0).build();
        l.add_css_class("dim-label");
        l.add_css_class("caption");
        l
    };
    let clear_btn = gtk::Button::with_label("Clear tag and location");
    clear_btn.add_css_class("flat");
    clear_btn.set_sensitive(false);
    clear_btn.set_halign(gtk::Align::End);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_width_request(260);
    content.append(&label("Tag"));
    content.append(tag);
    content.append(&label("Location"));
    content.append(loc);
    if let Some(sort_dd) = sort_dd {
        content.append(&label("Artist order"));
        content.append(sort_dd);
    }
    content.append(&clear_btn);
    let pop = gtk::Popover::builder().child(&content).build();
    let btn = gtk::MenuButton::builder().icon_name(filter_icon_name()).popover(&pop).build();
    btn.add_css_class("flat");
    btn.set_tooltip_text(Some(idle_tip));

    // “Active filter” dot placed at the top right of the button (does not capture clicks).
    let dot = gtk::Image::from_icon_name("media-record-symbolic");
    dot.set_pixel_size(10);
    dot.add_css_class("accent");
    dot.set_halign(gtk::Align::End);
    dot.set_valign(gtk::Align::Start);
    dot.set_margin_top(4);
    dot.set_margin_end(4);
    dot.set_can_target(false);
    dot.set_visible(false);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&btn));
    overlay.add_overlay(&dot);

    let refresh: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[strong]
        tag,
        #[strong]
        loc,
        #[strong]
        dot,
        #[strong]
        clear_btn,
        #[strong]
        btn,
        move || {
            let active = !tag.text().trim().is_empty() || !loc.text().trim().is_empty();
            dot.set_visible(active);
            clear_btn.set_sensitive(active);
            btn.set_tooltip_text(Some(if active { "Active filters (tag or location)" } else { idle_tip }));
        }
    ));
    for e in [tag, loc] {
        e.connect_changed(glib::clone!(
            #[strong]
            refresh,
            move |_| refresh()
        ));
        // Enter: closes the popover, the filter is already applied.
        e.connect_activate(glib::clone!(
            #[strong]
            pop,
            move |_| pop.popdown()
        ));
    }
    clear_btn.connect_clicked(glib::clone!(
        #[strong]
        tag,
        #[strong]
        loc,
        move |_| {
            tag.set_text("");
            loc.set_text("");
        }
    ));
    overlay
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://zoe.bandcamp.com/album/etoile";

    fn entry(title: &str, artist: &str, url: Option<&str>) -> ListEntry {
        ListEntry::new(Item {
            title: title.into(),
            artist: artist.into(),
            url: url.map(String::from),
            kind: ItemKind::Album,
            art_url: None,
        })
    }

    /// Table with the location of `URL`'s artist and the tags of `URL`.
    fn locs(place: Option<&str>, tags: Option<&str>) -> LocFilter {
        let key = locations::artist_key(URL).unwrap();
        let map = place.map(|p| (key, (p.to_string(), text::fold(p)))).into_iter().collect();
        let tags = tags.map(|t| (URL.to_string(), text::fold(t))).into_iter().collect();
        LocFilter::new(map, tags)
    }

    #[test]
    fn cache_read_at_startup_never_replaces_what_a_read_already_added() {
        let key = locations::artist_key(URL).unwrap();
        // A background read already knows the place (and no tag); the cache, read later, says something else and brings a tag.
        let l = locs(Some("Paris"), None);
        let cached_place = (key.clone(), ("Lyon".to_string(), text::fold("Lyon")));
        let cached_tag = (URL.to_string(), text::fold("Électro"));
        l.merge_cached(([cached_place].into_iter().collect(), [cached_tag].into_iter().collect()));
        assert_eq!(l.map.borrow()[&key].0, "Paris");
        assert_eq!(l.tags.borrow()[URL], "electro");
        // A value that is not there yet is added.
        let other = ("https://other.bandcamp.com".to_string(), ("Nice".to_string(), text::fold("Nice")));
        l.merge_cached(([other].into_iter().collect(), HashMap::new()));
        assert_eq!(l.map.borrow().len(), 2);
    }

    #[test]
    fn fold_tags_removes_accents_and_joins_with_spaces() {
        assert_eq!(fold_tags(&["Électro".to_string(), "Ambient".to_string()]), "electro ambient");
    }

    #[test]
    fn empty_queries_accept_everything() {
        let e = entry("Étoile", "Zoé", None);
        assert!(entry_matches(&e, "", "", "", &locs(None, None)));
    }

    #[test]
    fn text_query_requires_each_word_in_title_or_artist_ignoring_accents() {
        let e = entry("Étoile", "Zoé", Some(URL));
        let l = locs(None, None);
        assert!(entry_matches(&e, "zoe etoile", "", "", &l));
        assert!(entry_matches(&e, "toil", "", "", &l));
        assert!(!entry_matches(&e, "zoe lune", "", "", &l));
    }

    #[test]
    fn location_query_requires_a_matching_known_location() {
        let e = entry("Étoile", "Zoé", Some(URL));
        assert!(entry_matches(&e, "", "paris", "", &locs(Some("Paris, France"), None)));
        assert!(entry_matches(&e, "", "paris france", "", &locs(Some("Paris, France"), None)));
        assert!(!entry_matches(&e, "", "berlin", "", &locs(Some("Paris, France"), None)));
        // Location not yet read, or item without a usable address: no match as soon as a location is requested.
        assert!(!entry_matches(&e, "", "paris", "", &locs(None, None)));
        assert!(!entry_matches(&entry("Étoile", "Zoé", None), "", "paris", "", &locs(Some("Paris"), None)));
    }

    #[test]
    fn tag_query_requires_matching_read_tags() {
        let e = entry("Étoile", "Zoé", Some(URL));
        assert!(entry_matches(&e, "", "", "drone", &locs(None, Some("Ambient Drone"))));
        assert!(!entry_matches(&e, "", "", "jazz", &locs(None, Some("Ambient Drone"))));
        // Tags not yet read: no match as soon as a tag is requested.
        assert!(!entry_matches(&e, "", "", "drone", &locs(None, None)));
    }

    #[test]
    fn the_three_filters_must_hold_together() {
        let e = entry("Étoile", "Zoé", Some(URL));
        let l = locs(Some("Paris"), Some("ambient"));
        assert!(entry_matches(&e, "zoe", "paris", "ambient", &l));
        assert!(!entry_matches(&e, "lune", "paris", "ambient", &l));
        assert!(!entry_matches(&e, "zoe", "lyon", "ambient", &l));
        assert!(!entry_matches(&e, "zoe", "paris", "jazz", &l));
    }
}
