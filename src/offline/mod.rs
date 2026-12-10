//! Offline download: an album is saved as mp3 in a dedicated
//! directory (`~/.local/share/bandoxyde/music` by default, or a chosen folder), in the form
//! `<root>/<Artist>/<Album>/NN - Title.mp3` + `cover.jpg` + `album.json` (full info).
//!
//! An index `<root>/index.json` maps page URLs (album **and** each track)
//! to the downloaded folder: when such a URL is selected, the tracks are read
//! from disk (`Track::local_file`), without network.
//!
//! Contents (public names are re-exported explicitly below: a new public function or type must
//! be added to the `pub use` list of its module; `pub(super)` items are imported by their path:
//! `super::index::save_index`):
//! - `paths.rs`: folders (`offline_roots`, `prepare_download_dir`: absolute path, created, writable), safe names
//!   (`sanitize`), an album's folder (`album_dir_for`);
//! - `index.rs`: `index.json` (`Index`, `IndexEntry`: folder, tracks obtained and expected, `load_index`, `shared_index`, `is_downloaded`, `downloaded_dir`, `DownloadedPage`, `downloaded_pages`);
//! - `download.rs`: writing an album (`download_album`, which returns a `DownloadedAlbum`: folder, tracks obtained, failed tracks; `download_album_with` adds track-by-track progress and cancellation; an index failure after placement is `index_error`, not an `Err`);
//! - `albums.rs`: re-reading (`album_from_dir`, `try_load_album`, `try_load_album_in_roots`: first root that contains the album), Downloads tab list (`OfflineAlbum`: size, expected tracks;
//!   `list_albums`, `sort_albums`), deletion (`delete_album`, `delete_albums`), merged queue (`combine_albums`), a track's local file (`find_local_track`).

mod albums;
mod download;
mod index;
mod paths;
#[cfg(test)]
mod tests;

pub use albums::{
    album_from_dir, combine_albums, delete_album, delete_albums, find_local_track, list_albums, sort_albums, try_load_album,
    try_load_album_in_roots, OfflineAlbum,
};
pub use download::{download_album, download_album_with, DownloadCancelled, DownloadedAlbum};
pub use index::{downloaded_dir, downloaded_pages, is_downloaded, load_index, shared_index, DownloadedPage, Index, IndexEntry};
pub use paths::{album_dir_for, offline_roots, prepare_download_dir, sanitize};
