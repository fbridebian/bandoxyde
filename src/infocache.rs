//! Disk cache of album infos (`~/.cache/bandoxyde/albums/`): when reading a playlist,
//! the header picks up the info of each track's album — the cache makes this loading
//! instant (only the first time do we wait for the network). A stale entry (older than `FRESH_SECS`)
//! is served right away and refreshed in the background.

use crate::bandcamp::{self, AlbumInfo};
use crate::fsutil::{evict_oldest, load_json, now_secs, save_json, stable_hash, EvictCounter, EVICT_EVERY};
use crate::lock::lock_or_recover;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// Age beyond which an entry is stale (served right away, then refreshed in the background).
const FRESH_SECS: u64 = 7 * 86_400;
/// Maximum number of entries kept on disk (beyond that, the oldest go).
const MAX_ENTRIES: usize = 2000;
/// Folder housekeeping: only once every `EVICT_EVERY` writes (it lists the whole folder).
static EVICT: EvictCounter = EvictCounter::new(EVICT_EVERY);

#[derive(Serialize, Deserialize)]
struct Entry {
    at: u64,
    info: AlbumInfo,
}

fn base() -> Option<PathBuf> {
    crate::fsutil::cache_base()
}

fn dir_in(base: &std::path::Path) -> PathBuf {
    base.join("bandoxyde").join("albums")
}

fn path_in(base: &std::path::Path, url: &str) -> PathBuf {
    dir_in(base).join(format!("{:016x}.json", stable_hash(url)))
}

/// Deletes the whole cache (at logout: the pre-download put the albums of the collection and the wishlist in it).
pub fn clear() {
    if let Some(b) = base() {
        let _ = std::fs::remove_dir_all(dir_in(&b));
    }
}

fn read_in(base: &std::path::Path, url: &str) -> Option<Entry> {
    load_json(&path_in(base, url)) // unreadable file or old format: start again from the network
}

fn read(url: &str) -> Option<Entry> {
    base().and_then(|b| read_in(&b, url))
}

fn write_in(base: &std::path::Path, url: &str, info: &AlbumInfo) -> Result<()> {
    let p = path_in(base, url);
    let entry = Entry { at: now_secs(), info: info.clone() };
    // atomic write 0600 (unique tmp: two refresh threads may target the same URL)
    save_json(&p, &entry)?;
    if let Some(dir) = p.parent().filter(|_| EVICT.tick()) {
        evict_oldest(dir, MAX_ENTRIES); // disk cache cap (exceeded by at most EVICT_EVERY − 1 entries)
    }
    Ok(())
}

fn write(url: &str, info: &AlbumInfo) -> Result<()> {
    let b = base().context("cache folder not found")?;
    write_in(&b, url, info)
}

/// URLs whose loading is in progress: the same page is never requested twice in parallel
/// (the interface loop triggers these loads on every track change).
static IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

/// Reserves the loading of `url`; `None` if it is already in progress. The reservation is released when the
/// token is dropped, even if the thread panics.
fn begin(url: &str) -> Option<InFlight> {
    let set = IN_FLIGHT.get_or_init(Default::default);
    let mut g = lock_or_recover(set);
    g.insert(url.to_string()).then(|| InFlight(url.to_string()))
}

struct InFlight(String);

impl Drop for InFlight {
    fn drop(&mut self) {
        if let Some(set) = IN_FLIGHT.get() {
            lock_or_recover(set).remove(&self.0);
        }
    }
}

/// Maximum number of album-info loads launched in the background at once (`prefetch`, `refresh`). Beyond that, the request is
/// dropped: these loads are optional (`album_info` reloads if needed), and they must not pile up when Bandcamp
/// slows down or limits requests (pause after a 429).
const MAX_BACKGROUND_LOADS: usize = 4;

/// Background loads in progress (counter, not a lock: see `THREADS.md`).
static ACTIVE_LOADS: AtomicUsize = AtomicUsize::new(0);

/// Slot taken among the `MAX_BACKGROUND_LOADS`; returned when dropped, even if the thread panics.
struct Slot<'a>(&'a AtomicUsize);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Takes a slot in `counter` if fewer than `max` are taken; `None` otherwise.
fn take_slot_in(counter: &AtomicUsize, max: usize) -> Option<Slot<'_>> {
    // Compare-exchange in a loop, and not `fetch_update` (deprecated, renamed `try_update` in a Rust newer than `rust-version`).
    let mut n = counter.load(Ordering::SeqCst);
    loop {
        if n >= max {
            return None;
        }
        match counter.compare_exchange_weak(n, n + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return Some(Slot(counter)),
            Err(actual) => n = actual,
        }
    }
}

fn refresh(url: &str, identity: Option<&str>) {
    let Some(token) = begin(url) else { return };
    let Some(slot) = take_slot_in(&ACTIVE_LOADS, MAX_BACKGROUND_LOADS) else { return };
    let url = url.to_string();
    let id = identity.map(str::to_string);
    let generation = crate::library::generation(); // logout during the load: the write is abandoned
    std::thread::spawn(move || {
        let (_token, _slot) = (token, slot);
        if let Ok(info) = bandcamp::fetch_album_info_auth(&url, id.as_deref()) {
            let _ = crate::library::write_if_current(generation, || write(&url, &info));
        }
    });
}

/// Album infos: served from the cache if present (refreshed in the background if
/// stale), otherwise downloaded then cached.
pub fn album_info(url: &str, identity: Option<&str>) -> Result<AlbumInfo> {
    if let Some(e) = read(url) {
        if now_secs().saturating_sub(e.at) >= FRESH_SECS {
            refresh(url, identity);
        }
        return Ok(e.info);
    }
    let generation = crate::library::generation(); // logout during the load: the write is abandoned (like `refresh` and `fill`)
    let info = bandcamp::fetch_album_info_auth(url, identity)?;
    let _ = crate::library::write_if_current(generation, || write(url, &info));
    Ok(info)
}

/// True if this URL's infos are already in the cache (even stale). Only tests for the file's presence, without
/// reading or parsing it: an unreadable file counts as present, and `album_info` then falls back to the network.
pub fn cached(url: &str) -> bool {
    base().is_some_and(|b| path_in(&b, url).is_file())
}

/// Loads the infos of `url` and caches them, unless they are already there or `clear` has been called since `generation` was read.
fn fill(url: &str, identity: Option<&str>, generation: u64) {
    if read(url).is_some() {
        return;
    }
    if let Ok(info) = bandcamp::fetch_album_info_auth(url, identity) {
        let _ = crate::library::write_if_current(generation, || write(url, &info));
    }
}

/// Background preloading of album infos (if missing from the cache).
///
/// Never blocks the caller (often the interface thread): even the disk cache read
/// happens in the background thread. A load already in progress for this URL is ignored, as is any request received
/// when `MAX_BACKGROUND_LOADS` loads are already running. A background job that chains many addresses
/// (`library::prefetch_offline`) uses `prefetch_now`, not this function.
pub fn prefetch(url: &str, identity: Option<&str>) {
    let Some(token) = begin(url) else { return };
    let Some(slot) = take_slot_in(&ACTIVE_LOADS, MAX_BACKGROUND_LOADS) else { return };
    let url = url.to_string();
    let id = identity.map(str::to_string);
    let generation = crate::library::generation(); // logout during the load: the write is abandoned
    std::thread::spawn(move || {
        let (_token, _slot) = (token, slot);
        fill(&url, id.as_deref(), generation);
    });
}

/// Like `prefetch`, but in the caller's thread, which returns once the load is done. For a background job that
/// is already running in its own thread and chains many addresses: it thus keeps the pacing (one request at a time, held back by the
/// pause after a 429) instead of launching a thread per address. Never call it from the interface thread.
pub fn prefetch_now(url: &str, identity: Option<&str>) {
    let Some(_token) = begin(url) else { return };
    fill(url, identity, crate::library::generation());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::Release;
    use std::fs;

    #[test]
    fn in_progress_reservation_exclusive_and_released_on_drop() {
        // URLs specific to this test: the set is shared between parallel tests.
        let a = "https://test-infocache.bandcamp.com/album/a";
        let b = "https://test-infocache.bandcamp.com/album/b";
        let first = begin(a).expect("first reservation");
        assert!(begin(a).is_none(), "same URL in parallel refused");
        assert!(begin(b).is_some(), "another URL remains possible");
        drop(first);
        assert!(begin(a).is_some(), "released when the token is dropped");
    }

    #[test]
    fn loading_slots_bounded_and_returned_on_drop() {
        // Counter specific to the test: `ACTIVE_LOADS` is shared between parallel tests.
        let n = AtomicUsize::new(0);
        let a = take_slot_in(&n, 2).expect("first slot");
        let _b = take_slot_in(&n, 2).expect("second slot");
        assert!(take_slot_in(&n, 2).is_none(), "cap reached: refused");
        drop(a);
        assert!(take_slot_in(&n, 2).is_some(), "a slot given back can be taken again");
    }

    #[test]
    fn in_progress_reservation_released_even_if_the_thread_panics() {
        let u = "https://test-infocache.bandcamp.com/album/panic";
        let token = begin(u).unwrap();
        let h = std::thread::spawn(move || {
            let _t = token;
            panic!("simulated failure");
        });
        assert!(h.join().is_err());
        assert!(begin(u).is_some(), "the token must be released by the panic unwinding");
    }

    #[test]
    fn round_trip() {
        // Explicit base (no environment variable): the tests stay parallel.
        let d = std::env::temp_dir().join(format!("bandoxyde-test-infocache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let info = AlbumInfo {
            url: "https://a.bandcamp.com/album/x".into(),
            title: "Lacunae".into(),
            artist: "Noah".into(),
            release: Some(Release { day: 1, month: 2, year: 2023 }),
            tags: vec!["ambient".into(), "drone".into()],
            about: Some("A quiet album.".into()),
            credits: None,
            art_url: Some("https://f4.bcbits.com/img/a123_10.jpg".into()),
            page_album_url: None,
            track_count: 6,
            duration_secs: 1140.0,
        };
        write_in(&d, "https://a.bandcamp.com/album/x", &info).unwrap();
        let e = read_in(&d, "https://a.bandcamp.com/album/x").unwrap();
        assert_eq!(e.info.title, "Lacunae");
        assert_eq!(e.info.release, Some(Release { day: 1, month: 2, year: 2023 }));
        assert_eq!(e.info.tags, vec!["ambient", "drone"]);
        assert_eq!(e.info.art_url.as_deref(), Some("https://f4.bcbits.com/img/a123_10.jpg"));
        // fresh entry served as is, stale one refreshed: in both cases we have the info
        assert!(now_secs().saturating_sub(e.at) < FRESH_SECS);
        // unknown URL: no cache
        assert!(read_in(&d, "https://a.bandcamp.com/album/other").is_none());
        let _ = fs::remove_dir_all(&d);
    }
}
