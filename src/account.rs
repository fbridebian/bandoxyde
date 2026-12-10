//! Access to the Bandcamp account (collection, wishlist) via the `identity` cookie.
//!
//! These endpoints are not officially documented: they may change.
//! Every error includes the HTTP code and an excerpt of the response to ease diagnosis.
//! The cookie is never displayed.

use crate::bandcamp::{json_of, ItemKind};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

const SUMMARY_URL: &str = "https://bandcamp.com/api/fan/2/collection_summary";
const COLLECTION_URL: &str = "https://bandcamp.com/api/fancollection/1/collection_items";
const WISHLIST_URL: &str = "https://bandcamp.com/api/fancollection/1/wishlist_items";

/// Account list: the collection (purchases) or the wishlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Collection,
    Wishlist,
}

/// Identity of the connected fan: identifier, user name and address of their profile.
#[derive(Debug, Clone)]
pub struct Fan {
    pub id: i64,
    pub username: String,
    pub url: String,
}

/// Item of an account list (album or track of the collection or the wishlist).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub title: String,
    pub artist: String,
    /// Link to the album or track page (to give to `bandcamp::fetch_album_auth`).
    pub url: Option<String>,
    /// Album or track. On disk (cache) and in the API it is a text: `"t"` = track, everything else = album.
    #[serde(with = "kind_text")]
    pub kind: ItemKind,
    /// Cover (URL provided by Bandcamp, or rebuilt from the identifier).
    pub art_url: Option<String>,
}

/// The disk cache keeps the kind of a list item as text (`"a"` / `"t"`). Old caches, which keep the API's raw text,
/// remain readable: anything that is not `"t"` is an album.
mod kind_text {
    use crate::bandcamp::ItemKind;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(kind: &ItemKind, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_char(kind.code())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ItemKind, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(ItemKind::from_list_type(&text))
    }
}

/// A page of an account list; `last_token` is used to request the next one as long as `more_available` is true.
#[derive(Debug, Default)]
pub struct Page {
    pub items: Vec<Item>,
    pub last_token: Option<String>,
    pub more_available: bool,
}

/// Bandcamp session authenticated by the `identity` cookie: all the account's requests go through it.
pub struct Account {
    identity: String,
}

#[derive(Deserialize)]
struct RawSummary {
    fan_id: Option<i64>,
    collection_summary: Option<RawSummaryInner>,
}

#[derive(Deserialize)]
struct RawSummaryInner {
    fan_id: Option<i64>,
    username: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
struct RawPage {
    #[serde(default)]
    items: Vec<RawItem>,
    last_token: Option<String>,
    #[serde(default)]
    more_available: bool,
}

#[derive(Deserialize)]
struct RawItem {
    item_title: Option<String>,
    album_title: Option<String>,
    band_name: Option<String>,
    item_url: Option<String>,
    tralbum_type: Option<String>,
    item_type: Option<String>,
    item_art_url: Option<String>,
    item_art_id: Option<serde_json::Value>,
}

/// The cookie only goes to bandcamp.com (or a subdomain) over https.
fn cookie_target_ok(url: &str) -> bool {
    crate::bandcamp::is_cookie_target(url)
}

/// 307/308 keep the method and the body; a GET stays a GET; any other redirect is refused.
fn redirect_keeps_semantics(status: u16, method: &str) -> bool {
    matches!(status, 307 | 308) || method == "GET"
}

impl Account {
    /// Client for the given `identity` cookie (no request is made here).
    pub fn new(identity: &str) -> Self {
        Self { identity: identity.to_string() }
    }

    /// `identity` cookie of this account.
    pub(crate) fn identity(&self) -> &str {
        &self.identity
    }

    /// Authenticated request (`method`, `url`, optional JSON body) to bandcamp.com; returns the response body.
    /// Redirects are followed by hand (`MAX_REDIRECTS` at most, see `bandcamp/http.rs`) and the cookie only goes to bandcamp.com over https.
    pub(crate) fn request(&self, method: &str, url: &str, body: Option<String>) -> Result<String> {
        self.request_as(method, url, body, "application/json")
    }

    /// Like `request`, with the body type: `application/json` or `application/x-www-form-urlencoded`. The site's old endpoints
    /// (outside `/api/`) expect a form, sent the way the browser does (`X-Requested-With`, `Origin`, `Referer`).
    pub(crate) fn request_as(&self, method: &str, url: &str, body: Option<String>, content_type: &str) -> Result<String> {
        use crate::bandcamp::{agent_noredir, call_with_retry, join_location, with_session, with_site_form, MAX_REDIRECTS};
        let form = content_type.starts_with("application/x-www-form-urlencoded");
        let mut current = url.to_string();
        let method = method.to_string();
        for _ in 0..=MAX_REDIRECTS {
            // The cookie never goes anywhere but bandcamp.com over https: neither on the first call,
            // nor after a redirect (followed by hand, a foreign destination is refused).
            if !cookie_target_ok(&current) {
                bail!("address refused, the cookie is only sent to bandcamp.com over https: {current}");
            }
            // Same rate limiter and same 429/503 retry as the other bandcamp.com calls.
            let resp = call_with_retry(
                || {
                    let req = with_session(agent_noredir().request(&method, &current), Some(&self.identity));
                    let mut req = req.set("Accept", "application/json");
                    if form {
                        req = with_site_form(req);
                    }
                    match &body {
                        Some(b) => req.set("Content-Type", content_type).send_string(b),
                        None => req.call(),
                    }
                },
                true,
            )?;
            let status = resp.status();
            if (300..400).contains(&status) {
                let loc = resp.header("Location").context("redirect without a destination")?.to_string();
                current = join_location(&current, &loc);
                // 307/308 keep the method and the body; a GET stays a GET; anything else is unexpected.
                if !redirect_keeps_semantics(status, &method) {
                    bail!("unexpected redirect (HTTP {status}) on a {method} request");
                }
                continue;
            }
            return Ok(resp.into_string()?);
        }
        bail!("too many redirects")
    }

    /// Identity of the connected account. Fails if the cookie is invalid or expired.
    pub fn fan(&self) -> Result<(Fan, String)> {
        let raw = self.request("GET", SUMMARY_URL, None)?;
        let fan = parse_fan(&raw)?;
        Ok((fan, raw))
    }

    /// A page of the collection or the wishlist.
    /// `token` = `last_token` of the previous page (None for the first).
    pub fn items(&self, kind: ListKind, fan_id: i64, token: Option<&str>, count: u32) -> Result<(Page, String)> {
        let url = match kind {
            ListKind::Collection => COLLECTION_URL,
            ListKind::Wishlist => WISHLIST_URL,
        };
        let token = match token {
            Some(t) => t.to_string(),
            None => {
                let now = crate::fsutil::now_secs();
                format!("{now}::a::")
            }
        };
        let body = serde_json::json!({
            "fan_id": fan_id,
            "older_than_token": token,
            "count": count,
        })
        .to_string();
        let raw = self.request("POST", url, Some(body))?;
        let page = parse_page(&raw)?;
        Ok((page, raw))
    }
}

/// Extracts the fan's identifier, name and address from the JSON response of `collection_summary`.
pub fn parse_fan(raw: &str) -> Result<Fan> {
    let s: RawSummary = json_of(raw, "collection_summary")?;
    let inner = s.collection_summary;
    let id = s
        .fan_id
        .or_else(|| inner.as_ref().and_then(|i| i.fan_id))
        .ok_or_else(|| anyhow!("fan_id missing from the response (invalid cookie or changed format?)"))?;
    Ok(Fan {
        id,
        username: inner.as_ref().and_then(|i| i.username.clone()).unwrap_or_default(),
        url: inner.as_ref().and_then(|i| i.url.clone()).unwrap_or_default(),
    })
}

/// Parses a list page (collection or wishlist): items, pagination token and “more items” flag.
pub fn parse_page(raw: &str) -> Result<Page> {
    let p: RawPage = json_of(raw, "list")?;
    let items = p
        .items
        .into_iter()
        .map(|i| Item {
            title: i.item_title.or(i.album_title).unwrap_or_else(|| "(untitled)".into()),
            artist: i.band_name.unwrap_or_default(),
            url: i.item_url.filter(|u| crate::bandcamp::is_https(u)), // goes to the browser and to `fetch_page`: https only
            kind: ItemKind::from_list_type(&i.tralbum_type.or(i.item_type).unwrap_or_default()),
            art_url: i.item_art_url.filter(|u| crate::bandcamp::is_https(u)).or_else(|| {
                let id = match i.item_art_id? {
                    serde_json::Value::Number(n) => n.to_string(),
                    serde_json::Value::String(s) if s.chars().all(|c| c.is_ascii_digit()) => s,
                    _ => return None,
                };
                Some(format!("https://f4.bcbits.com/img/a{id}_9.jpg"))
            }),
        })
        .collect();
    Ok(Page { items, last_token: p.last_token, more_available: p.more_available })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_sent_only_to_bandcamp_over_https() {
        assert!(cookie_target_ok("https://bandcamp.com/api/fan/2/collection_summary"));
        assert!(cookie_target_ok("https://noah390.bandcamp.com/album/lacunae"));
        assert!(!cookie_target_ok("http://bandcamp.com/api/x"), "no plain http");
        assert!(!cookie_target_ok("https://evil.com/.bandcamp.com"));
        assert!(!cookie_target_ok("https://bandcamp.com.evil.com/x"));
        assert!(!cookie_target_ok("https://bandcamp.com@evil.com/x"));
        assert!(!cookie_target_ok("https://music.artist-custom.com/album/x"), "artist's custom domain");
        assert!(!cookie_target_ok(""));
    }

    #[test]
    fn redirect_policy() {
        assert!(redirect_keeps_semantics(301, "GET"));
        assert!(redirect_keeps_semantics(302, "GET"));
        assert!(redirect_keeps_semantics(307, "POST"));
        assert!(redirect_keeps_semantics(308, "POST"));
        assert!(!redirect_keeps_semantics(301, "POST"));
        assert!(!redirect_keeps_semantics(302, "POST"));
        assert!(!redirect_keeps_semantics(303, "POST"));
    }

    #[test]
    fn fan_from_the_summary() {
        let f = parse_fan(r#"{"fan_id":42,"collection_summary":{"fan_id":42,"username":"bob","url":"https://bandcamp.com/bob"}}"#).unwrap();
        assert_eq!((f.id, f.username.as_str()), (42, "bob"));
        assert!(parse_fan(r#"{"error":true}"#).is_err());
    }

    #[test]
    fn cover_address_variants() {
        let p = parse_page(r#"{"items":[{"item_art_id":123},{"item_art_id":"456"},{"item_art_url":"https://f4.bcbits.com/img/a9_9.jpg","item_art_id":1},{"item_art_id":"x/../y"}]}"#).unwrap();
        let u: Vec<_> = p.items.iter().map(|i| i.art_url.clone()).collect();
        assert_eq!(u[0].as_deref(), Some("https://f4.bcbits.com/img/a123_9.jpg"));
        assert_eq!(u[1].as_deref(), Some("https://f4.bcbits.com/img/a456_9.jpg"));
        assert_eq!(u[2].as_deref(), Some("https://f4.bcbits.com/img/a9_9.jpg"));
        assert_eq!(u[3], None);
    }

    #[test]
    fn item_addresses_https_only() {
        let p = parse_page(
            r#"{"items":[{"item_title":"A","item_url":"http://noah390.bandcamp.com/album/a"},
                          {"item_title":"B","item_url":"javascript:alert(1)"},
                          {"item_title":"C","item_url":"https://noah390.bandcamp.com/album/c"}]}"#,
        )
        .unwrap();
        let urls: Vec<_> = p.items.iter().map(|i| i.url.as_deref()).collect();
        assert_eq!(urls, [None, None, Some("https://noah390.bandcamp.com/album/c")]);
    }

    #[test]
    fn lenient_page_parsing() {
        let p = parse_page(
            r#"{"items":[{"item_title":"Lacunae","band_name":"Noah","item_url":"https://noah390.bandcamp.com/album/lacunae","tralbum_type":"a","extra":1},
                          {"album_title":"Other","tralbum_type":"t"}],"last_token":"1:2:a::","more_available":true}"#,
        )
        .unwrap();
        assert_eq!(p.items.len(), 2);
        assert_eq!(p.items[0].url.as_deref(), Some("https://noah390.bandcamp.com/album/lacunae"));
        assert_eq!(p.items[1].title, "Other");
        assert_eq!(p.items[1].art_url, None);
        assert!(p.more_available);
        assert_eq!(p.last_token.as_deref(), Some("1:2:a::"));
    }
}
