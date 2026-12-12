//! Parsing of a Bandcamp page (album or track): `Track` / `Album` / `AlbumInfo` types, assembly of the info from `data-tralbum`,
//! JSON-LD and `<meta>` tags. No network access here (see `http.rs`). One file per role:
//! - `tralbum.rs`: `data-tralbum` attribute (`tralbum_json`, deserialized types, optional-field decoders);
//! - `page_meta.rs`: JSON-LD (`parse_ld`) and `<meta>` tags (`meta_content`);
//! - `dates.rs`: `Release`, `parse_release`;
//! - here: `Track` / `AlbumInfo` / `Album`, `parse_album`, `parse_album_info`, `describe_keys`, `unique_page_urls`, `json_of`, `json_text`.

mod dates;
mod page_meta;
#[cfg(test)]
mod tests;
mod tralbum;

pub use dates::{parse_release, Release};
pub(crate) use tralbum::tralbum_json;

use super::http::{absolute_https, is_https};
use anyhow::{anyhow, Context, Result};
use page_meta::{meta_content, parse_ld};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use tralbum::{text_of, TrAlbum};

/// Decodes the JSON response `raw` of an endpoint; if unreadable, the error says “unreadable {what} response”.
pub(crate) fn json_of<T: serde::de::DeserializeOwned>(raw: &str, what: &str) -> Result<T> {
    serde_json::from_str(raw).with_context(|| format!("unreadable {what} response"))
}

/// Text field `key` of a JSON object (`None` if missing or not a string): common reader for API parsers (`discover`, `playlists`).
pub(crate) fn json_text(v: &serde_json::Value, key: &str) -> Option<String> {
    v.get(key).and_then(serde_json::Value::as_str).map(str::to_string)
}

/// Size codes of a cover address (`…/img/a{id}_{size}.jpg`): 9 = 350 px, for lists, search and feeds; 16 = the full cover of an album page.
const ART_SIZE_LIST: u32 = 9;
const ART_SIZE_FULL: u32 = 16;

/// Cover address from a Bandcamp image identifier, in the given size. The identifier is a number or a string of digits only: anything
/// else (empty, a path, `..`) gives `None`, so that it can never alter the address.
fn art_url(id: &serde_json::Value, size: u32) -> Option<String> {
    let id = match id {
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => s.clone(),
        _ => return None,
    };
    Some(format!("https://f4.bcbits.com/img/a{id}_{size}.jpg"))
}

/// Cover address (350 px) from the image identifier of a list, search or feed item (`art_id`, `imageId`, `item_art_id`…).
pub(crate) fn art_url_from_id(id: &serde_json::Value) -> Option<String> {
    art_url(id, ART_SIZE_LIST)
}

/// Playable track: title, artist, duration, audio stream address (`stream_url`) or local file for a downloaded album.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub number: u32,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub stream_url: String,
    /// Key of the chosen stream (e.g. "mp3-128", "mp3-v0").
    pub quality: String,
    /// Track page (`title_link`), if the page provides one: allows adding
    /// just this track to a local playlist.
    pub url: Option<String>,
    /// Track cover (in a playlist, each track may have its own);
    /// otherwise the album's.
    pub art_url: Option<String>,
    /// Original album page (set for playlist tracks): lets the header show
    /// the same info as when playing an album directly
    /// (release date, tags, about, credits, link). `None` for an album loaded
    /// directly (the info is already the page's).
    pub album_url: Option<String>,
    /// Local mp3 file (offline download): takes priority over `stream_url`.
    #[serde(default)]
    pub local_file: Option<PathBuf>,
}

/// Identity of a Bandcamp page: the address without `?query`, without `#fragment` and without a trailing `/`. Two addresses of the
/// same page (`…/album/x`, `…/album/x/`, `…/album/x?from=embed`) give the same key.
pub fn page_key(url: &str) -> &str {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    url[..end].trim_end_matches('/')
}

/// Page addresses without duplicates, in canonical form (see `page_key`), in order of first appearance; empty addresses
/// are dropped. Used to download an album cited by several tracks only once.
pub fn unique_page_urls<I: IntoIterator<Item = String>>(urls: I) -> Vec<String> {
    let mut seen = HashSet::new();
    urls.into_iter()
        .filter_map(|u| {
            let key = page_key(&u).to_string();
            (!key.is_empty() && seen.insert(key.clone())).then_some(key)
        })
        .collect()
}

/// Album info for display. Everything is optional: a page may omit part of it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlbumInfo {
    pub url: String,
    pub title: String,
    pub artist: String,
    pub release: Option<Release>,
    pub tags: Vec<String>,
    pub about: Option<String>,
    pub credits: Option<String>,
    /// Cover (https URL).
    pub art_url: Option<String>,
    /// URL of the original album when the page is a track (root `album_url` of
    /// data-tralbum, made absolute). Used notably to index downloads.
    #[serde(default)]
    pub page_album_url: Option<String>,
    /// Number of tracks in the album (including those not streamable).
    pub track_count: usize,
    pub duration_secs: f64,
}

/// Loaded album: its information (`AlbumInfo`) and its playable tracks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Album {
    pub info: AlbumInfo,
    pub tracks: Vec<Track>,
}

fn fmt_total(secs: f64) -> String {
    let mins = (secs / 60.0).round() as u64;
    if mins >= 60 {
        format!("{} h {:02}", mins / 60, mins % 60)
    } else {
        format!("{mins} min")
    }
}

impl AlbumInfo {
    /// “March 8, 2024 · 5 tracks · 17 min” (unknown items are omitted).
    pub fn meta_line(&self) -> String {
        let mut parts = vec![];
        if let Some(r) = &self.release {
            parts.push(r.long_date());
        }
        if self.track_count > 0 {
            parts.push(format!("{} {}", self.track_count, if self.track_count == 1 { "track" } else { "tracks" }));
        }
        if self.duration_secs >= 30.0 {
            parts.push(fmt_total(self.duration_secs));
        }
        parts.join(" · ")
    }
}

/// Names of the fields recognized in the page (never the values): used for diagnostics (`bandoxyde info`).
pub fn describe_keys(html: &str) -> String {
    let names = |v: Option<&serde_json::Value>| -> String {
        v.and_then(|v| v.as_object()).map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_else(|| "(absent)".into())
    };
    let tralbum: Option<serde_json::Value> = tralbum_json(html).ok();
    let ld = parse_ld(html);
    format!(
        "data-tralbum: {}\ndata-tralbum.current: {}\nld+json: {}\nog:image: {}",
        names(tralbum.as_ref()),
        names(tralbum.as_ref().and_then(|t| t.get("current"))),
        if ld.keys.is_empty() { "(absent)".to_string() } else { ld.keys.join(", ") },
        if meta_content(html, "og:image").is_some() { "yes" } else { "no" },
    )
}

/// Album info only (without requiring a playable track) — useful when playing a playlist,
/// where a track's album may not be streamable.
pub fn parse_album_info(html: &str, page_url: &str) -> Result<AlbumInfo> {
    Ok(parse_album_parts(html, page_url)?.0)
}

fn parse_album_parts(html: &str, page_url: &str) -> Result<(AlbumInfo, Vec<Track>)> {
    let data: TrAlbum = tralbum_json(html)?;
    let cur = data.current.unwrap_or_default();
    let album = cur.title.clone().unwrap_or_default();
    let album_artist = data.artist.unwrap_or_default();
    let track_count = data.trackinfo.len();
    let duration_secs: f64 = data.trackinfo.iter().filter_map(|t| t.duration).sum();

    let ld = parse_ld(html);
    let release = [text_of(&cur.release_date), text_of(&data.album_release_date), ld.date.clone()]
        .into_iter()
        .flatten()
        .find_map(|s| parse_release(&s));
    let art_url = meta_content(html, "og:image")
        .or_else(|| ld.image.clone())
        .filter(|u| is_https(u))
        .or_else(|| [&cur.art_id, &data.art_id].into_iter().flatten().find_map(|id| art_url(id, ART_SIZE_FULL)));
    let page_album_url = data.album_url.as_deref().and_then(|u| absolute_https(page_url, u));
    let info = AlbumInfo {
        url: page_url.to_string(),
        title: album.clone(),
        artist: album_artist.clone(),
        release,
        tags: ld.tags.into_iter().take(10).collect(),
        about: text_of(&cur.about),
        credits: text_of(&cur.credits),
        art_url,
        page_album_url,
        track_count,
        duration_secs,
    };

    let tracks: Vec<Track> = data
        .trackinfo
        .into_iter()
        .enumerate()
        .filter_map(|(i, t)| {
            // No stream = track not streamable (purchase only).
            // Take the best quality offered.
            let mut files = t.file?;
            files.retain(|_, u| is_https(u)); // http:// stream or local network address: dropped, like a track without a stream
            let quality = ["mp3-v0", "mp3-320", "mp3-128"]
                .iter()
                .find(|k| files.contains_key(**k))
                .map(|k| k.to_string())
                .or_else(|| files.keys().find(|k| k.starts_with("mp3")).cloned())?;
            let url = files.get(&quality)?.clone();
            // Track page (title_link, often relative) made absolute.
            let page = t.title_link.and_then(|l| absolute_https(page_url, &l));
            Some(Track {
                number: t.track_num.unwrap_or(i as u32 + 1),
                title: t.title.unwrap_or_else(|| "(untitled)".into()),
                artist: t.artist.filter(|a| !a.is_empty()).unwrap_or_else(|| album_artist.clone()),
                album: album.clone(),
                duration_secs: t.duration.unwrap_or(0.0),
                stream_url: url,
                quality,
                url: page,
                art_url: info.art_url.clone(),
                album_url: None, // the album is already shown in full
                local_file: None,
            })
        })
        .collect();

    Ok((info, tracks))
}

/// Parses an album or track page: info + playable tracks.
pub fn parse_album(html: &str, page_url: &str) -> Result<Album> {
    let (info, tracks) = parse_album_parts(html, page_url)?;
    if tracks.is_empty() {
        return Err(anyhow!("no playable track found on this page"));
    }
    Ok(Album { info, tracks })
}
