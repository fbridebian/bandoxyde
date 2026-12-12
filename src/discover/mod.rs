//! Bandcamp global search and “discover” — undocumented JSON APIs of bandcamp.com,
//! usable without a cookie (no secret is sent to them):
//!
//! - search   : POST /api/bcsearch_public_api/1/autocomplete_elastic
//! - discover: GET  /api/discover/2/get?g=&s=&p=&f=all[&t=]  (the server's `w` parameter
//!   only accepts 0/90/365 — any other value returns 0 results — so filtering
//!   by period is done client-side, see `item_matches`)
//!
//! - discover_web: POST /api/discover/1/discover_web (the one of the bandcamp.com/discover page; cursor
//!   pagination). The `network_discover_web` test checks the essentials of the response on the real server (results, https addresses,
//!   cursor); parsing only reads the fields seen in a real response (`tests/fixtures/discover_web.json`, undocumented API), and the
//!   raw response can be re-read with `bandoxyde discover --raw`. `discover_auto` tries it first and falls back to the old `discover/2/get` API if it fails.
//!
//! With the old API, location and period are not reliable server parameters (tested):
//! they are filtered client-side on each item's `location_text` and `publish_date`.
//!
//! Contents:
//! - here: sorts and time windows, dates, `DiscoverParams` / `DiscoverItem` / `DiscoverPage`, the old API (`discover`,
//!   `parse_discover`) and client-side filtering (`item_matches`);
//! - `search.rs`: global search and an artist's albums (`SearchHit`);
//! - `web.rs`: `discover_web` (bandcamp.com/discover page), normalized tags, `discover_auto`;
//! - `places.rs`: place search (`geoname_search`).
//!
//! The public names of the submodules are re-exported explicitly below: a new public name must be added to the matching
//! `pub use` list, otherwise it stays invisible outside the module.

use crate::bandcamp::{self, art_url_from_id, json_text, Release};
use anyhow::{anyhow, Result};
use serde_json::Value;

mod places;
mod search;
mod web;

pub use places::{parse_places, search_places, Place};
pub use search::{artist_albums, parse_artist_albums, parse_search, search, SearchHit};
pub use web::{
    discover_auto, discover_web, discover_web_raw, norm_tag, parse_discover_web, web_body, web_tags, TOTAL_UNKNOWN, WEB_PAGE_SIZE,
};

/// Discover sorts (slug, label). “Recommended” (`rec`) is removed: it does not work with discover_web.
pub const SORTS: &[(&str, &str)] = &[("new", "New"), ("top", "Best sellers")];

/// Sort offered by default (a slug of `SORTS`): the one of `DiscoverParams::default` and of the Explorer's selector.
pub const DEFAULT_SORT: &str = "top";

/// Time windows offered (days, label). The server's `w` parameter is not reliable
/// (only 0/90/365 are accepted, the others give 0 results): filtering by
/// period is therefore done client-side on each item's release date (`item_matches`).
pub const TIME_WINDOWS: &[(u32, &str)] =
    &[(0, "All time"), (7, "Last 7 days"), (30, "Last 30 days"), (180, "Last 6 months"), (365, "This year")];

/// Days since the civil epoch (H. Hinnant's algorithm) — avoids a chrono dependency.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Release date -> epoch seconds (approximate, to the day).
pub fn release_epoch(r: &Release) -> i64 {
    days_from_civil(r.year as i64, r.month, r.day) * 86_400
}

/// Minimal percent-encoding (genre, sort and tag are slugs, but they are typed by the person: let's be safe).
fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Parameters of a discover search: genre, sort, page, tag, date window and location.
#[derive(Debug, Clone)]
pub struct DiscoverParams {
    /// Genre slug ("all" = all).
    pub genre: String,
    /// Sort: "new" | "top".
    pub sort: String,
    pub page: u32,
    pub tag: String,
    /// Time window in days (see `TIME_WINDOWS`); 0 = all time. Never sent to the server: the period is filtered client-side
    /// (`item_matches`).
    pub window_days: u32,
    /// discover_web: location identifier (`geoname_id`, see `search_places`); 0 = everywhere. The old API cannot filter by location.
    pub geoname_id: u64,
}

impl Default for DiscoverParams {
    fn default() -> Self {
        Self { genre: "all".into(), sort: DEFAULT_SORT.into(), page: 0, tag: String::new(), window_days: 0, geoname_id: 0 }
    }
}

/// A discover item.
#[derive(Debug, Clone)]
pub struct DiscoverItem {
    pub title: String,
    pub artist: String,
    pub url: String,
    pub art_url: Option<String>,
    pub location: Option<String>,
    pub released: Option<Release>,
    pub genre: Option<String>,
}

/// A page of discover results: the items, the total announced by Bandcamp and the page number.
#[derive(Debug, Clone)]
pub struct DiscoverPage {
    pub items: Vec<DiscoverItem>,
    pub total: u64,
    pub page: u32,
}

/// URL of an item via `url_hints { subdomain, custom_domain, slug, item_type }`.
fn url_from_hints(it: &Value) -> Option<String> {
    let h = it.get("url_hints")?;
    let slug = json_text(h, "slug")?;
    let path = match json_text(h, "item_type").as_deref() {
        Some("t") => "track",
        _ => "album",
    };
    let host = match json_text(h, "custom_domain").filter(|d| !d.is_empty()) {
        Some(d) => d,
        None => format!("{}.bandcamp.com", json_text(h, "subdomain")?),
    };
    Some(format!("https://{host}/{path}/{slug}"))
}

/// Call to the old discover API (public, no cookie).
pub fn discover(p: &DiscoverParams) -> Result<DiscoverPage> {
    let raw = bandcamp::get_json(&discover_url(p))?;
    parse_discover(&raw, p.page)
}

/// Address of the old discover API for `p`. `sort`, `genre` and `tag` are passed through `urlencode`: they come from the
/// terminal (`bandoxyde discover <genre>`) or from the interface, and must not be able to add parameters.
fn discover_url(p: &DiscoverParams) -> String {
    let mut url = format!("https://bandcamp.com/api/discover/2/get?s={}&p={}&f=all", urlencode(&p.sort), p.page);
    if p.genre != "all" && !p.genre.is_empty() {
        url.push_str(&format!("&g={}", urlencode(&p.genre)));
    }
    // No `w` here: the only reliable server values are 0/90/365, otherwise total=0.
    // The period (window_days) is filtered client-side in `item_matches`.
    if !p.tag.is_empty() {
        url.push_str(&format!("&t={}", urlencode(&p.tag)));
    }
    url
}

/// Parses the response of `discover/2/get` (`items[]`, `total_count`).
pub fn parse_discover(raw: &str, page: u32) -> Result<DiscoverPage> {
    let v: Value = bandcamp::json_of(raw, "discover")?;
    if v.get("error").and_then(Value::as_bool).unwrap_or(false) {
        return Err(anyhow!("discover API error: {}", v.get("error_message").and_then(Value::as_str).unwrap_or("?")));
    }
    let total = v.get("total_count").and_then(Value::as_u64).unwrap_or(0);
    let mut items = vec![];
    if let Some(arr) = v.get("items").and_then(Value::as_array) {
        for it in arr {
            let title = json_text(it, "primary_text").unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let url = url_from_hints(it);
            let Some(url) = url.filter(|u| bandcamp::is_https(u)) else { continue };
            items.push(DiscoverItem {
                title,
                artist: json_text(it, "secondary_text").unwrap_or_default(),
                url,
                art_url: it.get("art_id").and_then(art_url_from_id),
                location: json_text(it, "location_text").filter(|s| !s.is_empty()),
                released: json_text(it, "publish_date").as_deref().and_then(bandcamp::parse_release),
                genre: json_text(it, "genre_text").filter(|s| !s.is_empty()),
            });
        }
    }
    Ok(DiscoverPage { items, total, page })
}

/// Client-side filter: location (in `location_text`, case/accent insensitive)
/// and maximum age in days (via the release date). `max_age_days = 0` = no limit.
pub fn item_matches(it: &DiscoverItem, location_query: &str, max_age_days: u32, now: i64) -> bool {
    if !location_query.trim().is_empty() {
        let loc = crate::text::fold(it.location.as_deref().unwrap_or(""));
        let q = crate::text::fold(location_query);
        if !q.split_whitespace().all(|w| loc.contains(w)) {
            return false;
        }
    }
    if max_age_days > 0 {
        if let Some(r) = &it.released {
            if now - release_epoch(r) > max_age_days as i64 * 86_400 {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_address_encodes_what_the_person_types() {
        let plain = DiscoverParams { genre: "hip-hop-rap".into(), tag: "lo fi".into(), page: 2, ..DiscoverParams::default() };
        assert_eq!(discover_url(&plain), "https://bandcamp.com/api/discover/2/get?s=top&p=2&f=all&g=hip-hop-rap&t=lo%20fi");
        let hostile = DiscoverParams { genre: "rock&p=99".into(), sort: "top#x".into(), ..DiscoverParams::default() };
        let url = discover_url(&hostile);
        assert!(url.contains("&g=rock%26p%3D99"), "{url}");
        assert!(url.contains("?s=top%23x&"), "{url}");
        assert_eq!(url.matches("&p=").count(), 1, "{url}"); // no parameter added by the genre
        assert!(!discover_url(&DiscoverParams::default()).contains("&g=")); // "all": no genre parameter
    }

    #[test]
    fn known_civil_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10957);
        assert_eq!(days_from_civil(2024, 1, 1), 19723);
        assert_eq!(release_epoch(&Release { day: 1, month: 1, year: 1970 }), 0);
    }

    const DISCOVER: &str = r#"{"total_count": 2412, "items": [
        {"primary_text":"WELTMACHT DIGITAL","secondary_text":"Anthony Rother","art_id":907795590,
         "location_text":"Offenbach, Germany","publish_date":"29 Jan 2021 06:26:34 GMT","genre_text":"electronic",
         "url_hints":{"subdomain":"anthonyrother","custom_domain":null,"slug":"weltmacht-digital","item_type":"a"}},
        {"primary_text":"A single","secondary_text":"Someone","art_id":null,
         "location_text":"Paris, France","publish_date":"12 Nov 2026 17:41:39 GMT","genre_text":"electronic",
         "url_hints":{"subdomain":"x","custom_domain":"custom.example.com","slug":"a-single","item_type":"t"}},
        {"primary_text":"","secondary_text":"x","url_hints":{"subdomain":"y","slug":"z","item_type":"a"}}
    ]}"#;

    #[test]
    fn parsing_discover() {
        let p = parse_discover(DISCOVER, 0).unwrap();
        assert_eq!(p.total, 2412);
        assert_eq!(p.items.len(), 2); // the item without a title is skipped
        let a = &p.items[0];
        assert_eq!(a.title, "WELTMACHT DIGITAL");
        assert_eq!(a.artist, "Anthony Rother");
        assert_eq!(a.url, "https://anthonyrother.bandcamp.com/album/weltmacht-digital");
        assert_eq!(a.art_url.as_deref(), Some("https://f4.bcbits.com/img/a907795590_9.jpg"));
        assert_eq!(a.location.as_deref(), Some("Offenbach, Germany"));
        assert_eq!(a.released, Some(Release { day: 29, month: 1, year: 2021 }));
        // custom_domain prioritaire, item_type t -> /track/
        let b = &p.items[1];
        assert_eq!(b.url, "https://custom.example.com/track/a-single");
        assert_eq!(b.art_url, None);
    }

    #[test]
    fn client_side_filters() {
        let p = parse_discover(DISCOVER, 0).unwrap();
        let now = release_epoch(&Release { day: 13, month: 11, year: 2026 });
        // no filter: everything passes
        assert!(p.items.iter().all(|i| item_matches(i, "", 0, now)));
        // location, case and accent insensitive
        assert!(item_matches(&p.items[1], "paris", 0, now));
        assert!(!item_matches(&p.items[0], "paris", 0, now));
        assert!(item_matches(&p.items[0], "offenbach germany", 0, now)); // words out of order OK
                                                                         // age: the 2021 item is more than 365 days old in Nov. 2026
        assert!(!item_matches(&p.items[0], "", 365, now));
        assert!(item_matches(&p.items[1], "", 365, now)); // nov. 2026 < 365 jours
        assert!(item_matches(&p.items[0], "", 2000 * 365, now)); // limite large
                                                                 // both filters combined
        assert!(item_matches(&p.items[1], "france", 30, now));
        assert!(!item_matches(&p.items[0], "france", 365, now));
    }

    #[test]
    #[ignore = "network: cargo test -- --ignored"]
    fn network_places_and_geographic_filter() {
        let paris = search_places("Paris", 5).unwrap();
        assert_eq!(paris.first().map(|p| p.id), Some(2988507));
        let p = DiscoverParams { genre: "electronic".into(), geoname_id: 2988507, ..Default::default() };
        let (page, _) = discover_web(&p, "*").unwrap();
        assert!(!page.items.is_empty());
        assert!(page.items.iter().all(|i| i.location.as_deref().is_some_and(|l| l.contains("Paris"))));
    }

    #[test]
    #[ignore = "network: cargo test -- --ignored"]
    fn network_discover() {
        let p = DiscoverParams { genre: "electronic".into(), sort: "top".into(), ..Default::default() };
        let page = discover(&p).unwrap();
        assert!(!page.items.is_empty());
        assert!(page.total > 0);
        assert!(page.items.iter().all(|i| bandcamp::is_https(&i.url)));
        assert!(page.items.iter().all(|i| i.art_url.is_some()));
        // next page
        let p2 = DiscoverParams { page: 1, ..p };
        let page2 = discover(&p2).unwrap();
        assert!(!page2.items.is_empty());
        assert_ne!(page2.items[0].url, page.items[0].url);
    }
}
