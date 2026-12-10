//! Persistent configuration of the app: `~/.config/bandoxyde/config.json` (mode 0600,
//! atomic write tmp + rename). The mp3 download directory, overridable — by default
//! `fsutil::data_root()` (`~/.local/share/bandoxyde/music`) —, the artist order of Collection / Wishlist / Downloads and the
//! sources displayed by the Playlists tab (local, online).

use crate::lock::lock_or_recover;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

/// Sources displayed by the Playlists tab: a single state at a time (“all hidden” does not exist).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaylistSources {
    /// Local and account playlists.
    #[default]
    All,
    /// Local playlists only.
    Local,
    /// Account (online) playlists only.
    Online,
}

impl PlaylistSources {
    /// The two checkboxes (local, online) → source; none or both checked: everything is displayed.
    pub fn from_shown(local: bool, online: bool) -> Self {
        match (local, online) {
            (true, false) => Self::Local,
            (false, true) => Self::Online,
            _ => Self::All,
        }
    }

    /// Are the local playlists displayed?
    pub fn shows_local(self) -> bool {
        self != Self::Online
    }

    /// Are the account playlists displayed?
    pub fn shows_online(self) -> bool {
        self != Self::Local
    }

    fn is_all(&self) -> bool {
        *self == Self::All
    }
}

/// Persistent settings of the app, kept in `config.json` (see the start of the module).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// mp3 download directory chosen in the app (`None` = default value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_dir: Option<PathBuf>,
    /// Collection: artists sorted from A to Z (otherwise by last added).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collection_sort_az: bool,
    /// Wishlist: artists sorted from A to Z (otherwise by last added).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wishlist_sort_az: bool,
    /// Playlists tab: displayed sources (all by default).
    #[serde(default, skip_serializing_if = "PlaylistSources::is_all")]
    pub playlists_sources: PlaylistSources,
    /// Downloads tab: artists sorted by last download (otherwise from A to Z).
    #[serde(default, rename = "local_sort_recent", skip_serializing_if = "std::ops::Not::not")]
    pub offline_sort_recent: bool,
}

impl Config {
    /// Effective download directory of this configuration: the saved one, otherwise the app's default. Does not touch the
    /// disk: an interface that has already read its configuration (`load`) uses it instead of `download_dir`.
    pub fn effective_download_dir(&self) -> PathBuf {
        self.download_dir.clone().unwrap_or_else(|| crate::fsutil::data_root().unwrap_or_else(|_| PathBuf::from(".")))
    }
}

fn base_dir() -> Option<PathBuf> {
    crate::fsutil::config_base()
}

fn dir_in(base: &Path) -> PathBuf {
    base.join("bandoxyde")
}

fn path_in(base: &Path) -> PathBuf {
    dir_in(base).join("config.json")
}

/// Loads the config; file missing or unreadable -> default values (never a panic).
///
/// An in-memory copy is kept and re-read only when the file changes (same principle as `offline::shared_index`): frequent
/// callers (`download_dir`, hence `offline::offline_roots`, called for each local cover and each preloaded track)
/// then cost only a `stat`. A write by this process (`save_in`) or by another (CLI) is seen on the next call.
pub fn load() -> Config {
    base_dir().map(|b| load_cached_in(&b)).unwrap_or_default()
}

/// Fingerprint of the configuration file (modification date + size): changes as soon as it is rewritten, by this process or another.
type ConfigStamp = (SystemTime, u64);
/// Fingerprint at the time of the read (`None`: file missing) and configuration read.
type CachedConfig = (Option<ConfigStamp>, Config);
static CONFIG_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedConfig>>> = OnceLock::new();

/// Takes `CONFIG_CACHE` (never during a file read; lock order: see `THREADS.md`).
fn config_cache() -> MutexGuard<'static, HashMap<PathBuf, CachedConfig>> {
    lock_or_recover(CONFIG_CACHE.get_or_init(Default::default))
}

fn config_stamp(path: &Path) -> Option<ConfigStamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Like `load_in`, with the in-memory copy of `load`: the file is re-read only if its fingerprint has changed.
pub(crate) fn load_cached_in(base: &Path) -> Config {
    let path = path_in(base);
    let stamp = config_stamp(&path);
    if let Some((cached_stamp, config)) = config_cache().get(&path) {
        if *cached_stamp == stamp {
            return config.clone();
        }
    }
    // Read outside the lock. The fingerprint was taken before: if the file changes in the meantime, it will differ on the next
    // call and the file will be re-read (never the reverse).
    let config = load_in(base);
    config_cache().insert(path, (stamp, config.clone()));
    config
}

/// Reads the configuration in `base`; file missing or unreadable: default values.
pub(crate) fn load_in(base: &Path) -> Config {
    crate::fsutil::load_json(&path_in(base)).unwrap_or_default()
}

/// Reads the configuration in `base` to MODIFY it and then rewrite it (`update_in`): one setting must not destroy the others.
/// Missing: default values. Unreadable: set aside as `config.json.corrupt-<date>` before starting over from the default
/// values (see `fsutil::load_json_for_update`).
fn load_for_update_in(base: &Path) -> Result<Config> {
    crate::fsutil::load_json_for_update(&path_in(base))
}

/// “Read → modify → rewrite” cycle of the configuration, under `store_lock`: two settings changed at the same time (threads of
/// the interface, or terminal client and interface) do not overwrite each other. All the `set_*` go through here.
fn update(change: impl FnOnce(&mut Config)) -> Result<()> {
    update_in(&base_dir().context("HOME not set")?, change)
}

/// Like `update`, in the indicated `base` folder.
fn update_in(base: &Path, change: impl FnOnce(&mut Config)) -> Result<()> {
    let _guard = crate::fsutil::store_lock();
    let mut c = load_for_update_in(base)?;
    change(&mut c);
    save_in(base, &c)
}

/// Saves the configuration in the `base` folder. Reserved to `update_in` (which holds `store_lock` for the whole read →
/// modify → rewrite cycle, see `THREADS.md`) and to tests: no public API that rewrites the file without this lock.
pub(crate) fn save_in(base: &Path, c: &Config) -> Result<()> {
    let path = path_in(base);
    let saved = crate::fsutil::save_json_durable(&path, c); // folder 0700, file 0600, atomic and durable
    config_cache().remove(&path); // the in-memory copy is stale (even on failure: the file may have changed)
    saved
}

/// Effective download directory: the saved one, otherwise the app's default.
pub fn download_dir() -> PathBuf {
    load().effective_download_dir()
}

/// Saves the default download directory (used by CLI and GTK).
pub fn set_download_dir(dir: &Path) -> Result<()> {
    update(|c| c.download_dir = Some(dir.to_path_buf()))
}

/// Saves the artist order of Collection (`wishlist` = false) or Wishlist (`wishlist` = true).
pub fn set_sort_az(wishlist: bool, az: bool) -> Result<()> {
    update(|c| {
        if wishlist {
            c.wishlist_sort_az = az;
        } else {
            c.collection_sort_az = az;
        }
    })
}

/// Saves the artist order of the Downloads tab: by last download (`recent`) or from A to Z.
pub fn set_offline_sort_recent(recent: bool) -> Result<()> {
    update(|c| c.offline_sort_recent = recent)
}

/// Saves the displayed sources of the Playlists tab.
pub fn set_playlist_sources(sources: PlaylistSources) -> Result<()> {
    update(|c| c.playlists_sources = sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn config_round_trip() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // Missing -> default.
        assert!(load_in(&base).download_dir.is_none());
        let c = Config { download_dir: Some(PathBuf::from("/tmp/my-music")), ..Config::default() };
        save_in(&base, &c).unwrap();
        assert_eq!(load_in(&base).download_dir, Some(PathBuf::from("/tmp/my-music")));
        // Unreadable file -> default, no panic.
        fs::write(path_in(&base), b"not json").unwrap();
        assert!(load_in(&base).download_dir.is_none());
        // 0600 permissions on the file.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            save_in(&base, &c).unwrap();
            let md = fs::metadata(path_in(&base)).unwrap();
            assert_eq!(md.permissions().mode() & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn playlist_sources_all_displayed_by_default() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-sources-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // Missing: everything is displayed.
        let c = load_in(&base);
        assert_eq!(c.playlists_sources, PlaylistSources::All);
        // A setting is re-read without destroying the others.
        let c =
            Config { download_dir: Some(PathBuf::from("/tmp/my-music")), playlists_sources: PlaylistSources::Local, ..Config::default() };
        save_in(&base, &c).unwrap();
        let back = load_in(&base);
        assert_eq!(back.playlists_sources, PlaylistSources::Local);
        assert!(back.playlists_sources.shows_local() && !back.playlists_sources.shows_online());
        assert_eq!(back.download_dir, Some(PathBuf::from("/tmp/my-music")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn downloaded_order_a_to_z_by_default_and_no_effect_on_the_rest() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-local-sort-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        assert!(!load_in(&base).offline_sort_recent);
        let c = Config { download_dir: Some(PathBuf::from("/tmp/my-music")), offline_sort_recent: true, ..Config::default() };
        save_in(&base, &c).unwrap();
        let back = load_in(&base);
        assert!(back.offline_sort_recent);
        assert_eq!(back.download_dir, Some(PathBuf::from("/tmp/my-music")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn settings_changed_at_the_same_time_are_not_lost() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-concurrent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // Each thread changes a different setting, several times: without a lock, a stale read erases others.
        let changes: [fn(&mut Config); 5] = [
            |c| c.collection_sort_az = true,
            |c| c.wishlist_sort_az = true,
            |c| c.offline_sort_recent = true,
            |c| c.playlists_sources = PlaylistSources::Online,
            |c| c.download_dir = Some(PathBuf::from("/tmp/my-music")),
        ];
        std::thread::scope(|s| {
            for change in changes {
                let base = &base;
                s.spawn(move || {
                    for _ in 0..20 {
                        update_in(base, change).unwrap();
                    }
                });
            }
        });
        let c = load_in(&base);
        assert!(c.collection_sort_az && c.wishlist_sort_az && c.offline_sort_recent);
        assert_eq!(c.playlists_sources, PlaylistSources::Online);
        assert_eq!(c.download_dir, Some(PathBuf::from("/tmp/my-music")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn effective_download_folder() {
        let c = Config { download_dir: Some(PathBuf::from("/tmp/my-music")), ..Config::default() };
        assert_eq!(c.effective_download_dir(), PathBuf::from("/tmp/my-music"));
        // Without a setting: the app's default (never empty).
        assert!(!Config::default().effective_download_dir().as_os_str().is_empty());
    }

    #[test]
    fn in_memory_copy_re_read_only_when_the_file_changes() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // Missing: default values.
        assert!(load_cached_in(&base).download_dir.is_none());
        // A write by `save_in` makes the copy stale: the next value is re-read.
        let c = Config { download_dir: Some(PathBuf::from("/tmp/a")), ..Config::default() };
        save_in(&base, &c).unwrap();
        assert_eq!(load_cached_in(&base).download_dir, Some(PathBuf::from("/tmp/a")));
        // File rewritten with the same size and the same modification date: the in-memory copy is served, without re-reading.
        let path = path_in(&base);
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        let text = fs::read_to_string(&path).unwrap().replace("/tmp/a", "/tmp/b");
        fs::write(&path, text).unwrap();
        fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(before).unwrap();
        assert_eq!(load_cached_in(&base).download_dir, Some(PathBuf::from("/tmp/a")));
        // Different size (a write by another process, for example): the file is re-read.
        fs::write(&path, br#"{"download_dir":"/tmp/longer-path-than-before"}"#).unwrap();
        assert_eq!(load_cached_in(&base).download_dir, Some(PathBuf::from("/tmp/longer-path-than-before")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn unreadable_config_set_aside_before_modification() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-aside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let c = Config { download_dir: Some(PathBuf::from("/tmp/my-music")), ..Config::default() };
        save_in(&base, &c).unwrap();
        assert_eq!(load_for_update_in(&base).unwrap().download_dir, Some(PathBuf::from("/tmp/my-music")));
        // Damaged: the change starts over from the default values, but the old content is kept alongside.
        fs::write(path_in(&base), b"not json").unwrap();
        assert!(load_for_update_in(&base).unwrap().download_dir.is_none());
        let aside: Vec<_> = fs::read_dir(dir_in(&base)).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
        assert_eq!(aside.len(), 1);
        assert!(aside[0].file_name().unwrap().to_string_lossy().starts_with("config.json.corrupt-"));
        assert_eq!(fs::read(&aside[0]).unwrap(), b"not json");
        let _ = fs::remove_dir_all(&base);
    }
}
