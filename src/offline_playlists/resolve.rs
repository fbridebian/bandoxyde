//! Resolution of entries into playable tracks: `entry_from_url` (a page → an entry) and `load_as_album` (a playlist → an album, its
//! pages reloaded in bounded parallel, or re-read from disk if the album is downloaded).

use super::ops::get_in;
use super::{config_base, LocalEntry, LocalPlaylist};
use crate::bandcamp::{self, Album, AlbumInfo, ItemKind, Track};
use anyhow::{anyhow, bail, Context, Result};
use std::path::Path;

/// Threads that reload the pages of a local playlist in parallel.
const LOAD_THREADS: usize = 4;

/// Builds the entry corresponding to a Bandcamp page URL (track or album):
/// fetches title/artist/cover from the page (with the cookie if provided).
pub fn entry_from_url(url: &str, identity: Option<&str>) -> Result<LocalEntry> {
    let url = url.trim();
    // `page_kind` also checks https and the bandcamp.com host.
    let kind = bandcamp::page_kind(url).context("the URL must be a Bandcamp /album/… or /track/… page")?;
    let html = bandcamp::fetch_page(url, identity)?;
    let info = bandcamp::parse_album_info(&html, url)?;
    // On a track page, the root of data-tralbum gives the original album (already read, made absolute and filtered by `parse_album_info`).
    let album_url = if kind == ItemKind::Track { info.page_album_url } else { None };
    Ok(LocalEntry {
        kind,
        url: url.to_string(),
        title: if info.title.is_empty() { "(untitled)".into() } else { info.title },
        artist: info.artist,
        art_url: info.art_url,
        album_url,
    })
}

/// Assembles a local playlist into a playable “album” from the resolved pages.
pub(super) fn assemble(pl: &LocalPlaylist, resolved: &[(&LocalEntry, Result<Album>)]) -> Result<Album> {
    let mut tracks: Vec<Track> = vec![];
    let mut errors: Vec<String> = vec![];
    for (e, r) in resolved {
        match r {
            Ok(a) => {
                // Each track keeps its entry's page as its album: the header
                // will show the full album info, as when playing a playlist.
                let au = e.album_url.clone().unwrap_or_else(|| e.url.clone());
                for mut t in a.tracks.clone() {
                    if t.album_url.is_none() {
                        t.album_url = Some(au.clone());
                    }
                    tracks.push(t);
                }
            }
            Err(err) => errors.push(format!("{} ({err:#})", e.title)),
        }
    }
    if tracks.is_empty() {
        let detail = if errors.is_empty() { String::new() } else { format!(": {}", errors.join(" ; ")) };
        bail!("no playable track in “{}”{detail}", pl.name);
    }
    for (i, t) in tracks.iter_mut().enumerate() {
        t.number = (i + 1) as u32; // numbering in the playlist's order
    }
    let duration_secs: f64 = tracks.iter().map(|t| t.duration_secs).sum();
    let art_url = tracks.iter().find_map(|t| t.art_url.clone());
    let about = if errors.is_empty() { None } else { Some(format!("{} entries failed: {}", errors.len(), errors.join("; "))) };
    let info = AlbumInfo {
        url: String::new(), // no Bandcamp page: the header goes through each track's album_url
        title: pl.name.clone(),
        artist: "Local playlist".to_string(),
        release: None,
        tags: vec![],
        about,
        credits: None,
        art_url,
        page_album_url: None,
        track_count: tracks.len(),
        duration_secs,
    };
    Ok(Album { info, tracks })
}

/// Reloads an entry's page. If the album was downloaded for offline use, it is re-read from disk (no network).
/// The original album stamp on the tracks (`album_url`) is set afterwards, for all entries, by `assemble`.
fn fetch_entry(e: &LocalEntry, identity: Option<&str>) -> Result<Album> {
    if let Some((a, _)) = crate::offline::try_load_album_in_roots(&e.url, &crate::offline::offline_roots()) {
        return Ok(a);
    }
    bandcamp::fetch_album_auth(&e.url, identity)
}

pub(super) fn load_as_album_in(base: &Path, name: &str, identity: Option<&str>) -> Result<Album> {
    let pl = get_in(base, name)?;
    let entries = pl.entries.clone();
    let id = identity.map(str::to_string);
    // Pages reloaded in bounded parallel (`LOAD_THREADS`; the shared HTTP agent is thread-safe).
    let n_threads = LOAD_THREADS.min(entries.len().max(1));
    let chunk = entries.len().div_ceil(n_threads).max(1);
    let mut results: Vec<Result<Album>> = entries.iter().map(|_| Err(anyhow!("entry not processed"))).collect();
    std::thread::scope(|s| {
        let mut handles = Vec::new();
        for (ci, part) in entries.chunks(chunk).enumerate() {
            let id = id.clone();
            let base_i = ci * chunk;
            handles.push(
                s.spawn(move || part.iter().enumerate().map(|(j, e)| (base_i + j, fetch_entry(e, id.as_deref()))).collect::<Vec<_>>()),
            );
        }
        for h in handles {
            if let Ok(v) = h.join() {
                for (i, r) in v {
                    results[i] = r;
                }
            }
        }
    });
    let resolved: Vec<(&LocalEntry, Result<Album>)> = pl.entries.iter().zip(results).collect();
    assemble(&pl, &resolved)
}

/// Resolves a local playlist into playable tracks: each entry reloads its page
/// (signed stream URLs would expire otherwise), with the cookie if provided.
pub fn load_as_album(name: &str, identity: Option<&str>) -> Result<Album> {
    load_as_album_in(&config_base()?, name, identity)
}
