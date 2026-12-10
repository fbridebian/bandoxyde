//! Discover of the bandcamp.com/discover page (`discover_web`, cursor pagination), normalized tags, and `discover_auto` which tries it
//! first then falls back to the old API (`discover`).

use super::{discover, DiscoverItem, DiscoverPage, DiscoverParams};
use crate::bandcamp::{self, json_text};
use crate::diag;
use crate::lock::lock_or_recover;
use crate::playlists::art_url_from_id;
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;

/// Number of results requested per page (`size`).
pub const WEB_PAGE_SIZE: u32 = 48;

/// Value of `DiscoverPage::total` when the server gives no total but a next page exists.
/// (`0` after a non-empty page = nothing more to load.)
pub const TOTAL_UNKNOWN: u64 = u64::MAX;

/// Normalized form of a tag (`tag_norm_names`): lowercase, spaces -> hyphens (“Field Recording” -> `field-recording`).
pub fn norm_tag(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if (c.is_whitespace() || c == '-') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// `tag_norm_names`: the chosen genre (it is a tag for Bandcamp) then the typed tags, separated by commas.
pub fn web_tags(p: &DiscoverParams) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    if p.genre != "all" && !p.genre.is_empty() {
        out.push(norm_tag(&p.genre));
    }
    for t in p.tag.split(',') {
        let n = norm_tag(t);
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// JSON body of the discover_web request. `cursor`: `"*"` for the first page.
/// `category_id` (format: 0 = all) and `time_facet_id` (time window: null = all time) are
/// sent with these fixed values; the period is filtered client-side (`window_days`).
pub fn web_body(p: &DiscoverParams, cursor: &str) -> Value {
    serde_json::json!({
        "category_id": 0,
        "tag_norm_names": web_tags(p),
        "geoname_id": p.geoname_id,
        "slice": p.sort,
        "time_facet_id": null,
        "cursor": cursor,
        "size": WEB_PAGE_SIZE,
        "include_result_types": ["a", "s"],
    })
}

const WEB_URL: &str = "https://bandcamp.com/api/discover/1/discover_web";

/// Raw response of discover_web (for `bandoxyde discover --raw`: check the real format).
pub fn discover_web_raw(p: &DiscoverParams, cursor: &str) -> Result<String> {
    bandcamp::post_json(WEB_URL, &web_body(p, cursor).to_string())
}

/// A discover_web page: the page and the cursor of the next one (`None` = last page).
pub fn discover_web(p: &DiscoverParams, cursor: &str) -> Result<(DiscoverPage, Option<String>)> {
    parse_discover_web(&discover_web_raw(p, cursor)?, p.page)
}

/// Non-empty text under key `key` (`bandLocation` is `""` when the artist has no location).
fn non_empty(v: &Value, key: &str) -> Option<String> {
    json_text(v, key).filter(|s| !s.is_empty())
}

/// Parses the discover_web response. Only reads the fields seen in a real response (`tests/fixtures/discover_web.json`); a response
/// without a `results` array is an error, so that `discover_auto` falls back to the old API.
pub fn parse_discover_web(raw: &str, page: u32) -> Result<(DiscoverPage, Option<String>)> {
    let v: Value = bandcamp::json_of(raw, "discover_web")?;
    if v.get("error").and_then(Value::as_bool).unwrap_or(false) {
        return Err(anyhow!("discover_web error: {}", non_empty(&v, "error_message").unwrap_or_else(|| "?".into())));
    }
    let Some(arr) = v.get("results").and_then(Value::as_array) else {
        return Err(anyhow!("discover_web: unexpected response format (no `results`)"));
    };
    let mut items = vec![];
    for it in arr {
        let (Some(title), Some(url)) = (non_empty(it, "title"), non_empty(it, "itemUrl")) else { continue };
        // `itemUrl` carries a useless `?from=discover_page`: it is removed.
        let url = url.split('?').next().unwrap_or("").to_string();
        if !bandcamp::is_https(&url) {
            continue;
        }
        items.push(DiscoverItem {
            title,
            artist: non_empty(it, "bandName").unwrap_or_default(),
            url,
            art_url: it.get("primaryImage").and_then(|i| i.get("imageId")).and_then(art_url_from_id),
            location: non_empty(it, "bandLocation"),
            released: non_empty(it, "releaseDate").as_deref().and_then(bandcamp::parse_release),
            // discover_web only gives `bandGenreId` (numeric): no genre name.
            genre: None,
        });
    }
    let next = non_empty(&v, "cursor").filter(|c| c != "*");
    // `resultCount` = server total. Without a next cursor, it is the last page: total 0 = “finished”
    // (otherwise “Load more” would stay displayed and fall back to the old API).
    let total = match (&next, v.get("resultCount").and_then(Value::as_u64)) {
        (None, _) => 0,
        (Some(_), Some(n)) => n,
        (Some(_), None) => TOTAL_UNKNOWN,
    };
    Ok((DiscoverPage { items, total, page }, next))
}

/// Cursors of the discover_web pagination: (filter fingerprint, page number -> cursor of that page).
/// The interface paginates by page number; here we keep the cursor of each next page. The fingerprint avoids
/// using the cursor of another search.
static CURSORS: Mutex<Option<(String, HashMap<u32, String>)>> = Mutex::new(None);

/// Discover “like the site”: discover_web first, old API as a fallback.
/// - page 0: discover_web; on failure (network, unexpected format), fall back to `discover`;
/// - page > 0: cursor kept at the previous page; without a cursor (page 0 came from the old API), `discover`.
pub fn discover_auto(p: &DiscoverParams) -> Result<DiscoverPage> {
    let fp = web_body(p, "").to_string();
    let cursor = if p.page == 0 {
        Some("*".to_string())
    } else {
        lock_or_recover(&CURSORS).as_ref().filter(|t| t.0 == fp).and_then(|t| t.1.get(&p.page).cloned())
    };
    let Some(cursor) = cursor else { return discover(p) };
    match discover_web(p, &cursor) {
        Ok((page, next)) => {
            let mut g = lock_or_recover(&CURSORS);
            if p.page == 0 || g.as_ref().map(|t| t.0 != fp).unwrap_or(true) {
                *g = Some((fp, HashMap::new()));
            }
            if let (Some(t), Some(n)) = (g.as_mut(), next) {
                t.1.insert(p.page + 1, n);
            }
            Ok(page)
        }
        Err(e) if p.page == 0 => {
            *lock_or_recover(&CURSORS) = None;
            if p.geoname_id != 0 {
                // The old API cannot filter by location: better an error than off-topic results.
                return Err(e.context("discover_web unavailable: the location filter does not exist with the old API"));
            }
            diag::report("discover", format_args!("discover_web unavailable ({e:#}): falling back to the old API"));
            discover(p)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::Release;

    #[test]
    fn normalized_tags() {
        assert_eq!(norm_tag("Field Recording"), "field-recording");
        assert_eq!(norm_tag("  Hip-Hop "), "hip-hop");
        assert_eq!(norm_tag("R&B/Soul"), "rbsoul");
        assert_eq!(norm_tag(""), "");
        let p = DiscoverParams { genre: "electronic".into(), tag: "Dark Ambient, drone, electronic".into(), ..Default::default() };
        assert_eq!(web_tags(&p), vec!["electronic", "dark-ambient", "drone"]);
        assert!(web_tags(&DiscoverParams::default()).is_empty());
    }

    #[test]
    fn discover_web_body_fields() {
        let p = DiscoverParams { genre: "jazz".into(), sort: "new".into(), geoname_id: 2988507, ..Default::default() };
        let b = web_body(&p, "*");
        assert_eq!(b["tag_norm_names"], serde_json::json!(["jazz"]));
        assert_eq!(b["slice"], "new");
        assert_eq!(b["category_id"], 0);
        assert_eq!(b["geoname_id"], 2988507);
        assert_eq!(b["cursor"], "*");
        assert_eq!(b["size"], WEB_PAGE_SIZE);
        assert!(b["time_facet_id"].is_null());
        assert_eq!(b["include_result_types"], serde_json::json!(["a", "s"]));
    }

    // Excerpt of a REAL response (`bandoxyde discover --raw`, December 6, 2026, without a cookie: nothing personal): four results kept
    // as is, except `playerData` (token stream address, never read). The format is also checked on the server by `network_discover_web`.
    const DISCOVER_WEB: &str = include_str!("../../tests/fixtures/discover_web.json");

    #[test]
    fn parsing_the_real_discover_web_response() {
        let (p, next) = parse_discover_web(DISCOVER_WEB, 0).unwrap();
        assert_eq!(p.items.len(), 4);
        let a = &p.items[0];
        assert_eq!((a.title.as_str(), a.artist.as_str()), ("Entropy", "King Gizzard & The Lizard Wizard"));
        assert_eq!(a.url, "https://kinggizzard.bandcamp.com/album/entropy");
        assert_eq!(a.art_url.as_deref(), Some("https://f4.bcbits.com/img/a743692592_9.jpg"));
        assert_eq!(a.location.as_deref(), Some("Melbourne, Australia"));
        assert_eq!(a.released, Some(Release { day: 4, month: 12, year: 2026 }));
        assert_eq!(a.genre, None);
        assert_eq!(p.items[1].location, None, "an empty location (`\"\"`) is not a location");
        assert_eq!(p.items[1].released, Some(Release { day: 20, month: 3, year: 2026 }));
        assert_eq!(p.items[3].artist, "Neotropolis Records", "for a collective album, `bandName` is the label");
        assert_eq!(next.as_deref(), Some("AoMIQvAKPXin/4ueogMrYTE5MzQzNDIwMjY="));
        assert_eq!(p.total, 6_585_539);
        assert_eq!(p.page, 0);
    }

    // Hand-written: the cases the real capture does not contain (last page, result without a title or https address, error).
    #[test]
    fn discover_web_last_page_incomplete_results_and_errors() {
        let (p, next) = parse_discover_web(r#"{"results":[]}"#, 3).unwrap();
        assert!(p.items.is_empty() && next.is_none() && p.total == 0 && p.page == 3);
        let raw = r#"{"resultCount":9,"cursor":"c","results":[
            {"title":"No URL","bandName":"Y"},
            {"title":"","itemUrl":"https://x.bandcamp.com/album/a"},
            {"title":"Http","itemUrl":"http://x.bandcamp.com/album/b"},
            {"title":"Bon","itemUrl":"https://x.bandcamp.com/track/c"}]}"#;
        let (p, _) = parse_discover_web(raw, 0).unwrap();
        assert_eq!(p.items.len(), 1);
        assert_eq!(p.items[0].url, "https://x.bandcamp.com/track/c");
        assert!(p.items[0].artist.is_empty() && p.items[0].art_url.is_none());
        let (p, next) = parse_discover_web(r#"{"results":[{"title":"A","itemUrl":"https://x.bandcamp.com/album/a"}]}"#, 0).unwrap();
        assert!(p.items.len() == 1 && next.is_none() && p.total == 0, "without a cursor: last page, even with results");
        let (p, _) = parse_discover_web(r#"{"cursor":"*","results":[]}"#, 0).unwrap();
        assert_eq!(p.total, 0, "the `*` cursor is not a next-page cursor");
        // unexpected format / error: Err (triggers the fallback)
        assert!(parse_discover_web(r#"{"foo":1}"#, 0).is_err());
        assert!(parse_discover_web(r#"{"error":true,"error_message":"nope"}"#, 0).is_err());
        assert!(parse_discover_web("not json", 0).is_err());
    }

    #[test]
    #[ignore = "network: cargo test -- --ignored"]
    fn network_discover_web() {
        let p = DiscoverParams { genre: "electronic".into(), sort: "top".into(), ..Default::default() };
        let (page, next) = discover_web(&p, "*").unwrap();
        assert!(!page.items.is_empty());
        assert!(page.items.iter().all(|i| bandcamp::is_https(&i.url)));
        assert!(next.is_some(), "no next-page cursor: `cursor` field misnamed?");
    }
}
