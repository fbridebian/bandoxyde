//! Background readers of artist locations and album tags: one thread at a time, stoppable, result kept on disk
//! and sent back to the interface through events.

use crate::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// Consecutive failures (network down, rate limiting) after which a background reader stops.
const BG_MAX_FAILS: u32 = 5;
/// Number of reads between two saves of the disk cache.
const SAVE_EVERY: u32 = 25;

/// State of a background reader (artist locations or item tags): a single thread at a time, stoppable.
pub(crate) struct BgRead {
    /// Keys whose read failed during this session (no automatic retry).
    pub(crate) failed: RefCell<HashSet<String>>,
    /// A background reader is running.
    pub(crate) busy: Cell<bool>,
    /// Stop request for the background reader (field emptied, logout).
    pub(crate) stop: Arc<AtomicBool>,
}

impl BgRead {
    fn new() -> Self {
        Self { failed: RefCell::new(HashSet::new()), busy: Cell::new(false), stop: Arc::new(AtomicBool::new(false)) }
    }
}

/// Artist locations and item tags, shared by Collection, Wishlist and Feed (a single table and a single
/// background reader for each).
pub(crate) struct LocFilter {
    /// Origin of the artist's page → (displayed location, location normalized for search); empty location = no location on their page.
    pub(crate) map: RefCell<HashMap<String, (String, String)>>,
    /// Background reader of locations (one request per artist).
    pub(crate) loc_read: BgRead,
    /// Item tags (key = item page URL) → tags passed through `fold`, separated by spaces;
    /// empty string = page read, no tag. Same principle as locations, but one request per item.
    pub(crate) tags: RefCell<HashMap<String, String>>,
    /// Background reader of tags (one page per item).
    pub(crate) tag_read: BgRead,
}

/// Locations (origin → (displayed, normalized)) and tags (item address → normalized tags) of the disk cache, ready for `merge_cached`.
pub(crate) type CachedTables = (HashMap<String, (String, String)>, HashMap<String, String>);

/// Reads the disk cache (`locations.json`, `tags.json`) and normalizes it for the search. It reads the disk: never in the GTK thread
/// (`wire_lists` runs it in a thread and the result comes back as `Event::CachesLoaded`).
pub(crate) fn read_cached_tables() -> CachedTables {
    let map = locations::load()
        .into_iter()
        .map(|(k, v)| {
            let folded = text::fold(&v);
            (k, (v, folded))
        })
        .collect();
    let tags = tags::load().into_iter().map(|(k, v)| (k, fold_tags(&v))).collect();
    (map, tags)
}

impl LocFilter {
    /// Empty tables: the interface is built without reading the disk, the cache arrives with `merge_cached` (an unknown value is
    /// “not read yet”: the filters let nothing through until then).
    pub(crate) fn empty() -> Rc<LocFilter> {
        Rc::new(LocFilter::new(HashMap::new(), HashMap::new()))
    }

    /// Adds the tables read from the disk cache without replacing what a background read has already put in.
    pub(crate) fn merge_cached(&self, (locations, tags): CachedTables) {
        let mut map = self.map.borrow_mut();
        for (key, value) in locations {
            map.entry(key).or_insert(value);
        }
        let mut table = self.tags.borrow_mut();
        for (key, value) in tags {
            table.entry(key).or_insert(value);
        }
    }

    /// Given table (locations: artist origin → (location, normalized location); tags: item address → normalized tags),
    /// without reading the disk.
    pub(crate) fn new(map: HashMap<String, (String, String)>, tags: HashMap<String, String>) -> LocFilter {
        LocFilter { map: RefCell::new(map), loc_read: BgRead::new(), tags: RefCell::new(tags), tag_read: BgRead::new() }
    }
}

/// (artists whose location is known, distinct artists) in the list: progress of the location reads.
pub(super) fn location_progress(lv: &ListView) -> (usize, usize) {
    let map = lv.locs.map.borrow();
    let mut seen = HashSet::new();
    let mut known = 0;
    for obj in list_entries(&lv.store) {
        let e = obj.borrow::<ListEntry>();
        let Some(key) = e.artist_key.as_deref() else { continue };
        if seen.contains(key) {
            continue;
        }
        if map.contains_key(key) {
            known += 1;
        }
        seen.insert(key.to_owned()); // one allocation per distinct artist only
    }
    (known, seen.len())
}

/// Keys (`key_of`) of the Collection and Wishlist items whose filter field is filled (`is_active`), in list order.
fn list_keys(lists: [&ListView; 2], is_active: impl Fn(&ListView) -> bool, key_of: impl Fn(&ListEntry) -> Option<String>) -> Vec<String> {
    let mut keys = Vec::new();
    for lv in lists.into_iter().filter(|lv| is_active(lv)) {
        keys.extend(list_entries(&lv.store).filter_map(|obj| key_of(&obj.borrow::<ListEntry>())));
    }
    keys
}

/// Starts (or stops) a background reader depending on whether a filter field is filled (`active`, in Collection, Wishlist or Feed): the
/// keys given by `keys` (called only if a read can start) that are neither known (`is_known`) nor already failed
/// are read by `spawn`, in a thread, never starting two at once. Nothing is asked of Bandcamp as long as no field
/// is in use.
fn sync_bg_read(
    read: &BgRead,
    active: bool,
    keys: impl FnOnce() -> Vec<String>,
    is_known: impl Fn(&str) -> bool,
    spawn: impl FnOnce(Vec<String>, Arc<AtomicBool>),
) {
    if !active {
        read.stop.store(true, Ordering::Relaxed);
        return;
    }
    read.stop.store(false, Ordering::Relaxed);
    if read.busy.get() {
        return; // the running reader continues; its “finished” event will restart if keys remain
    }
    let todo: Vec<String> = {
        let failed = read.failed.borrow();
        let mut seen: HashSet<String> = HashSet::new();
        keys().into_iter().filter(|key| !is_known(key) && !failed.contains(key) && seen.insert(key.clone())).collect()
    };
    if todo.is_empty() {
        return;
    }
    read.busy.set(true);
    spawn(todo, read.stop.clone());
}

/// Starts (or stops) the background reading of artist locations, depending on the filled “Location” fields.
/// Only the artists of the lists (Collection, Wishlist, Feed) filtered by location are read (one request per artist, spaced by
/// `bandcamp::bulk_pause`, result kept on disk).
pub(crate) fn sync_locations(col: &ListView, wish: &ListView, feed: &FeedView, ev_tx: &async_channel::Sender<Event>) {
    let locs = &col.locs; // table shared by the three pages
    let list_active = |lv: &ListView| !lv.loc_query.borrow().is_empty();
    sync_bg_read(
        &locs.loc_read,
        list_active(col) || list_active(wish) || feed.loc_active(),
        || {
            let mut keys = list_keys([col, wish], list_active, |e| e.artist_key.clone());
            if feed.loc_active() {
                keys.extend(feed.artist_keys());
            }
            keys
        },
        |key| locs.map.borrow().contains_key(key),
        |todo, stop| {
            let ev_tx = ev_tx.clone();
            let generation = library::generation(); // read on the GTK thread, before any `clear`: see `write_if_current`
            thread::spawn(move || run_location_worker(todo, stop, generation, ev_tx));
        },
    );
}

/// (tags read, unreadable pages, items with an address) in the list: progress of the tag reads.
/// “Unreadable” = page that failed during this session (album removed, 404…): it is not re-read in a loop.
pub(super) fn tag_progress(lv: &ListView) -> (usize, usize, usize) {
    let (map, failed) = (lv.locs.tags.borrow(), lv.locs.tag_read.failed.borrow());
    let (mut known, mut unreadable, mut all) = (0, 0, 0);
    for obj in list_entries(&lv.store) {
        let Some(url) = obj.borrow::<ListEntry>().url.clone() else { continue };
        all += 1;
        if map.contains_key(&url) {
            known += 1;
        } else if failed.contains(&url) {
            unreadable += 1;
        }
    }
    (known, unreadable, all)
}

/// Starts (or stops) the background reading of tags, depending on the filled “Tag” fields.
/// Only the items of the lists (Collection, Wishlist, Feed) filtered by tag are read (one page per item, spaced by
/// `bandcamp::bulk_pause`, result kept on disk).
pub(crate) fn sync_tags(col: &ListView, wish: &ListView, feed: &FeedView, ev_tx: &async_channel::Sender<Event>) {
    let locs = &col.locs;
    let list_active = |lv: &ListView| !lv.tag_query.borrow().is_empty();
    sync_bg_read(
        &locs.tag_read,
        list_active(col) || list_active(wish) || feed.tag_active(),
        || {
            let mut keys = list_keys([col, wish], list_active, |e| e.item.url.clone());
            if feed.tag_active() {
                keys.extend(feed.tag_urls());
            }
            keys
        },
        |key| locs.tags.borrow().contains_key(key),
        |todo, stop| {
            let ev_tx = ev_tx.clone();
            let generation = library::generation(); // read on the GTK thread, before any `clear`: see `write_if_current`
            thread::spawn(move || run_tag_worker(todo, stop, generation, ev_tx));
        },
    );
}

/// Common loop of the background readers: reads each key of `todo` (`fetch`), adds it to the disk cache `cache`
/// (`to_cache`, saved by `save` every `SAVE_EVERY` reads) and sends the result to the interface (`item_event`).
/// Stops on request (`stop`) or after `BG_MAX_FAILS` consecutive failures (network down, rate limiting); a failure for which
/// `counts_as_failure` is false (permanently inaccessible page) is not an outage. A pause of `bandcamp::bulk_pause` separates two
/// reads, to stay discreet with Bandcamp. Returns (stopped on failures, last counted error).
///
/// Stop requested (field emptied, logout): no final write. Periodic writes and the final one go through
/// `library::write_if_current` (the callers), which drops them if the logout erased the cache in the meantime.
#[allow(clippy::too_many_arguments)]
fn run_bg_worker<T, V>(
    todo: Vec<String>,
    stop: &AtomicBool,
    mut cache: HashMap<String, V>,
    ev_tx: &async_channel::Sender<Event>,
    fetch: impl Fn(&str) -> anyhow::Result<T>,
    to_cache: impl Fn(&T) -> V,
    save: impl Fn(&HashMap<String, V>) -> anyhow::Result<()>,
    item_event: impl Fn(String, Result<T, String>) -> Event,
    counts_as_failure: impl Fn(&str) -> bool,
    log_label: Option<&str>,
) -> (bool, Option<String>) {
    let (mut fails, mut dirty, mut aborted, mut stopped) = (0_u32, 0_u32, false, false);
    let mut last_error: Option<String> = None;
    for key in todo {
        if stop.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        match fetch(&key) {
            Ok(t) => {
                fails = 0;
                cache.insert(key.clone(), to_cache(&t));
                dirty += 1;
                if dirty >= SAVE_EVERY {
                    let _ = save(&cache);
                    dirty = 0;
                }
                let _ = ev_tx.send_blocking(item_event(key, Ok(t)));
            }
            Err(e) => {
                let msg = err_text(e);
                if let Some(label) = log_label {
                    eprintln!("[{label}] {key}: {msg}");
                }
                if counts_as_failure(&msg) {
                    fails += 1;
                    last_error = Some(msg.clone());
                }
                let _ = ev_tx.send_blocking(item_event(key, Err(msg)));
                if fails >= BG_MAX_FAILS {
                    aborted = true;
                    break;
                }
            }
        }
        bandcamp::bulk_pause();
    }
    if dirty > 0 && !stopped {
        let _ = save(&cache);
    }
    (aborted, last_error)
}

/// Background thread: reads the tags of each item, sends them to the interface and keeps them on disk.
/// A permanently inaccessible page (404, album removed…) is simply ignored: it does not count
/// as an outage, otherwise a few deleted albums would be enough to interrupt the whole read.
fn run_tag_worker(todo: Vec<String>, stop: Arc<AtomicBool>, generation: u64, ev_tx: async_channel::Sender<Event>) {
    // Releases `tag_read.busy` even if the thread panics (see `guard`): stop “on failures”, with the internal cause.
    let mut done =
        DoneGuard::new(&ev_tx, (true, Some(INTERNAL_ERROR.to_string())), |(aborted, last_error)| Event::TagsDone { aborted, last_error });
    let (aborted, last_error) = run_bg_worker(
        todo,
        &stop,
        tags::load(),
        &ev_tx,
        tags::fetch,
        |t: &Vec<String>| t.clone(),
        |map| library::write_if_current(generation, || tags::save(map)),
        Event::Tags,
        |msg| !is_permanent_page_error(msg),
        Some("tags"),
    );
    *done = (aborted, if aborted { last_error } else { None });
}

/// Background thread: reads each artist's location, sends it to the interface and keeps it on disk.
fn run_location_worker(todo: Vec<String>, stop: Arc<AtomicBool>, generation: u64, ev_tx: async_channel::Sender<Event>) {
    // Releases `loc_read.busy` even if the thread panics (see `guard`).
    let mut done = DoneGuard::new(&ev_tx, true, |aborted| Event::LocationsDone { aborted });
    let (aborted, _) = run_bg_worker(
        todo,
        &stop,
        locations::load(),
        &ev_tx,
        locations::fetch,
        |loc: &Option<String>| loc.clone().unwrap_or_default(),
        |map| library::write_if_current(generation, || locations::save(map)),
        Event::Location,
        |_| true,
        None,
    );
    *done = aborted;
}
