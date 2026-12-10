//! Audio bytes and pre-download: `AudioBytes` (bytes shared without copying), `Prefetch` (buffer of the next track, identified
//! by the track key) and `track_bytes` (reading a track, local file or stream, with renewal of an expired address).

use crate::bandcamp::{self, Track};
use crate::fsutil::read_file_in;
use crate::lock::lock_or_recover;
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Maximum number of pre-download attempts per track: avoids hammering
/// a dead URL (often expired) on every tick of the interface loop.
const MAX_PREFETCH_TRIES: u32 = 3;
/// Maximum wait for an ongoing pre-download that we want to play (`Prefetch::take_or_wait`): after this delay, we
/// download the track ourselves rather than wait for a thread that may have got lost.
const PREFETCH_WAIT: Duration = Duration::from_secs(90);
/// Polling interval during this wait.
const PREFETCH_POLL: Duration = Duration::from_millis(50);

/// The interface loop restarts `prefetch_next` as long as the track is not ready:
/// beyond MAX_PREFETCH_TRIES failures, we give up (the track will be skipped on auto-advance).
pub(super) fn retry_prefetch(tries: u32) -> bool {
    tries < MAX_PREFETCH_TRIES
}

/// Identity of a track for pre-download: its local file, otherwise its stream address.
/// Two different tracks never have the same key; the number in the queue is NOT an identity
/// (it changes as soon as the queue is replaced).
pub(super) fn track_key(t: &Track) -> String {
    match &t.local_file {
        Some(p) => format!("file:{}", p.display()),
        None => format!("url:{}", t.stream_url),
    }
}

/// Bytes of a track, shared between the player, the pre-download buffer and the decoder without ever being copied:
/// the `Vec<u8>` read or downloaded is simply placed in an `Arc` (whereas `Arc<[u8]>::from(Vec<u8>)` copies the whole buffer).
#[derive(Clone)]
pub(crate) struct AudioBytes(Arc<Vec<u8>>);

impl From<Vec<u8>> for AudioBytes {
    fn from(v: Vec<u8>) -> Self {
        Self(Arc::new(v))
    }
}

impl AsRef<[u8]> for AudioBytes {
    /// Allows `Cursor::new(bytes)`, hence `Decoder::new` without a copy.
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Pre-download of the next track. Everything is identified by the track KEY, never by its
/// index: bytes downloaded for the old queue therefore cannot be played in place of a
/// track of the new one (nor skew its failure counters).
#[derive(Default)]
pub(super) struct Prefetch {
    slot: Mutex<Option<(String, AudioBytes)>>,
    fails: Mutex<HashMap<String, u32>>,
    inflight: Mutex<HashSet<String>>,
}

impl Prefetch {
    pub(super) fn put(&self, key: String, bytes: AudioBytes) {
        *lock_or_recover(&self.slot) = Some((key, bytes));
    }
    /// Takes the bytes if, and only if, they are those of `key` (otherwise the buffer stays intact).
    pub(super) fn take_for(&self, key: &str) -> Option<AudioBytes> {
        let mut g = lock_or_recover(&self.slot);
        if g.as_ref().is_some_and(|(k, _)| k == key) {
            g.take().map(|(_, b)| b)
        } else {
            None
        }
    }
    /// Takes the bytes of `key`. If their pre-download is in progress, waits for it to finish (at most `PREFETCH_WAIT`)
    /// rather than downloading the same track twice. `None`: nothing ready (no pre-download, or failure).
    /// Holds no lock while waiting.
    pub(super) fn take_or_wait(&self, key: &str) -> Option<AudioBytes> {
        let deadline = std::time::Instant::now() + PREFETCH_WAIT;
        loop {
            if let Some(b) = self.take_for(key) {
                return Some(b);
            }
            if !self.is_inflight(key) {
                // The thread deposits the bytes (`put`) BEFORE withdrawing (`end`): a last try avoids missing an arrival
                // that happened between the two checks.
                return self.take_for(key);
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(PREFETCH_POLL);
        }
    }
    fn is_inflight(&self, key: &str) -> bool {
        lock_or_recover(&self.inflight).contains(key)
    }
    pub(super) fn peek_for(&self, key: &str) -> Option<AudioBytes> {
        let g = lock_or_recover(&self.slot);
        g.as_ref().filter(|(k, _)| k == key).map(|(_, b)| b.clone())
    }
    pub(super) fn has(&self, key: &str) -> bool {
        lock_or_recover(&self.slot).as_ref().is_some_and(|(k, _)| k == key)
    }
    pub(super) fn clear_slot(&self) {
        *lock_or_recover(&self.slot) = None;
    }
    pub(super) fn tries(&self, key: &str) -> u32 {
        lock_or_recover(&self.fails).get(key).copied().unwrap_or(0)
    }
    pub(super) fn bump(&self, key: &str) {
        *lock_or_recover(&self.fails).entry(key.to_string()).or_insert(0) += 1;
    }
    pub(super) fn clear_fails(&self) {
        lock_or_recover(&self.fails).clear();
    }
    /// Reserves the download of `key`; `false` if it is already in progress (no duplicate).
    pub(super) fn begin(&self, key: &str) -> bool {
        lock_or_recover(&self.inflight).insert(key.to_string())
    }
    pub(super) fn end(&self, key: &str) {
        lock_or_recover(&self.inflight).remove(key);
    }
}

/// Finds `wanted` among the (fresh) tracks of a page: by title first, then by number;
/// a page that contains only one track can only designate that one.
fn pick_fresh<'a>(list: &'a [Track], wanted: &Track) -> Option<&'a Track> {
    let norm = |s: &str| s.trim().to_lowercase();
    list.iter()
        .find(|x| norm(&x.title) == norm(&wanted.title))
        .or_else(|| list.iter().find(|x| x.number == wanted.number))
        .or_else(|| (list.len() == 1).then(|| &list[0]))
}

/// Reads the local mp3 `path`: an ordinary file (neither pipe nor device) of at most `MAX_DOWNLOAD_BYTES` (the cap of a downloaded mp3: it stays
/// readable), in one of the `roots` folders (symbolic links resolved). The path comes from an `album.json` that cannot be taken at its word
/// when the folder is shared (NAS): same guards as local covers (`covers.rs`), through `fsutil::read_file_in`.
fn read_local_track(path: &Path, roots: &[PathBuf]) -> Result<AudioBytes> {
    read_file_in(path, roots, bandcamp::MAX_DOWNLOAD_BYTES, "local track").map(AudioBytes::from)
}

/// Bytes of a track readable without network: local mp3 file (`local_file`, or a downloaded album found by the offline
/// index), read by `read_local_track`. `None`: the track must be downloaded (including when the file found by the index is refused).
fn local_bytes(t: &Track) -> Option<Result<AudioBytes>> {
    let roots = crate::offline::offline_roots();
    if let Some(p) = &t.local_file {
        return Some(read_local_track(p, &roots));
    }
    // Downloaded album found on disk (queue loaded from the network, hence without `local_file`):
    // the local file is always read, never the network.
    let bytes = crate::offline::find_local_track(t, &roots).and_then(|p| read_local_track(&p, &roots).ok())?;
    Some(Ok(bytes))
}

/// Bytes of a track: local mp3 file (see `local_bytes`) if it exists, otherwise downloaded stream. Blocks for the network time:
/// the player therefore always calls it from a loading thread (`Deck::spawn_load`), never from the audio thread.
///
/// Stream addresses are signed and eventually expire. If the download fails, the
/// original page is read again (once) to obtain a fresh address. Also returns this new
/// address when it had to be renewed, so that the caller keeps it.
pub(super) fn track_bytes(t: &Track, identity: Option<&str>) -> Result<(AudioBytes, Option<String>)> {
    if let Some(local) = local_bytes(t) {
        return local.map(|bytes| (bytes, None));
    }
    let first = match bandcamp::download(&t.stream_url) {
        Ok(b) => return Ok((b.into(), None)),
        Err(e) => e,
    };
    // No known page, unreadable page or same address: the original error is returned.
    let Some(page) = t.url.as_deref().or(t.album_url.as_deref()) else { return Err(first) };
    let fresh = bandcamp::fetch_album_auth(page, identity)
        .ok()
        .and_then(|a| pick_fresh(&a.tracks, t).map(|x| x.stream_url.clone()))
        .filter(|u| u != &t.stream_url);
    let Some(url) = fresh else { return Err(first) };
    let bytes = bandcamp::download(&url)?;
    Ok((bytes.into(), Some(url)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(n: u32, title: &str, url: &str) -> Track {
        Track {
            number: n,
            title: title.into(),
            artist: "A".into(),
            album: "B".into(),
            duration_secs: 1.0,
            stream_url: url.into(),
            quality: "mp3-128".into(),
            url: None,
            art_url: None,
            album_url: None,
            local_file: None,
        }
    }

    fn bytes(tag: u8) -> AudioBytes {
        vec![tag; 4].into()
    }

    #[test]
    fn bytes_shared_without_copy() {
        let v = vec![7_u8; 1024];
        let ptr = v.as_ptr();
        let b = AudioBytes::from(v);
        assert_eq!(b.as_ref().as_ptr(), ptr, "the conversion must not copy the buffer");
        assert_eq!(b.clone().as_ref().as_ptr(), ptr, "the clone shares the same buffer");
    }

    #[test]
    fn preload_retries_capped() {
        assert!(retry_prefetch(0));
        assert!(retry_prefetch(MAX_PREFETCH_TRIES - 1));
        assert!(!retry_prefetch(MAX_PREFETCH_TRIES));
    }

    #[test]
    fn preload_matched_by_track_identity_not_by_index() {
        let p = Prefetch::default();
        p.put(track_key(&track(2, "A2", "https://a/2")), bytes(1));
        // Another queue, another track: same position, but not the same bytes.
        let other = track_key(&track(2, "B2", "https://b/2"));
        assert!(p.take_for(&other).is_none(), "must never return the bytes of another track");
        assert!(p.peek_for(&other).is_none());
        assert!(!p.has(&other));
        // The buffer stayed intact for the right track.
        let mine = track_key(&track(2, "A2", "https://a/2"));
        assert!(p.has(&mine));
        assert_eq!(p.peek_for(&mine).unwrap().as_ref(), &[1, 1, 1, 1]);
        assert_eq!(p.take_for(&mine).unwrap().as_ref(), &[1, 1, 1, 1]);
        assert!(p.take_for(&mine).is_none(), "the bytes can only be taken once");
    }

    #[test]
    fn preload_clearing_and_overwriting() {
        let p = Prefetch::default();
        p.put("k1".into(), bytes(1));
        p.put("k2".into(), bytes(2)); // a single buffer: the most recent wins
        assert!(!p.has("k1") && p.has("k2"));
        p.clear_slot();
        assert!(!p.has("k2"));
    }

    #[test]
    fn take_or_wait_waits_for_an_ongoing_preload() {
        let p = Arc::new(Prefetch::default());
        assert!(p.take_or_wait("a").is_none(), "nothing ready or in progress: no wait");
        p.put("a".into(), vec![1, 2, 3].into());
        assert!(p.take_or_wait("a").is_some());
        assert!(p.take_or_wait("a").is_none(), "the bytes are only taken once");
        // Download in progress in another thread: we wait for it.
        assert!(p.begin("b"));
        let pf = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            pf.put("b".into(), vec![9].into());
            pf.end("b");
        });
        assert!(p.take_or_wait("b").is_some());
        t.join().unwrap();
        // Download in progress that fails: the wait stops, and it is up to the caller to download itself.
        assert!(p.begin("c"));
        let pf = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            pf.bump("c");
            pf.end("c");
        });
        assert!(p.take_or_wait("c").is_none());
        t.join().unwrap();
    }

    #[test]
    fn preload_failures_per_track_and_no_duplicate_download() {
        let p = Prefetch::default();
        assert_eq!(p.tries("a"), 0);
        p.bump("a");
        p.bump("a");
        p.bump("b");
        assert_eq!((p.tries("a"), p.tries("b")), (2, 1)); // independent counters per track
        p.clear_fails();
        assert_eq!(p.tries("a"), 0);
        assert!(p.begin("a"), "first download allowed");
        assert!(!p.begin("a"), "no second identical download in parallel");
        assert!(p.begin("b"));
        p.end("a");
        assert!(p.begin("a"), "possible again once the first has finished");
    }

    #[test]
    fn local_track_read_only_in_the_known_folders_and_if_it_is_an_ordinary_file() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-prefetch-local-{}", std::process::id()));
        let (root, other) = (base.join("root"), base.join("other"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(root.join("01.mp3"), b"ID3").unwrap();
        std::fs::write(other.join("02.mp3"), b"ID3").unwrap();
        let roots = [root.clone()];
        assert_eq!(read_local_track(&root.join("01.mp3"), &roots).unwrap().as_ref(), b"ID3");
        assert!(read_local_track(&other.join("02.mp3"), &roots).is_err(), "file outside the download folders");
        // A shared `album.json` may name a track that is a link to a device (endless read) or to the outside.
        std::os::unix::fs::symlink("/dev/zero", root.join("03.mp3")).unwrap();
        assert!(read_local_track(&root.join("03.mp3"), &roots).is_err(), "link to /dev/zero");
        std::os::unix::fs::symlink(other.join("02.mp3"), root.join("04.mp3")).unwrap();
        assert!(read_local_track(&root.join("04.mp3"), &roots).is_err(), "link to the outside");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn track_key_distinguishes_streams_and_local_files() {
        let a = track(1, "x", "https://a/1");
        let mut b = track(1, "x", "https://b/1");
        assert_ne!(track_key(&a), track_key(&b));
        b.local_file = Some("/tmp/x.mp3".into());
        assert!(track_key(&b).starts_with("file:"));
        assert_ne!(track_key(&a), track_key(&b));
    }

    #[test]
    fn fresh_choice_by_title_then_number_then_unique() {
        let page = vec![track(1, "One", "u1"), track(2, "Two", "u2"), track(3, "Three", "u3")];
        // identical title (case and spaces ignored), even if the number has changed
        assert_eq!(pick_fresh(&page, &track(9, "  two ", "")).unwrap().stream_url, "u2");
        // modified title: fallback on the number
        assert_eq!(pick_fresh(&page, &track(3, "Three (remaster)", "")).unwrap().stream_url, "u3");
        // neither title nor number: not found
        assert!(pick_fresh(&page, &track(7, "Unknown", "")).is_none());
        assert!(pick_fresh(&[], &track(1, "One", "")).is_none());
        // single-track page: it must be that one
        let single = vec![track(1, "Current title", "fresh")];
        assert_eq!(pick_fresh(&single, &track(5, "Old title", "")).unwrap().stream_url, "fresh");
    }
}
