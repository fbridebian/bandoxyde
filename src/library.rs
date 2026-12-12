//! Local library: disk cache of the collection / wishlist + incremental synchronization.
//!
//! Bandcamp returns items from newest to oldest. The full list is kept on
//! disk (instant display at launch) and only the new items are fetched: we stop
//! as soon as we come across an already known item. A full synchronization happens periodically
//! (wishlist items disappear when bought) or on demand.

use crate::account::{Account, Item, ListKind, Page};
use crate::text::{fold, words_match};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// Requested page size (falls back to 20 if Bandcamp refuses it).
const PAGE_SIZE: u32 = 100;
const FALLBACK_PAGE_SIZE: u32 = 20;
/// Maximum age of the collection cache before an automatic full resynchronization.
const COLLECTION_MAX_AGE_SECS: u64 = 7 * 86_400;
/// Same for the wishlist, which loses items when they are bought: it is rechecked more often.
const WISHLIST_MAX_AGE_SECS: u64 = 86_400;
/// Items per list pre-downloaded by default (app and `bandoxyde offline`).
pub const DEFAULT_PREFETCH_MAX: usize = 100;

/// Operation to apply to the displayed list.
#[derive(Debug, Clone)]
pub enum Msg {
    /// Replaces the whole list.
    Replace(Vec<Item>),
    /// Inserts items at the given position.
    Insert { at: usize, items: Vec<Item> },
}

/// Page source (implemented by `Account`; simulated in tests).
pub trait Fetch {
    fn page(&self, kind: ListKind, fan_id: i64, token: Option<&str>, count: u32) -> Result<Page>;
}

impl Fetch for Account {
    fn page(&self, kind: ListKind, fan_id: i64, token: Option<&str>, count: u32) -> Result<Page> {
        self.items(kind, fan_id, token, count).map(|(p, _)| p)
    }
}

/// Contents of the disk cache of an account list: the items and the date of the last full synchronization.
#[derive(Serialize, Deserialize)]
pub struct Cached {
    /// Date (Unix seconds) of the last *full* synchronization.
    pub full_at: u64,
    pub items: Vec<Item>,
}

/// Uniqueness key of an item: its address, or else “artist|title”.
pub fn key(it: &Item) -> String {
    match &it.url {
        Some(u) => u.clone(),
        None => format!("{}|{}", it.artist, it.title),
    }
}

/// Text in which an item is searched: title + artist, passed through `fold`. To compute once per
/// item (when it is inserted in the list) and reuse with `words_match` on every keystroke.
pub fn search_text(item: &Item) -> String {
    fold(&format!("{} {}", item.title, item.artist))
}

/// True if `item` matches the query (already passed through `fold`). All words must be present.
/// Recomputes the search text on every call: to filter a long list, precompute `search_text`.
pub fn matches(item: &Item, folded_query: &str) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    words_match(&search_text(item), folded_query)
}

fn kind_name(kind: ListKind) -> &'static str {
    match kind {
        ListKind::Collection => "collection",
        ListKind::Wishlist => "wishlist",
    }
}

/// App cache folder (`$XDG_CACHE_HOME/bandoxyde`, otherwise `~/.cache/bandoxyde`), to show it to the person;
/// `None` if neither `XDG_CACHE_HOME` nor `HOME` is set.
pub fn cache_dir() -> Option<PathBuf> {
    Some(crate::fsutil::cache_base()?.join("bandoxyde"))
}

fn dir() -> Option<PathBuf> {
    Some(cache_dir()?.join("library"))
}

fn path(kind: ListKind, fan_id: i64) -> Option<PathBuf> {
    Some(dir()?.join(format!("{}-{fan_id}.json", kind_name(kind))))
}

/// Pre-downloads, for offline consultation, the album info and covers
/// of the first `max` entries of the collection and wishlist (already in the disk cache:
/// nothing is downloaded again). A short pause between two network downloads
/// to stay discreet with Bandcamp. Returns the number of items processed.
///
/// The job lasts several minutes: the cache generation (`generation`) is read at the start and compared before each item. If
/// `clear` was called in the meantime (logout), the loop stops without sending anything more with the old cookie.
pub fn prefetch_offline(identity: Option<&str>, fan_id: i64, max: usize) -> usize {
    let started = generation();
    let mut n = 0;
    for kind in [ListKind::Collection, ListKind::Wishlist] {
        let Some(cached) = load(kind, fan_id) else { continue };
        for it in cached.items.iter().take(max) {
            if generation() != started {
                return n; // logout during the pre-download: give up
            }
            let mut network = false;
            if let Some(u) = &it.url {
                if !crate::infocache::cached(u) {
                    crate::infocache::prefetch_now(u, identity); // in this thread: one request at a time
                    network = true;
                }
            }
            if let Some(a) = &it.art_url {
                if !crate::covers::is_cached(a) {
                    let _ = crate::covers::fetch(a);
                    network = true;
                }
            }
            if network {
                // Bandcamp limits the volume of HTML pages (~100 requests before a 429):
                // background task, so we space them out to never saturate.
                crate::bandcamp::bulk_pause();
            }
            n += 1;
        }
    }
    n
}

/// Reads the disk cache of list `kind` of fan `fan_id`; `None` if it is missing or unreadable.
pub fn load(kind: ListKind, fan_id: i64) -> Option<Cached> {
    crate::fsutil::load_json(&path(kind, fan_id)?) // unreadable file or old format: start from scratch
}

/// Writes the list's disk cache (atomic write, mode 0600).
pub fn save(kind: ListKind, fan_id: i64, cached: &Cached) -> Result<()> {
    let p = path(kind, fan_id).context("cache folder not found")?;
    // Personal data (your collection): folder and file reserved to your user.
    crate::fsutil::save_json(&p, cached) // folder 0700, file 0600, atomic
}

/// Removes from the disk cache the item with URL `url` (e.g. removed from the wishlist); returns true if it was there.
/// Without this, incremental sync would only notice at the next full sync.
pub fn remove_cached(kind: ListKind, fan_id: i64, url: &str) -> Result<bool> {
    // The whole read → modify → write cycle under `store_lock`, like the erasing of `clear`: a logout cannot slip in between and see
    // its erasing undone (the cache then reads as missing: nothing is written), and another writer of the store is not overwritten.
    // `save` does not take the lock (not reentrant).
    let _guard = crate::fsutil::store_lock();
    let Some(mut c) = load(kind, fan_id) else { return Ok(false) };
    let before = c.items.len();
    c.items.retain(|it| it.url.as_deref() != Some(url));
    let changed = c.items.len() != before;
    if changed {
        save(kind, fan_id, &c)?;
    }
    Ok(changed)
}

/// Generation of the account caches: `clear` increments it. A background thread that rewrites a whole table (lists, tags, locations) reads the
/// generation when starting and only writes if it has not changed (`write_if_current`): a cache erased at logout cannot
/// reappear from the pen of a thread still running.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Current generation of the account caches, to read when launching a background job (before reading any data) and then to
/// pass to `write_if_current`.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

/// Runs `write` (writing of an account cache) if `clear` has not been called since `expected` was read by `generation`;
/// otherwise writes nothing and returns `Ok`. The check and the write happen under `store_lock`, like the erasing of `clear`: the write
/// therefore happens before the erasing (which wins) or does not happen. `write` does not take `store_lock` (not reentrant) and does no network.
pub fn write_if_current(expected: u64, write: impl FnOnce() -> Result<()>) -> Result<()> {
    write_if(&GENERATION, expected, write)
}

fn write_if(epoch: &AtomicU64, expected: u64, write: impl FnOnce() -> Result<()>) -> Result<()> {
    let _guard = crate::fsutil::store_lock();
    if epoch.load(Ordering::SeqCst) != expected {
        return Ok(());
    }
    write()
}

/// Deletes everything the account left in cache (at logout): lists, tags (they reveal the contents of the collection), locations
/// (followed artists), album infos (`infocache`, fed by the pre-download) and covers. Background writes still in
/// progress are neutralized by the generation (`write_if_current`), including those of `infocache` and `covers`; the pre-download
/// (`prefetch_offline`) stops by itself. Only a write already started at the time of the erasing can still leave a file.
pub fn clear() {
    {
        let _guard = crate::fsutil::store_lock();
        GENERATION.fetch_add(1, Ordering::SeqCst);
        if let Some(d) = dir() {
            let _ = fs::remove_dir_all(d);
        }
        crate::locations::clear();
        crate::tags::clear();
    }
    crate::infocache::clear();
    crate::covers::clear();
}

/// `save`, unless `clear` has been called since `generation` was read (see `write_if_current`).
fn save_if_current(generation: u64, kind: ListKind, fan_id: i64, cached: &Cached) -> Result<()> {
    write_if_current(generation, || save(kind, fan_id, cached))
}

fn fetch_page(f: &dyn Fetch, kind: ListKind, fan: i64, token: Option<&str>, size: &mut u32) -> Result<Page> {
    match f.page(kind, fan, token, *size) {
        Err(_) if *size > FALLBACK_PAGE_SIZE => {
            *size = FALLBACK_PAGE_SIZE;
            f.page(kind, fan, token, *size)
        }
        r => r,
    }
}

fn keys(items: &[Item]) -> Vec<String> {
    items.iter().map(key).collect()
}

/// Synchronizes a list. `emit` receives the updates to apply to the display, as they come.
/// `now` = Unix seconds. Pages follow each other at the minimum request pacing (`bandcamp/http.rs`), without any extra pause.
/// Recent cache and no explicit request: `sync_incremental` (new items only); otherwise `sync_full` (the whole list).
pub fn sync(f: &dyn Fetch, kind: ListKind, fan_id: i64, full_refresh: bool, now: u64, emit: &mut dyn FnMut(Msg)) -> Result<()> {
    let generation = generation(); // read before reading the cache: a logout during the sync prevents the final write
    let cached = load(kind, fan_id);
    if let Some(c) = &cached {
        emit(Msg::Replace(c.items.clone())); // immediate display
    }
    let max_age: u64 = match kind {
        ListKind::Collection => COLLECTION_MAX_AGE_SECS,
        ListKind::Wishlist => WISHLIST_MAX_AGE_SECS,
    };
    match cached {
        Some(c) if !full_refresh && !c.items.is_empty() && now.saturating_sub(c.full_at) < max_age => {
            sync_incremental(f, kind, fan_id, generation, c, emit)
        }
        other => sync_full(f, kind, fan_id, generation, other, now, emit),
    }
}

/// Incremental synchronization: reads pages from the top up to the first already known item, and inserts the new items at the head.
fn sync_incremental(f: &dyn Fetch, kind: ListKind, fan_id: i64, generation: u64, cached: Cached, emit: &mut dyn FnMut(Msg)) -> Result<()> {
    let mut size = PAGE_SIZE;
    let mut token: Option<String> = None;
    let known: HashSet<String> = cached.items.iter().map(key).collect();
    let mut new_items: Vec<Item> = vec![];
    let mut new_keys: HashSet<String> = HashSet::new();
    loop {
        let page = fetch_page(f, kind, fan_id, token.as_deref(), &mut size)?;
        let mut reached = false;
        let mut fresh = vec![];
        for it in page.items {
            let k = key(&it);
            if known.contains(&k) {
                reached = true;
                break;
            }
            if new_keys.insert(k) {
                fresh.push(it);
            }
        }
        if !fresh.is_empty() {
            emit(Msg::Insert { at: new_items.len(), items: fresh.clone() });
            new_items.extend(fresh);
        }
        token = page.last_token;
        if reached || !page.more_available || token.is_none() {
            break;
        }
    }
    if !new_items.is_empty() {
        new_items.extend(cached.items);
        save_if_current(generation, kind, fan_id, &Cached { full_at: cached.full_at, items: new_items })?;
    }
    Ok(())
}

/// Full synchronization: first time, stale cache or explicit request. `cached`: the cache already displayed, if any.
fn sync_full(
    f: &dyn Fetch,
    kind: ListKind,
    fan_id: i64,
    generation: u64,
    cached: Option<Cached>,
    now: u64,
    emit: &mut dyn FnMut(Msg),
) -> Result<()> {
    let mut size = PAGE_SIZE;
    let mut token: Option<String> = None;
    let first_time = cached.is_none();
    let old_keys = cached.as_ref().map(|c| keys(&c.items)).unwrap_or_default();
    let mut all: Vec<Item> = vec![];
    let mut seen: HashSet<String> = HashSet::new();
    loop {
        let page = fetch_page(f, kind, fan_id, token.as_deref(), &mut size)?;
        let fresh: Vec<Item> = page.items.into_iter().filter(|it| seen.insert(key(it))).collect();
        if first_time && !fresh.is_empty() {
            // Nothing displayed: items are shown as they arrive.
            emit(Msg::Insert { at: all.len(), items: fresh.clone() });
        }
        all.extend(fresh);
        token = page.last_token;
        if !page.more_available || token.is_none() {
            break;
        }
    }
    // Cache already displayed: replaced only if something changed.
    if !first_time && keys(&all) != old_keys {
        emit(Msg::Replace(all.clone()));
    }
    save_if_current(generation, kind, fan_id, &Cached { full_at: now, items: all })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::ItemKind;
    use std::cell::{Cell, RefCell};

    fn item(n: usize) -> Item {
        Item {
            title: format!("T{n}"),
            artist: "A".into(),
            url: Some(format!("https://a.bandcamp.com/album/{n}")),
            kind: ItemKind::Album,
            art_url: None,
        }
    }

    /// Fake server: `items` from newest to oldest, pages of at most `cap` items.
    struct Mock {
        items: RefCell<Vec<Item>>,
        cap: usize,
        calls: Cell<u32>,
        fail_above: Option<u32>,
    }
    impl Fetch for Mock {
        fn page(&self, _k: ListKind, _f: i64, token: Option<&str>, count: u32) -> Result<Page> {
            self.calls.set(self.calls.get() + 1);
            if let Some(max) = self.fail_above {
                if count > max {
                    anyhow::bail!("count too large");
                }
            }
            let start: usize = token.map(|t| t.parse().unwrap()).unwrap_or(0);
            let n = (count as usize).min(self.cap);
            let items = self.items.borrow();
            let end = (start + n).min(items.len());
            Ok(Page { items: items[start..end].to_vec(), last_token: Some(end.to_string()), more_available: end < items.len() })
        }
    }

    /// `XDG_CACHE_HOME` is an environment variable of the whole process, and tests run in parallel:
    /// this lock lets only one test at a time through a temporary cache folder.
    static CACHE_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_cache_dir<T>(name: &str, f: impl FnOnce() -> T) -> T {
        let _lock = CACHE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("bandoxyde-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        std::env::set_var("XDG_CACHE_HOME", &d);
        let r = f();
        let _ = fs::remove_dir_all(&d);
        r
    }

    fn run(m: &Mock, full: bool, now: u64) -> Vec<Msg> {
        let mut out = vec![];
        sync(m, ListKind::Collection, 7, full, now, &mut |x| out.push(x)).unwrap();
        out
    }

    #[test]
    fn write_if_no_longer_writes_when_the_generation_changed() {
        let epoch = AtomicU64::new(0);
        let written = Cell::new(0);
        let current = epoch.load(Ordering::SeqCst);
        write_if(&epoch, current, || {
            written.set(written.get() + 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(written.get(), 1, "generation unchanged: we write");
        epoch.fetch_add(1, Ordering::SeqCst); // what `clear` does
        write_if(&epoch, current, || {
            written.set(written.get() + 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(written.get(), 1, "cache cleared since: nothing is written");
        assert!(write_if(&epoch, epoch.load(Ordering::SeqCst), || anyhow::bail!("failure")).is_err(), "the write error is returned");
    }

    #[test]
    fn clearing_removes_the_whole_account_cache_and_stops_a_stale_sync_from_rewriting_it() {
        with_cache_dir("clear", || {
            let base = crate::fsutil::cache_base().unwrap().join("bandoxyde");
            let m = Mock { items: RefCell::new((0..3).map(item).collect()), cap: 10, calls: Cell::new(0), fail_above: None };
            run(&m, true, 1); // writes library/collection-7.json
            crate::tags::save(&[("https://a.bandcamp.com/album/1".to_string(), vec!["ambient".to_string()])].into()).unwrap();
            crate::locations::save(&[("https://a.bandcamp.com".to_string(), "Lille".to_string())].into()).unwrap();
            for sub in ["albums", "covers"] {
                fs::create_dir_all(base.join(sub)).unwrap();
                fs::write(base.join(sub).join("x"), b"x").unwrap();
            }
            let before = generation();
            clear();
            for gone in ["library", "tags.json", "locations.json", "albums", "covers"] {
                assert!(!base.join(gone).exists(), "{gone} must have disappeared");
            }
            // A write decided before `clear` (stale generation) revives nothing.
            save_if_current(before, ListKind::Collection, 7, &Cached { full_at: 1, items: vec![item(0)] }).unwrap();
            assert!(!base.join("library").exists(), "the write from before the logout is dropped");
            // A write decided after (new login) goes through.
            save_if_current(generation(), ListKind::Collection, 7, &Cached { full_at: 1, items: vec![item(0)] }).unwrap();
            assert!(load(ListKind::Collection, 7).is_some());
        });
    }

    #[test]
    fn search_text_and_matching() {
        let it = Item { title: "Resurrection Song".into(), artist: "BÄRLIN".into(), url: None, kind: ItemKind::Track, art_url: None };
        assert!(matches(&it, ""));
        assert!(matches(&it, "barlin"));
        assert!(matches(&it, "resurrection barlin")); // words out of order
        assert!(matches(&it, "res song"));
        assert!(!matches(&it, "barlin xyz"));
        // precomputed text: same result as `matches`
        let hay = search_text(&it);
        assert_eq!(hay, "resurrection song barlin");
        for q in ["", "barlin", "resurrection barlin", "res song", "barlin xyz"] {
            assert_eq!(words_match(&hay, q), matches(&it, q), "query {q:?}");
        }
    }

    #[test]
    fn sync_scenarios() {
        with_cache_dir("sync", || {
            let m = Mock { items: RefCell::new((0..250).map(item).collect()), cap: 100, calls: Cell::new(0), fail_above: None };

            // 1. First launch: everything is loaded in chunks, 3 pages of 100/100/50.
            let msgs = run(&m, false, 1_000);
            assert_eq!(m.calls.get(), 3);
            let shown: usize = msgs
                .iter()
                .map(|x| match x {
                    Msg::Insert { items, .. } => items.len(),
                    _ => 0,
                })
                .sum();
            assert_eq!(shown, 250);
            assert_eq!(load(ListKind::Collection, 7).unwrap().items.len(), 250);

            // 2. Relaunch with nothing new: cache display + 1 single request, nothing inserted.
            m.calls.set(0);
            let msgs = run(&m, false, 2_000);
            assert!(matches!(&msgs[0], Msg::Replace(v) if v.len() == 250));
            assert_eq!(msgs.len(), 1);
            assert_eq!(m.calls.get(), 1);

            // 3. Three new items at the top: inserted at the very top, without downloading everything again.
            m.items.borrow_mut().splice(0..0, (1000..1003).map(item));
            m.calls.set(0);
            let msgs = run(&m, false, 3_000);
            assert_eq!(m.calls.get(), 1);
            match &msgs[1] {
                Msg::Insert { at, items } => assert_eq!((*at, items.len()), (0, 3)),
                _ => panic!("insertion expected"),
            }
            assert_eq!(load(ListKind::Collection, 7).unwrap().items.len(), 253);

            // 4. More than 100 new items: the following pages are inserted after the previous ones.
            m.items.borrow_mut().splice(0..0, (2000..2150).map(item));
            let msgs = run(&m, false, 4_000);
            let ats: Vec<usize> = msgs.iter().filter_map(|x| if let Msg::Insert { at, .. } = x { Some(*at) } else { None }).collect();
            assert_eq!(ats, vec![0, 100]);
            assert_eq!(load(ListKind::Collection, 7).unwrap().items.len(), 403);

            // 5. A periodic full sync detects removals.
            m.items.borrow_mut().remove(10);
            let msgs = run(&m, true, 5_000);
            assert!(msgs.iter().any(|x| matches!(x, Msg::Replace(v) if v.len() == 402)));
            assert_eq!(load(ListKind::Collection, 7).unwrap().items.len(), 402);

            // 6. Cache older than `COLLECTION_MAX_AGE_SECS`: automatic full resynchronization.
            m.calls.set(0);
            run(&m, false, 5_000 + 8 * 86_400);
            assert!(m.calls.get() >= 5);

            // 7. If Bandcamp refuses 100 per page, fall back to 20.
            let m2 = Mock { items: RefCell::new((0..45).map(item).collect()), cap: 100, calls: Cell::new(0), fail_above: Some(20) };
            let mut got = vec![];
            sync(&m2, ListKind::Wishlist, 7, false, 1, &mut |x| got.push(x)).unwrap();
            assert_eq!(load(ListKind::Wishlist, 7).unwrap().items.len(), 45);

            // 8. Unreadable cache file: start from scratch without crashing.
            fs::write(path(ListKind::Collection, 7).unwrap(), b"not json").unwrap();
            assert!(load(ListKind::Collection, 7).is_none());

            // 9. Restricted permissions on the cache.
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path(ListKind::Wishlist, 7).unwrap()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);

            clear();
            assert!(load(ListKind::Wishlist, 7).is_none());
        });
    }

    #[test]
    fn removal_from_the_cache_after_a_logout_does_not_bring_the_file_back() {
        with_cache_dir("remove-after-clear", || {
            let base = crate::fsutil::cache_base().unwrap().join("bandoxyde");
            let m = Mock { items: RefCell::new((0..3).map(item).collect()), cap: 10, calls: Cell::new(0), fail_above: None };
            run(&m, false, 1);
            clear();
            assert!(!remove_cached(ListKind::Collection, 7, "https://a.bandcamp.com/album/1").unwrap());
            assert!(!base.join("library").exists(), "nothing is written back once the cache is erased");
        });
    }

    #[test]
    fn cache_removal_removes_only_the_given_address() {
        with_cache_dir("remove-cached", || {
            let m = Mock { items: RefCell::new((0..3).map(item).collect()), cap: 10, calls: Cell::new(0), fail_above: None };
            run(&m, false, 1);
            assert!(remove_cached(ListKind::Collection, 7, "https://a.bandcamp.com/album/1").unwrap());
            let urls: Vec<_> = load(ListKind::Collection, 7).unwrap().items.into_iter().filter_map(|i| i.url).collect();
            assert_eq!(urls, ["https://a.bandcamp.com/album/0", "https://a.bandcamp.com/album/2"]);
            assert!(!remove_cached(ListKind::Collection, 7, "https://a.bandcamp.com/album/1").unwrap());
        });
    }
}
