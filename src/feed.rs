//! Account feed (“Feed” tab, `bandoxyde feed` subcommand): new releases from followed artists and suggestions, read-only.
//!
//! Undocumented endpoint, the site's own (`fan_dash_feed_updates`: form POST with `fan_id` and `older_than`, a Unix timestamp, and the
//! `identity` cookie). Parsing only reads the fields seen in a real response (`tests/fixtures/feed_suggestions.json`, excerpt of
//! `bandoxyde feed --raw`): a story that lacks these fields is counted in `FeedPage::skipped` instead of making the whole page fail, and
//! `bandoxyde feed --raw` shows the raw response so parsing can evolve if the site changes. Only the `nr` type (new release) has never
//! been seen in a real response: it comes from hand-written tests.

use crate::account::Account;
use crate::bandcamp::{is_https, json_of, page_kind, ItemKind};
use crate::fsutil::now_secs;
use anyhow::{bail, Result};
use serde_json::Value;

const FEED_URL: &str = "https://bandcamp.com/fan_dash_feed_updates";

/// Raw type (`story_type`) of a suggestion in the site's feed: the only type seen in real responses.
const SUGGESTION_TYPE: &str = "df";
/// Raw type of a new release from a followed artist. UNVERIFIED: no real response contained one.
const RELEASE_TYPE: &str = "nr";

/// Kind of a feed story.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoryKind {
    /// New release from a followed artist or label.
    Release,
    /// Suggestion (“suggested in the category …”).
    Suggestion,
    /// Other feed activity, displayed as is (type: `Story::story_type`).
    Other,
}

/// A feed story: an album or a track, with what explains its presence.
#[derive(Debug, Clone)]
pub struct Story {
    pub kind: StoryKind,
    pub title: String,
    pub artist: String,
    /// Bandcamp page of the album or track (https, to give to `bandcamp::fetch_album_auth`).
    pub url: String,
    /// Album or track.
    pub item: ItemKind,
    pub art_url: Option<String>,
    /// For a suggestion: the category it is suggested in (the tag, otherwise the genre of `discover_spec`), if Bandcamp gives it.
    pub category: Option<String>,
    /// Raw type given by Bandcamp (empty if missing): used to recognize `Other` stories.
    pub story_type: String,
}

impl Story {
    /// Why the story is in the feed, as a short phrase that starts with a capital letter: “New release”, “Suggested in “ambient””,
    /// “Suggestion”, “Other activity (type)”. The interface shows it as it is; the terminal client lowers its first letter.
    pub fn reason(&self) -> String {
        match (self.kind, self.category.as_deref()) {
            (StoryKind::Release, _) => "New release".to_string(),
            (StoryKind::Suggestion, Some(c)) => format!("Suggested in “{c}”"),
            (StoryKind::Suggestion, None) => "Suggestion".to_string(),
            (StoryKind::Other, _) if self.story_type.is_empty() => "Other activity".to_string(),
            (StoryKind::Other, _) => format!("Other activity ({})", self.story_type),
        }
    }
}

/// A page of the feed.
#[derive(Debug, Default)]
pub struct FeedPage {
    pub stories: Vec<Story>,
    /// Value of `older_than` to request the next page (`oldest_story_date` of the response), if known.
    pub older_than: Option<i64>,
    /// Are there probably older stories? The response does not say: it is deduced from a non-empty page with `older_than`.
    pub more_available: bool,
    /// Entries of the response that could not be read (no title or address): a high number signals a changed format.
    pub skipped: usize,
}

impl FeedPage {
    /// `older_than` to request the page after this one: `None` when nothing more is expected (no date announced, or a page that does
    /// not suggest there is more). The value to give back to `Account::feed`.
    pub fn next_older_than(&self) -> Option<i64> {
        self.older_than.filter(|_| self.more_available)
    }
}

impl Account {
    /// A page of the feed. `older_than` = `FeedPage::next_older_than` of the previous page (`None`: the most recent ones).
    /// Also returns the raw text of the response (diagnostics).
    pub fn feed(&self, fan_id: i64, older_than: Option<i64>) -> Result<(FeedPage, String)> {
        let older = older_than.unwrap_or_else(|| i64::try_from(now_secs()).unwrap_or(i64::MAX));
        // Old-style endpoint (outside `/api/`): form, not JSON (a JSON body gets “HTTP 400: oops” there).
        let body = format!("fan_id={fan_id}&older_than={older}");
        let raw = self.request_as("POST", FEED_URL, Some(body), "application/x-www-form-urlencoded")?;
        let page = parse_feed(&raw)?;
        Ok((page, raw))
    }
}

/// Non-empty text (without surrounding spaces) under key `key`.
fn str_at(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Stories of the response: `stories.entries`.
fn entries_of(root: &Value) -> &[Value] {
    root.get("stories").and_then(|s| s.get("entries")).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// Kind of a story from its raw type.
fn kind_of(story_type: &str) -> StoryKind {
    match story_type {
        SUGGESTION_TYPE => StoryKind::Suggestion,
        RELEASE_TYPE => StoryKind::Release,
        _ => StoryKind::Other,
    }
}

/// Category of a suggestion: the tag of the discover section (“drone”) or, without a tag, its genre (“punk”), from `discover_spec`.
fn category_of(it: &Value) -> Option<String> {
    let spec = it.get("discover_spec")?;
    str_at(spec, "tag_pretty_name").or_else(|| str_at(spec, "genre_norm_name"))
}

/// The story that `it` describes, or `None` if it lacks the title or an https address.
fn story_of(it: &Value) -> Option<Story> {
    let url = str_at(it, "item_url").filter(|u| is_https(u))?;
    let title = str_at(it, "item_title")?;
    let story_type = str_at(it, "story_type").unwrap_or_default();
    let kind = kind_of(&story_type);
    let item = match str_at(it, "tralbum_type").as_deref() {
        Some("t") => ItemKind::Track,
        Some(_) => ItemKind::Album,
        None => page_kind(&url).unwrap_or(ItemKind::Album),
    };
    Some(Story {
        kind,
        title,
        artist: str_at(it, "band_name").unwrap_or_default(),
        url,
        item,
        art_url: str_at(it, "item_art_url").filter(|u| is_https(u)),
        category: if kind == StoryKind::Suggestion { category_of(it) } else { None },
        story_type,
    })
}

/// Parses the response of `fan_dash_feed_updates`. A response without a readable story gives an empty page, not an error;
/// an error response from the site (`"error"` filled in) fails with an excerpt of the response.
pub fn parse_feed(raw: &str) -> Result<FeedPage> {
    let root: Value = json_of(raw, "feed")?;
    let entries = entries_of(&root);
    let failed = root.get("error").is_some_and(|e| !matches!(e, Value::Null | Value::Bool(false)));
    if failed && entries.is_empty() {
        let excerpt: String = raw.chars().take(200).collect();
        bail!("Bandcamp refused the feed request: {excerpt}");
    }
    let stories: Vec<Story> = entries.iter().filter_map(story_of).collect();
    let skipped = entries.len() - stories.len();
    // Next page: the date of the oldest story, announced by the site.
    let older_than = root.get("stories").and_then(|s| s.get("oldest_story_date")).and_then(Value::as_i64);
    let more_available = older_than.is_some() && !entries.is_empty();
    Ok(FeedPage { stories, older_than, more_available, skipped })
}

/// Names of the response's keys (root, then first story): to say what to adjust without publishing the account's content.
pub fn describe_feed(raw: &str) -> String {
    let Ok(root) = serde_json::from_str::<Value>(raw) else { return "non-JSON response".to_string() };
    let keys = |v: &Value| v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let first = entries_of(&root).first().map(keys).unwrap_or_default();
    format!("root: {} · first story: {}", keys(&root), if first.is_empty() { "(none)".into() } else { first })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Excerpt of a REAL response (`bandoxyde feed --raw`, December 6, 2026): three stories kept as is; `story_collectors`,
    // `band_info`, `track_list` (token stream addresses), `query_times` and `item_lookup` are removed (other fans' nicknames, followed artists).
    // All the stories of this capture are of type `df`: the `nr`, track and error cases below are hand-written.
    const REEL: &str = include_str!("../tests/fixtures/feed_suggestions.json");

    #[test]
    fn real_response_read_as_suggestions_with_their_category() {
        let p = parse_feed(REEL).unwrap();
        assert_eq!(p.skipped, 0);
        assert!(p.stories.iter().all(|s| s.kind == StoryKind::Suggestion && s.story_type == "df" && s.item == ItemKind::Album));
        let s = &p.stories[0];
        assert_eq!((s.title.as_str(), s.artist.as_str()), ("The Last Nail", "Disfear"));
        assert_eq!(s.url, "https://disfear.bandcamp.com/album/the-last-nail");
        assert_eq!(s.art_url.as_deref(), Some("https://f4.bcbits.com/img/a0463397397_9.jpg"));
        let categories: Vec<_> = p.stories.iter().map(|s| s.category.as_deref()).collect();
        assert_eq!(categories, [Some("punk"), Some("drone"), Some("indie")], "the tag wins over the genre");
    }

    #[test]
    fn next_page_comes_from_the_oldest_announced_date() {
        let p = parse_feed(REEL).unwrap();
        assert_eq!(p.older_than, Some(1_796_589_541));
        assert!(p.more_available);
        let no_date = REEL.replace("\"oldest_story_date\"", "\"autre_cle\"");
        let p = parse_feed(&no_date).unwrap();
        assert_eq!((p.older_than, p.more_available), (None, false), "without an announced date, no next page");
    }

    #[test]
    fn reason_tells_why_a_story_is_there() {
        let p = parse_feed(REEL).unwrap();
        assert_eq!(p.stories[0].reason(), "Suggested in “punk”");
        let mut s = p.stories[0].clone();
        s.category = None;
        assert_eq!(s.reason(), "Suggestion");
        s.kind = StoryKind::Release;
        assert_eq!(s.reason(), "New release");
        s.kind = StoryKind::Other;
        assert_eq!(s.reason(), "Other activity (df)");
        s.story_type.clear();
        assert_eq!(s.reason(), "Other activity");
    }

    #[test]
    fn next_older_than_needs_a_date_and_a_page_that_suggests_more() {
        let mut p = parse_feed(REEL).unwrap();
        assert_eq!(p.next_older_than(), Some(1_796_589_541));
        p.more_available = false;
        assert_eq!(p.next_older_than(), None, "a page that does not suggest more");
        p.more_available = true;
        p.older_than = None;
        assert_eq!(p.next_older_than(), None, "no date announced");
    }

    #[test]
    fn description_lists_key_names_only() {
        let d = describe_feed(REEL);
        assert!(d.contains("stories") && d.contains("item_title") && d.contains("discover_spec"));
        assert!(!d.contains("The Last Nail") && !d.contains("Disfear"));
        assert_eq!(describe_feed("x"), "non-JSON response");
    }

    // Hand-written: the real capture contains no new release (`nr`) or track.
    #[test]
    fn new_release_track_and_other_activity_classified() {
        let raw = r#"{"stories":{"oldest_story_date":1700000000,"entries":[
            {"story_type":"nr","item_title":"Lacunae","band_name":"Noah","item_url":"https://noah390.bandcamp.com/album/lacunae","tralbum_type":"a"},
            {"story_type":"df","item_title":"Drift","band_name":"Ana","item_url":"https://ana.bandcamp.com/track/drift","tralbum_type":"t"},
            {"story_type":"np","item_title":"Other","band_name":"Bob","item_url":"https://bob.bandcamp.com/album/other"}]}}"#;
        let p = parse_feed(raw).unwrap();
        let kinds: Vec<_> = p.stories.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [StoryKind::Release, StoryKind::Suggestion, StoryKind::Other]);
        assert_eq!(p.stories[1].item, ItemKind::Track);
        assert_eq!(p.stories[2].item, ItemKind::Album, "without `tralbum_type`, the kind comes from the address");
        assert_eq!(p.stories[2].story_type, "np");
        assert_eq!(p.stories[0].category, None, "only a suggestion carries a category");
        assert_eq!(p.stories[1].category, None, "without `discover_spec`, no category");
    }

    #[test]
    fn foreign_addresses_missing_titles_and_sections_counted_as_skipped() {
        let raw = r#"{"stories":{"entries":[
            {"item_title":"A","item_url":"http://x.bandcamp.com/album/a"},
            {"item_title":"B"},
            {"story_type":"nr","band_name":"Untitled","item_url":"https://x.bandcamp.com/album/c"},
            {"title":"jazz","entries":[{"item_title":"D","item_url":"https://x.bandcamp.com/album/d"}]}]}}"#;
        let p = parse_feed(raw).unwrap();
        assert!(p.stories.is_empty());
        assert_eq!(p.skipped, 4);
    }

    #[test]
    fn errors_and_empty_responses() {
        assert!(parse_feed("not json").is_err());
        assert!(parse_feed(r#"{"error":"nope"}"#).is_err());
        let empty = parse_feed(r#"{"stories":{"entries":[]}}"#).unwrap();
        assert!(empty.stories.is_empty() && !empty.more_available);
    }
}
