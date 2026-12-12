//! Utilities shared by the persistence modules: the app's XDG folders, private atomic write,
//! JSON read / write, capped (and confined) read of a file coming from a shared folder,
//! capping of a cache folder and a clock in Unix seconds.

use crate::lock::lock_or_recover;
use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// Global lock of the app's JSON files (local playlists, download index).
/// These files are modified in “read → modify → rewrite” cycles: atomic writing prevents
/// corruption, but not the loss of an update when two threads run the cycle at the same time.
/// To hold for the whole cycle, never during a network request, and without nesting it (not reentrant).
/// Also protects across processes (the terminal client and the interface started at the same time): a file lock (`File::lock`) on
/// `<config>/bandoxyde/store.lock` is added to the process lock. If this file cannot be opened, only the process lock
/// remains in place (as before).
static STORE_LOCK: Mutex<()> = Mutex::new(());

/// Lock held for a whole “read → modify → rewrite” cycle. Released on drop: the process lock,
/// then the closing of the file, which releases the file lock.
pub(crate) struct StoreGuard {
    _process: MutexGuard<'static, ()>,
    _file: Option<fs::File>,
}

/// Opens (creating it if needed) the lock file and waits to get the exclusive lock (`File::lock`, blocking;
/// system `Err` if the lock is not available).
fn lock_file() -> Option<fs::File> {
    let path = config_base()?.join("bandoxyde").join("store.lock");
    fs::DirBuilder::new().recursive(true).mode(0o700).create(path.parent()?).ok()?;
    let file = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(&path).ok()?;
    loop {
        match file.lock() {
            Ok(()) => return Some(file),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None, // lock unavailable (file system without locks…): the process lock will do
        }
    }
}

/// Takes the write lock of the data files (process lock, then file lock). To hold for a whole
/// read → modify → rewrite cycle.
pub(crate) fn store_lock() -> StoreGuard {
    // A thread that panicked must not block later writes forever: the file
    // itself is always consistent (atomic write).
    let process = lock_or_recover(&STORE_LOCK);
    StoreGuard { _process: process, _file: lock_file() }
}

/// `$VAR` if set and non-empty, otherwise `$HOME/<home_fallback>` (XDG convention).
fn xdg_base(var: &str, home_fallback: &str) -> Option<PathBuf> {
    match std::env::var_os(var).filter(|v| !v.is_empty()) {
        Some(x) => Some(PathBuf::from(x)),
        None => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(home_fallback)),
    }
}

/// `$XDG_CONFIG_HOME`, otherwise `~/.config`.
pub(crate) fn config_base() -> Option<PathBuf> {
    xdg_base("XDG_CONFIG_HOME", ".config")
}

/// `$XDG_CACHE_HOME`, otherwise `~/.cache`.
pub(crate) fn cache_base() -> Option<PathBuf> {
    xdg_base("XDG_CACHE_HOME", ".cache")
}

/// `$XDG_DATA_HOME`, otherwise `~/.local/share`.
pub(crate) fn data_base() -> Option<PathBuf> {
    xdg_base("XDG_DATA_HOME", ".local/share")
}

/// Default download folder dedicated to the application (`<data>/bandoxyde/music`).
pub(crate) fn data_root() -> Result<PathBuf> {
    let base = data_base().context("HOME not set")?;
    Ok(base.join("bandoxyde").join("music"))
}

/// 64-bit FNV-1a hash of a string: stable from one Rust version to another (unlike
/// `DefaultHasher`, whose algorithm is not guaranteed), hence suitable for cache file names.
pub(crate) fn stable_hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Seconds elapsed since the Unix epoch (0 if the clock is before 1970).
pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Cadence of disk cache housekeeping: `evict_oldest` lists and `stat`s the whole folder (up to
/// a few thousand files), too costly for every write. The cap may therefore be
/// exceeded by at most `EVICT_EVERY - 1` files between two cleanups.
pub(crate) const EVICT_EVERY: u64 = 50;

/// Write counter of a cache: `tick()` is true once every `every` writes,
/// the first included (a folder already too full at launch is therefore cleaned on the 1st write).
pub(crate) struct EvictCounter {
    n: std::sync::atomic::AtomicU64,
    every: u64,
}

impl EvictCounter {
    pub(crate) const fn new(every: u64) -> Self {
        Self { n: std::sync::atomic::AtomicU64::new(0), every }
    }

    /// To call after every write; true when housekeeping must be started.
    pub(crate) fn tick(&self) -> bool {
        // `checked_rem` rather than `% == 0` / `is_multiple_of` (stable only since Rust 1.90, the project targets 1.89).
        self.n.fetch_add(1, std::sync::atomic::Ordering::Relaxed).checked_rem(self.every) == Some(0)
    }
}

/// Removes the oldest entries (mtime) to get back under `max_files`.
pub(crate) fn evict_oldest(dir: &Path, max_files: usize) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, PathBuf)> =
        rd.filter_map(|e| e.ok()).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    let excess = files.len().saturating_sub(max_files);
    if excess == 0 {
        return;
    }
    files.sort_by_key(|(mt, _)| *mt);
    for (_, p) in files.into_iter().take(excess) {
        let _ = fs::remove_file(p);
    }
}

/// Atomic write (unique tmp file + rename) in mode 0600, for files that may
/// contain personal data (page URLs, covers of private playlists…).
/// The file is never readable by another user, even during the write.
/// No `fsync`: for caches, which can be rebuilt. For the person's data, see `write_atomic_durable`.
pub(crate) fn write_atomic_private(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic(p, bytes, false)
}

/// Like `write_atomic_private`, but durable: the content is written to disk (`fsync`) before the rename, and the rename
/// itself is made durable afterwards (`fsync` of the folder). Without this, a power cut may leave an empty file or the old
/// content on some file systems. For the person's data (playlists, download index, settings).
pub(crate) fn write_atomic_durable(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic(p, bytes, true)
}

fn write_atomic(p: &Path, bytes: &[u8], durable: bool) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let tmp = p.with_extension(format!("tmp-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let write_tmp = || -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
        if durable {
            f.sync_all()?;
        }
        Ok(())
    };
    if let Err(e) = write_tmp() {
        let _ = fs::remove_file(&tmp); // disk full, etc.: no stray tmp file
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, p) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if durable {
        sync_parent_dir(p);
    }
    Ok(())
}

/// Makes a rename in the folder of `p` durable (`fsync` of the folder). Best effort: some file systems do not allow it,
/// and the file is already in place anyway.
fn sync_parent_dir(p: &Path) {
    let dir = match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Like `write_atomic_private`, first creating the parent folder (mode 0700) if missing.
pub(crate) fn save_private(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    create_parent(p)?;
    write_atomic_private(p, bytes)
}

/// Like `save_private`, with `write_atomic_durable`: for the person's data.
pub(crate) fn save_private_durable(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    create_parent(p)?;
    write_atomic_durable(p, bytes)
}

fn create_parent(p: &Path) -> std::io::Result<()> {
    if let Some(dir) = p.parent() {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    Ok(())
}

/// Reads and decodes a JSON file; `None` if it is missing, unreadable or in an old format (the caller then starts from scratch).
/// For a file that may come from a shared folder (NAS): `load_json_capped`.
pub(crate) fn load_json<T: DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(p).ok()?).ok()
}

/// Like `load_json`, for a file that may come from a shared folder: it must be an ordinary file of at most `max` bytes
/// (`read_file_capped`, `what` opens the error messages), otherwise `None`: an oversized file, a pipe or a link to `/dev/zero` is never
/// loaded into memory.
pub(crate) fn load_json_capped<T: DeserializeOwned>(p: &Path, max: u64, what: &str) -> Option<T> {
    serde_json::from_slice(&read_file_capped(p, max, what).ok()?).ok()
}

/// Reads a JSON file to MODIFY it and then rewrite it (read → modify → rewrite cycle). Missing: default value.
/// Unreadable (damaged file): it is first set aside as `<name>.corrupt-<date>`, so the rewrite does not destroy the
/// only copy, then we start over from the default value. Error if the file can be neither read nor set aside: better to fail
/// than lose data. For a simple read, `load_json` is enough (unreadable: `None`, nothing is touched).
pub(crate) fn load_json_for_update<T: DeserializeOwned + Default>(p: &Path) -> Result<T> {
    let raw = match fs::read(p) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(anyhow::Error::from(e).context(format!("cannot read {}", p.display()))),
    };
    decode_or_set_aside(p, &raw)
}

/// Like `load_json_for_update`, for a file that may come from a shared folder: the file must be an ordinary file of at most `max` bytes
/// (`read_file_capped`). One that is not (too large, pipe, folder) is neither loaded nor set aside, since it is refused rather than
/// damaged: the error says so and the file stays where it is, so it is never overwritten. Missing: default value.
pub(crate) fn load_json_for_update_capped<T: DeserializeOwned + Default>(p: &Path, max: u64, what: &str) -> Result<T> {
    if matches!(fs::metadata(p), Err(ref e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(T::default());
    }
    let raw = read_file_capped(p, max, what)?;
    decode_or_set_aside(p, &raw)
}

/// Decodes `raw`, the content of the JSON file `p` read to modify it; if it is not valid, the file is set aside as
/// `<name>.corrupt-<date>` and the default value is returned (see `load_json_for_update`).
fn decode_or_set_aside<T: DeserializeOwned + Default>(p: &Path, raw: &[u8]) -> Result<T> {
    match serde_json::from_slice(raw) {
        Ok(v) => Ok(v),
        Err(e) => {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let aside = p.with_file_name(format!("{name}.corrupt-{}", now_secs()));
            fs::rename(p, &aside).with_context(|| format!("{} is unreadable ({e}) and could not be set aside", p.display()))?;
            crate::diag::report(
                "data",
                format_args!("{} unreadable ({e}): set aside in {}, starting from scratch", p.display(), aside.display()),
            );
            Ok(T::default())
        }
    }
}

/// Writes `value` as compact JSON through `save_private` (parent folder created as 0700, file as 0600, atomic write).
pub(crate) fn save_json<T: Serialize + ?Sized>(p: &Path, value: &T) -> Result<()> {
    save_private(p, &serde_json::to_vec(value)?)?;
    Ok(())
}

/// Like `save_json`, but durable (`save_private_durable`): for the person's settings.
pub(crate) fn save_json_durable<T: Serialize + ?Sized>(p: &Path, value: &T) -> Result<()> {
    save_private_durable(p, &serde_json::to_vec(value)?)?;
    Ok(())
}

/// Reads the whole file `path`, which must be an ordinary file of at most `max` bytes (`what`: “local cover”, “local track”,
/// “album.json”… opens the error messages). The type is checked before opening, because opening a named pipe blocks until a
/// writer arrives, then a second time on the opened file (the path may have changed in the meantime); reading stops at `max` + 1 bytes: a link
/// to `/dev/zero` does not fill memory. If the path comes from a shared folder and must stay within known folders: `read_file_in`.
pub(crate) fn read_file_capped(path: &Path, max: u64, what: &str) -> Result<Vec<u8>> {
    if !fs::metadata(path).with_context(|| format!("{what}: {} not found", path.display()))?.is_file() {
        bail!("{what}: not a regular file, read refused");
    }
    let file = fs::File::open(path).with_context(|| format!("{what}: cannot read {}", path.display()))?;
    if !file.metadata()?.is_file() {
        bail!("{what}: not a regular file, read refused");
    }
    let mut bytes = Vec::new();
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?; // one byte more than the cap is enough to know it is exceeded
    if bytes.len() as u64 > max {
        bail!("{what}: file too large (over {} MB), read refused", max >> 20);
    }
    Ok(bytes)
}

/// Like `read_file_capped`, for an untrusted path (the `album.json` of a shared folder or a NAS may point to any
/// file): once symbolic links are resolved, the file must be in one of the `roots` folders.
pub(crate) fn read_file_in(path: &Path, roots: &[PathBuf], max: u64, what: &str) -> Result<Vec<u8>> {
    let real = fs::canonicalize(path).with_context(|| format!("{what}: {} not found", path.display()))?;
    if !roots.iter().filter_map(|r| fs::canonicalize(r).ok()).any(|r| real.starts_with(r)) {
        bail!("{what}: outside the known folders, read refused");
    }
    read_file_capped(&real, max, what)
}

/// `file://` address of the absolute path `path`, valid as a URI (MPRIS, `Metadata::art_url`): every byte outside `A-Za-z0-9-._~/` (space,
/// accent, `#`, `?`, `%`…) is encoded as `%XX`. `file_url_path` does the reverse.
pub(crate) fn file_url(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Path designated by a `file://` address (inverse of `file_url`); `None` if the address is not `file://`. A `%` not
/// followed by two hexadecimal digits stays as is.
pub(crate) fn file_url_path(url: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let bytes = url.strip_prefix("file://")?.as_bytes();
    let hex = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if let (b'%', Some(hi), Some(lo)) = (bytes[i], hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn json_round_trip() {
        use std::collections::HashMap;
        let d = std::env::temp_dir().join(format!("bandoxyde-test-json-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let p = d.join("sub").join("x.json");
        assert_eq!(load_json::<HashMap<String, u32>>(&p), None); // absent
        let m = HashMap::from([("a".to_string(), 1_u32)]);
        save_json(&p, &m).unwrap(); // creates the missing folder
        assert_eq!(load_json::<HashMap<String, u32>>(&p), Some(m));
        fs::write(&p, b"not json").unwrap();
        assert_eq!(load_json::<HashMap<String, u32>>(&p), None); // unreadable
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn fnv_hash_reference_values() {
        // FNV-1a 64-bit reference values: if they change, the disk caches become orphaned.
        assert_eq!(stable_hash(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(stable_hash("a"), 0xaf63_dc4c_8601_ec8c);
        assert_ne!(stable_hash("https://a.bandcamp.com/album/x"), stable_hash("https://a.bandcamp.com/album/y"));
    }

    #[test]
    fn private_atomic_write() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let p = d.join("sub").join("x.bin");
        save_private(&p, b"hello").unwrap(); // creates the missing folder
        assert_eq!(fs::read(&p).unwrap(), b"hello");
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(p.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        write_atomic_private(&p, b"hello again").unwrap(); // replaces
        assert_eq!(fs::read(&p).unwrap(), b"hello again");
        // no stray tmp file
        assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn capped_json_readers_refuse_what_exceeds_the_cap_without_touching_it() {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-capped-json-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let p = d.join("x.json");
        // Missing: nothing to read, default value to update, nothing is created.
        assert_eq!(load_json_capped::<serde_json::Value>(&p, 64, "test"), None);
        assert_eq!(load_json_for_update_capped::<serde_json::Value>(&p, 64, "test").unwrap(), serde_json::Value::Null);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 0);
        // Within the cap: read as is.
        fs::write(&p, br#"{"a":1}"#).unwrap();
        assert_eq!(load_json_capped::<serde_json::Value>(&p, 64, "test").unwrap()["a"], 1);
        assert_eq!(load_json_for_update_capped::<serde_json::Value>(&p, 64, "test").unwrap()["a"], 1);
        // Over the cap: nothing read; to update, an error, and the file stays as it is (refused, not damaged: not set aside).
        assert_eq!(load_json_capped::<serde_json::Value>(&p, 5, "test"), None);
        let e = load_json_for_update_capped::<serde_json::Value>(&p, 5, "test").unwrap_err();
        assert!(format!("{e:#}").contains("too large"));
        assert_eq!(fs::read(&p).unwrap(), br#"{"a":1}"#);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        // Not an ordinary file: same.
        let folder = d.join("folder.json");
        fs::create_dir(&folder).unwrap();
        assert_eq!(load_json_capped::<serde_json::Value>(&folder, 64, "test"), None);
        assert!(load_json_for_update_capped::<serde_json::Value>(&folder, 64, "test").is_err());
        assert!(folder.is_dir());
        // Damaged but within the cap: set aside, like `load_json_for_update`.
        fs::write(&p, b"{ not json").unwrap();
        assert_eq!(load_json_for_update_capped::<serde_json::Value>(&p, 64, "test").unwrap(), serde_json::Value::Null);
        assert!(!p.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn read_for_update_sets_aside_an_unreadable_file() {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-aside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let p = d.join("x.json");
        // Missing: default value, nothing is created.
        assert_eq!(load_json_for_update::<serde_json::Value>(&p).unwrap(), serde_json::Value::Null);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 0);
        // Valid: re-read as is.
        fs::write(&p, br#"{"a":1}"#).unwrap();
        assert_eq!(load_json_for_update::<serde_json::Value>(&p).unwrap()["a"], 1);
        // Unreadable: the content is kept alongside, we start over from the default value.
        fs::write(&p, b"{ not json").unwrap();
        assert_eq!(load_json_for_update::<serde_json::Value>(&p).unwrap(), serde_json::Value::Null);
        assert!(!p.exists());
        let aside: Vec<_> = fs::read_dir(&d).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
        assert_eq!(aside.len(), 1);
        assert!(aside[0].file_name().unwrap().to_string_lossy().starts_with("x.json.corrupt-"));
        assert_eq!(fs::read(&aside[0]).unwrap(), b"{ not json");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn durable_atomic_write() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-durable-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let p = d.join("sub").join("x.bin");
        save_private_durable(&p, b"hello").unwrap(); // creates the missing folder
        assert_eq!(fs::read(&p).unwrap(), b"hello");
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        write_atomic_durable(&p, b"hello again").unwrap(); // replaces
        assert_eq!(fs::read(&p).unwrap(), b"hello again");
        assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 1, "no stray tmp file");
        // Failure (the target folder does not exist): error, and nothing is left behind.
        assert!(write_atomic_durable(&d.join("absent").join("y.bin"), b"x").is_err());
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn housekeeping_counter() {
        let c = EvictCounter::new(50);
        assert_eq!((0..120).filter(|_| c.tick()).count(), 3); // writes 0, 50 and 100 out of 120
        let c = EvictCounter::new(50);
        assert!(c.tick(), "the first write triggers housekeeping");
        assert!((1..50).all(|_| !c.tick()));
        assert!(c.tick());
    }

    #[test]
    fn eviction_keeps_the_most_recent() {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-evict-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        for i in 0..5_u64 {
            let p = d.join(format!("f{i}"));
            fs::write(&p, b"x").unwrap();
            let t = SystemTime::UNIX_EPOCH + Duration::from_secs(i);
            fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        }
        evict_oldest(&d, 3);
        let mut left: Vec<String> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left, vec!["f2", "f3", "f4"]);
        evict_oldest(&d, 100); // under the cap: nothing to do
        assert_eq!(fs::read_dir(&d).unwrap().count(), 3);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn capped_read_refuses_what_is_not_a_small_ordinary_file() {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-plafond-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let small = d.join("small.bin");
        fs::write(&small, [1u8; 64]).unwrap();
        assert_eq!(read_file_capped(&small, 64, "test").unwrap().len(), 64, "exactly at the cap: accepted");
        let e = read_file_capped(&small, 63, "test").unwrap_err();
        assert!(format!("{e:#}").contains("too large"), "{e:#}");
        // A folder, a missing file and a link to a device (`/dev/zero`: endless read) are refused without reading anything.
        assert!(read_file_capped(&d, 64, "test").is_err());
        assert!(read_file_capped(&d.join("absent"), 64, "test").is_err());
        let zero = d.join("zero.mp3");
        std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
        let e = read_file_capped(&zero, 64, "test").unwrap_err();
        assert!(format!("{e:#}").contains("not a regular file"), "{e:#}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn confined_read_refuses_a_file_outside_the_known_folders() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-confine-{}", std::process::id()));
        let (root, other) = (base.join("root"), base.join("other"));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(root.join("a.mp3"), b"ID3").unwrap();
        fs::write(other.join("secret.mp3"), b"ID3").unwrap();
        let roots = [root.clone()];
        assert_eq!(read_file_in(&root.join("a.mp3"), &roots, 64, "local track").unwrap(), b"ID3");
        assert!(read_file_in(&other.join("secret.mp3"), &roots, 64, "local track").is_err(), "file outside the known folders");
        // A symbolic link placed in the root and pointing outside, or to a device, does not bypass the rule.
        std::os::unix::fs::symlink(other.join("secret.mp3"), root.join("link.mp3")).unwrap();
        assert!(read_file_in(&root.join("link.mp3"), &roots, 64, "local track").is_err(), "symbolic link to the outside");
        std::os::unix::fs::symlink("/dev/zero", root.join("zero.mp3")).unwrap();
        assert!(read_file_in(&root.join("zero.mp3"), &roots, 64, "local track").is_err(), "symbolic link to /dev/zero");
        // Neither does `..`.
        let sneaky = root.join("..").join("other").join("secret.mp3");
        assert!(read_file_in(&sneaky, &roots, 64, "local track").is_err(), "path with `..`");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn file_address_encoded_and_decoded() {
        assert_eq!(file_url(Path::new("/home/a/cover.jpg")), "file:///home/a/cover.jpg");
        let p = Path::new("/home/a/An album é #1 100%?/cover.jpg");
        let url = file_url(p);
        assert!(url.is_ascii() && !url.contains(' ') && !url.contains('#') && !url.contains('?'), "{url}");
        assert_eq!(url, "file:///home/a/An%20album%20%C3%A9%20%231%20100%25%3F/cover.jpg");
        assert_eq!(file_url_path(&url).as_deref(), Some(p));
        // A malformed `%` stays as is; another address is not a path.
        assert_eq!(file_url_path("file:///a/100%/b%zz").as_deref(), Some(Path::new("/a/100%/b%zz")));
        assert_eq!(file_url_path("https://x/y"), None);
    }
}
