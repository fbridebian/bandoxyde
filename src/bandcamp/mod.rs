//! Fetching and parsing a Bandcamp page (album or track).
//!
//! Bandcamp has no public API: playback info is in the `data-tralbum` attribute
//! of a <script> tag, in JSON format.
//!
//! Contents (public names are re-exported explicitly below: a new public function or type in
//! `http.rs` or `parse/` must be added to the matching `pub use` list, otherwise it stays invisible outside the module):
//! - `http.rs`: `ureq` agents, request pacing and 429/503 retries (`call_with_retry`, `set_rate_limit_hook`),
//!   pause of background jobs (`bulk_pause`, the app's only “politeness” pause),
//!   guards on the cookie host (`is_bandcamp_host`, `is_cookie_target`) and on the scheme of remote addresses (`is_https`, `absolute_https`: a page link made absolute, https only), `fetch_page`, `get_json`, `post_json`, `download` (cap `MAX_DOWNLOAD_BYTES`, reserved for the core: also the cap for reading a local track);
//! - `html.rs`: mini HTML tools (`extract_attr`, `extract_attr_after`, `inner_html`, `text_content`, entity decoding);
//! - `kind.rs`: `ItemKind` (album, track, artist), the kind of an item, shared by search, account lists and
//!   the Explorer, `page_kind` (kind of the page a URL points to) and `path_kind` (the same, from the path alone);
//! - `parse/`: parsing of album pages (`mod.rs`: types `Track` / `Album` / `AlbumInfo`, assembly; `tralbum.rs`: `data-tralbum`; `page_meta.rs`: JSON-LD and `<meta>`;
//!   `dates.rs`: `Release`), `parse_album`, `parse_album_info`, `parse_release`, `page_key` (identity of a page: the address without query, fragment or trailing `/`), `unique_page_urls`, `describe_keys`, and, reserved for the core, `json_of` (decoding a JSON response), `json_text` (text field of a JSON object),
//!   `tralbum_json` (decoding `data-tralbum`, the only place this attribute is read) and `art_url_from_id` (cover address from an image identifier, the only place it is built);
//! - here: `fetch_tracks_auth`, `fetch_album_auth`, `fetch_album_info_auth`, `inspect` (network + parsing).

mod html;
mod http;
mod kind;
mod parse;

pub use html::{extract_attr, extract_attr_after};
pub(crate) use html::{inner_html, text_content};
pub use http::{agent, bulk_pause, download, fetch_page, get_json, is_bandcamp_host, is_https, origin_of, post_json, set_rate_limit_hook};
pub(crate) use http::{
    agent_noredir, call_with_retry, download_capped, is_cookie_target, join_location, with_session, with_site_form, MAX_DOWNLOAD_BYTES,
    MAX_REDIRECTS,
};
pub use kind::{page_kind, path_kind, ItemKind};
pub(crate) use parse::{art_url_from_id, json_of, json_text, tralbum_json};
pub use parse::{
    describe_keys, page_key, parse_album, parse_album_info, parse_release, unique_page_urls, Album, AlbumInfo, Release, Track,
};

use anyhow::Result;

/// Downloads a page and returns its playable tracks, with the `identity` cookie if provided. The cookie is only sent to
/// bandcamp.com domains; redirects are followed by hand to keep this check
/// (a bandcamp.com subdomain may redirect to an artist's personal domain).
pub fn fetch_tracks_auth(url: &str, identity: Option<&str>) -> Result<Vec<Track>> {
    fetch_album_auth(url, identity).map(|a| a.tracks)
}

/// Album info + tracks (with the cookie if provided, same guards as above).
pub fn fetch_album_auth(url: &str, identity: Option<&str>) -> Result<Album> {
    parse_album(&fetch_page(url, identity)?, url)
}

/// Album + fields detected in the page (names only), in a single request. For diagnostics.
pub fn inspect(url: &str, identity: Option<&str>) -> Result<(Album, String)> {
    let html = fetch_page(url, identity)?;
    Ok((parse_album(&html, url)?, describe_keys(&html)))
}

/// Info of a remote page's album (with the cookie if provided).
pub fn fetch_album_info_auth(url: &str, identity: Option<&str>) -> Result<AlbumInfo> {
    let html = fetch_page(url, identity)?;
    parse_album_info(&html, url)
}
