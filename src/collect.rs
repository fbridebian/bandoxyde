//! Adding an album or a track to the Bandcamp wishlist (or removing it): the same requests as the site's “wishlist” button
//! (heart): `collect_item_cb` to add, `uncollect_item_cb` to remove.
//!
//! This endpoint is not officially documented (it was observed on the site and in other third-party tools):
//! it may change without notice. Any unexpected response is therefore returned as is in the error, so it can be
//! diagnosed. Flow: read the item's page **with the session** (it carries the item's identifiers and a “crumb”, a token specific to each
//! endpoint), then `POST https://bandcamp.com/collect_item_cb`
//! (or `uncollect_item_cb`, with its own fields and its own crumb).
//! Bandcamp requires the base domain, the `X-Requested-With` header and a `bandcamp.com` origin.
//! Pages on an artist's custom domain are not handled: the cookie is never sent there.

use crate::bandcamp::{self, ItemKind};
use anyhow::{bail, Context, Result};
use serde_json::Value;

const COLLECT_URL: &str = "https://bandcamp.com/collect_item_cb";
const UNCOLLECT_URL: &str = "https://bandcamp.com/uncollect_item_cb";

/// What we ask of Bandcamp: add to the wishlist, or remove from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Add,
    Remove,
}

impl Action {
    fn url(self) -> &'static str {
        match self {
            Action::Add => COLLECT_URL,
            Action::Remove => UNCOLLECT_URL,
        }
    }
    /// Name of the endpoint in `data-crumbs`.
    fn crumb_key(self) -> &'static str {
        match self {
            Action::Add => "collect_item_cb",
            Action::Remove => "uncollect_item_cb",
        }
    }
}

/// What must be known about a page to request its addition to the wishlist (or its removal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub item_id: i64,
    pub band_id: i64,
    /// `album` or `track`.
    pub item_type: &'static str,
    pub crumb: String,
}

/// Reads the item's identifiers (`data-tralbum`) and the crumb of the `action` endpoint
/// (`collect_item_cb` or `uncollect_item_cb`, in `data-crumbs`) from the page.
fn parse_target_for(html: &str, page_url: &str, action: Action) -> Result<Target> {
    let kind = bandcamp::page_kind(page_url).context("only album or track pages on bandcamp.com can be added to the wishlist")?;
    let data: Value = bandcamp::tralbum_json(html)?;
    // The identifier is usually at the root, sometimes only in `current`.
    let pick =
        |key: &str| data.get(key).and_then(Value::as_i64).or_else(|| data.get("current").and_then(|c| c.get(key)).and_then(Value::as_i64));
    let item_id = pick("id").context("item identifier not found in the page")?;
    let band_id = pick("band_id").context("artist identifier not found in the page")?;
    let crumb = find_crumb(html, action).context("“crumb” token not found: session expired, or page on a custom domain?")?;
    let item_type = if kind == ItemKind::Track { "track" } else { "album" };
    Ok(Target { item_id, band_id, item_type, crumb })
}

/// Crumb of the `action` endpoint in the `data-crumbs` attribute (JSON: endpoint → token).
fn find_crumb(html: &str, action: Action) -> Option<String> {
    let raw = bandcamp::extract_attr(html, "data-crumbs")?;
    let crumbs: Value = serde_json::from_str(&raw).ok()?;
    let map = crumbs.as_object()?;
    let key = action.crumb_key();
    let found = map
        .get(key)
        .or_else(|| map.iter().find(|(k, _)| k.contains(key) && (action == Action::Remove || !k.contains("uncollect"))).map(|(_, v)| v));
    found.and_then(Value::as_str).map(str::to_string)
}

/// Fields of the form sent to `collect_item_cb`.
fn form_fields(t: &Target, fan_id: i64, crumb: &str) -> Vec<(&'static str, String)> {
    vec![
        ("fan_id", fan_id.to_string()),
        ("item_id", t.item_id.to_string()),
        ("item_type", t.item_type.to_string()),
        ("band_id", t.band_id.to_string()),
        ("crumb", crumb.to_string()),
    ]
}

/// What Bandcamp answered.
#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Done,
    /// Refusal with a replacement crumb: a single new attempt.
    Retry(String),
    /// Other response: start of the body, for diagnostics.
    Refused(String),
}

fn interpret(body: &str) -> Reply {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if v.get("ok").and_then(Value::as_bool) == Some(true) {
        return Reply::Done;
    }
    if let Some(c) = v.get("crumb").and_then(Value::as_str) {
        return Reply::Retry(c.to_string());
    }
    Reply::Refused(body.trim().chars().take(200).collect())
}

/// Sends the form. Like `Account::request_as`, the cookie only goes to bandcamp.com over https, and without following redirects
/// (the shared agent would follow them, with the cookie): a 3xx response is an error, never followed.
fn post(url: &str, fields: &[(&'static str, String)], identity: &str) -> Result<String> {
    if !bandcamp::is_cookie_target(url) {
        bail!("address refused, the cookie is only sent to bandcamp.com over https: {url}");
    }
    let pairs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let resp = bandcamp::call_with_retry(
        || {
            let req = bandcamp::with_session(bandcamp::agent_noredir().post(url), Some(identity)).set("Accept", "application/json");
            bandcamp::with_site_form(req).send_form(&pairs)
        },
        true,
    )?;
    if (300..400).contains(&resp.status()) {
        bail!("unexpected redirect (HTTP {}) on the request to Bandcamp", resp.status());
    }
    Ok(resp.into_string()?)
}

/// Number of sends of a request: the first, then a single new attempt with the token (`crumb`) that Bandcamp returns when it rejects the first.
const MAX_SUBMIT_ATTEMPTS: usize = 2;

/// Sends the `action` request for page `page_url` (the crumb is re-read from the page, with the session).
fn submit(action: Action, page_url: &str, identity: &str, fan_id: i64) -> Result<()> {
    let html = bandcamp::fetch_page(page_url, Some(identity))?;
    let target = parse_target_for(&html, page_url, action)?;
    let mut crumb = target.crumb.clone();
    for attempt in 1..=MAX_SUBMIT_ATTEMPTS {
        let body = post(action.url(), &form_fields(&target, fan_id, &crumb), identity)?;
        match interpret(&body) {
            Reply::Done => return Ok(()),
            Reply::Retry(c) if attempt < MAX_SUBMIT_ATTEMPTS => crumb = c,
            Reply::Retry(_) => bail!("Bandcamp refused the request despite a new token"),
            Reply::Refused(s) => bail!("unexpected response from Bandcamp: {s}"),
        }
    }
    bail!("Bandcamp did not confirm the request")
}

/// Adds page `page_url` (album or track) to the wishlist of fan `fan_id`, identified by the `identity` cookie.
pub fn add_to_wishlist(page_url: &str, identity: &str, fan_id: i64) -> Result<()> {
    submit(Action::Add, page_url, identity, fan_id)
}

/// Removes page `page_url` (album or track) from the wishlist of fan `fan_id`.
pub fn remove_from_wishlist(page_url: &str, identity: &str, fan_id: i64) -> Result<()> {
    submit(Action::Remove, page_url, identity, fan_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALBUM: &str = "https://artist.bandcamp.com/album/my-album";

    fn page(tralbum: &str, crumbs: &str) -> String {
        format!(r#"<div id="js-crumbs-data" data-crumbs="{crumbs}"></div><script data-tralbum="{tralbum}"></script>"#)
    }

    #[test]
    fn reads_the_identifiers_and_the_crumb() {
        let html = page(
            "{&quot;id&quot;:123,&quot;band_id&quot;:456,&quot;current&quot;:{&quot;id&quot;:123}}",
            "{&quot;collect_item_cb&quot;:&quot;|collect_item_cb|171|abc&quot;,&quot;uncollect_item_cb&quot;:&quot;nope&quot;}",
        );
        let t = parse_target_for(&html, ALBUM, Action::Add).unwrap();
        assert_eq!(t, Target { item_id: 123, band_id: 456, item_type: "album", crumb: "|collect_item_cb|171|abc".into() });
    }

    #[test]
    fn removal_uses_the_uncollect_crumb() {
        let html = page(
            "{&quot;id&quot;:123,&quot;band_id&quot;:456}",
            "{&quot;collect_item_cb&quot;:&quot;add-crumb&quot;,&quot;uncollect_item_cb&quot;:&quot;remove-crumb&quot;}",
        );
        assert_eq!(parse_target_for(&html, ALBUM, Action::Remove).unwrap().crumb, "remove-crumb");
        assert_eq!(parse_target_for(&html, ALBUM, Action::Add).unwrap().crumb, "add-crumb");
        let only_add = page("{&quot;id&quot;:1,&quot;band_id&quot;:2}", "{&quot;collect_item_cb&quot;:&quot;add-crumb&quot;}");
        assert!(parse_target_for(&only_add, ALBUM, Action::Remove).is_err());
    }

    #[test]
    fn track_page_and_identifiers_only_in_current() {
        let html = page(
            "{&quot;current&quot;:{&quot;id&quot;:7,&quot;band_id&quot;:8}}",
            "{&quot;api/x/collect_item_cb&quot;:&quot;tok&quot;,&quot;api/x/uncollect_item_cb&quot;:&quot;no&quot;}",
        );
        let t = parse_target_for(&html, "https://artist.bandcamp.com/track/my-title", Action::Add).unwrap();
        assert_eq!((t.item_id, t.band_id, t.item_type, t.crumb.as_str()), (7, 8, "track", "tok"));
    }

    #[test]
    fn missing_items_reported() {
        let ids = "{&quot;id&quot;:1,&quot;band_id&quot;:2}";
        let no_crumb = parse_target_for(&page(ids, "{}"), ALBUM, Action::Add).unwrap_err();
        assert!(format!("{no_crumb:#}").contains("crumb"));
        let no_ids = parse_target_for(&page("{}", "{&quot;collect_item_cb&quot;:&quot;t&quot;}"), ALBUM, Action::Add).unwrap_err();
        assert!(format!("{no_ids:#}").contains("identifier"));
        let custom_domain = parse_target_for(&page(ids, "{}"), "https://artist.example.org/album/x", Action::Add).unwrap_err();
        assert!(format!("{custom_domain:#}").contains("bandcamp.com"));
    }

    #[test]
    fn form_has_the_expected_fields() {
        let t = Target { item_id: 1, band_id: 2, item_type: "album", crumb: "c".into() };
        let f = form_fields(&t, 99, "c2");
        let get = |k: &str| f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("fan_id"), Some("99"));
        assert_eq!((get("item_id"), get("band_id"), get("item_type"), get("crumb")), (Some("1"), Some("2"), Some("album"), Some("c2")));
    }

    #[test]
    fn responses_interpreted() {
        assert_eq!(interpret(r#"{"ok":true}"#), Reply::Done);
        assert_eq!(interpret(r#"{"error":true,"crumb":"neuf"}"#), Reply::Retry("neuf".into()));
        assert_eq!(interpret(r#"{"ok":false}"#), Reply::Refused(r#"{"ok":false}"#.into()));
        assert_eq!(interpret("<html>oops</html>"), Reply::Refused("<html>oops</html>".into()));
    }
}
