//! Artist locations, to filter the collection and the wishlist by location.
//!
//! Bandcamp's lists (`collection_items`, `wishlist_items`) do not give the artists' location:
//! it is read from the artist's page (`<span class="location secondaryText">Paris, France</span>`).
//! A single request per artist (key = origin of the item's URL), result kept on disk
//! (`~/.cache/bandoxyde/locations.json`, mode 0600). An empty value means “page read, no
//! location displayed”: it is not read again.

use crate::bandcamp::{self, inner_html, text_content};
use crate::fsutil;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::PathBuf;

/// Key of an artist: the origin of the item's page (`https://artist.bandcamp.com/`).
/// `None` if the item has no usable address.
pub fn artist_key(item_url: &str) -> Option<String> {
    if item_url.starts_with("https://") || item_url.starts_with("http://") {
        Some(bandcamp::origin_of(item_url))
    } else {
        None
    }
}

/// Texts of the (at most `max`) non-empty `location` class elements, in order, without duplicates.
fn location_elements(html: &str, max: usize) -> Vec<String> {
    const NEEDLE: &str = "class=\"location";
    let mut out: Vec<String> = Vec::new();
    let mut from = 0;
    while out.len() < max {
        let Some(i) = html[from..].find(NEEDLE) else { break };
        let at = from + i + NEEDLE.len();
        from = at;
        // `class="location"` or `class="location secondaryText"`, but not `class="location-xyz"`.
        if !matches!(html[at..].chars().next(), Some('"') | Some(' ')) {
            continue;
        }
        let Some(gt) = html[at..].find('>') else { break };
        let Some(inner) = inner_html(html, at + gt + 1) else { continue };
        let text = text_content(inner);
        if !text.is_empty() && !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

/// Location of an artist or album page. When the `band-name-location` block exists, we read ALL the
/// “location” elements there (city and country may be separate elements: `Lille` + `France` gives
/// `Lille, France`) and nothing else; otherwise, the first non-empty “location” element of the page.
pub fn parse_location(html: &str) -> Option<String> {
    if let Some(p) = html.find("id=\"band-name-location\"") {
        if let Some(gt) = html[p..].find('>') {
            if let Some(block) = inner_html(html, p + gt + 1) {
                let parts = location_elements(block, 4);
                if !parts.is_empty() {
                    // A piece already contained in another longer one (`Lille` in `Lille, France`) is useless.
                    let keep: Vec<&str> = parts
                        .iter()
                        .filter(|a| !parts.iter().any(|b| b.len() > a.len() && b.contains(a.as_str())))
                        .map(String::as_str)
                        .collect();
                    return Some(keep.join(", "));
                }
            }
        }
    }
    location_elements(html, 1).into_iter().next()
}

fn path() -> Option<PathBuf> {
    Some(fsutil::cache_base()?.join("bandoxyde").join("locations.json"))
}

/// Disk cache: artist origin → location (empty string = no location on the page). Unreadable = empty.
pub fn load() -> HashMap<String, String> {
    path().and_then(|p| fsutil::load_json(&p)).unwrap_or_default()
}

/// Writes the artists' locations disk cache (atomic write, mode 0600).
pub fn save(map: &HashMap<String, String>) -> Result<()> {
    let p = path().context("cache folder not found")?;
    fsutil::save_json(&p, map)
}

/// Deletes the cache (at logout: it reveals the followed artists).
pub fn clear() {
    if let Some(p) = path() {
        let _ = std::fs::remove_file(p);
    }
}

/// Reads the artist's page (without a cookie) and extracts the location. `Ok(None)`: page read, no location.
pub fn fetch(artist_origin: &str) -> Result<Option<String>> {
    let html = bandcamp::fetch_page(artist_origin, None)?;
    Ok(parse_location(&html))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_the_pages_origin() {
        assert_eq!(artist_key("https://noah390.bandcamp.com/album/lacunae").as_deref(), Some("https://noah390.bandcamp.com/"));
        assert_eq!(artist_key("https://musique.exemple.fr/track/x?a=1").as_deref(), Some("https://musique.exemple.fr/"));
        assert_eq!(artist_key("not a url"), None);
        assert_eq!(artist_key(""), None);
    }

    #[test]
    fn location_read_in_the_group_header() {
        let html = r#"<p id="band-name-location"><span class="title">Noah</span>
            <span class="location secondaryText">
              Roubaix, France </span></p>"#;
        assert_eq!(parse_location(html).as_deref(), Some("Roubaix, France"));
        let zurich = r#"<span class="location">Zürich, Switzerland</span>"#;
        assert_eq!(parse_location(zurich).as_deref(), Some("Zürich, Switzerland"));
        let escaped = r#"<span class="location secondaryText">Rock &amp; Roll City</span>"#;
        assert_eq!(parse_location(escaped).as_deref(), Some("Rock & Roll City"));
    }

    #[test]
    fn location_ignores_lookalikes_and_empty_values() {
        assert_eq!(parse_location("<html></html>"), None);
        assert_eq!(parse_location(r#"<div class="location-picker">Nowhere</div>"#), None);
        // An empty element is skipped, the next one is read.
        let html = r#"<span class="location"></span><span class="location secondaryText">Lille, France</span>"#;
        assert_eq!(parse_location(html).as_deref(), Some("Lille, France"));
        // Tag never closed: no panic.
        assert_eq!(parse_location(r#"<span class="location secondaryText">Paris"#), None);
    }

    #[test]
    fn city_and_country_in_separate_elements_both_kept() {
        // Siblings: two “location” elements in the artist block.
        let siblings = r#"<p id="band-name-location"><span class="title">Dudin</span>
            <span class="location secondaryText">Lille</span><span class="location secondaryText">France</span></p>"#;
        assert_eq!(parse_location(siblings).as_deref(), Some("Lille, France"));
        // Nested: all of the element's text, not just the part before the first tag.
        let nested = r#"<span class="location secondaryText"><span>Lille</span>, <span>France</span></span>"#;
        assert_eq!(parse_location(nested).as_deref(), Some("Lille, France"));
        let mixed = r#"<span class="location">Lille<span class="country">, France</span></span>"#;
        assert_eq!(parse_location(mixed).as_deref(), Some("Lille, France"));
        // A location that contains another is not a piece repeated.
        let twice = r#"<p id="band-name-location"><span class="location">Lille, France</span><span class="location">Lille</span></p>"#;
        assert_eq!(parse_location(twice).as_deref(), Some("Lille, France"));
    }

    #[test]
    fn only_the_artist_block_is_read_when_it_exists() {
        let html = r#"<div class="location">Ailleurs</div>
            <p id="band-name-location"><span class="title">Dudin</span><span class="location secondaryText">Lille, France</span></p>
            <div class="location">Elsewhere again</div>"#;
        assert_eq!(parse_location(html).as_deref(), Some("Lille, France"));
        // Without this block: first non-empty element of the page.
        assert_eq!(parse_location(r#"<div class="location">Ailleurs</div>"#).as_deref(), Some("Ailleurs"));
    }

    #[test]
    #[ignore = "network: cargo test -- --ignored"]
    fn network_location_of_an_artist() {
        // Verifies that the expected markup still exists on a real artist page.
        let loc = fetch("https://noah390.bandcamp.com/").unwrap();
        assert!(loc.is_some_and(|l| !l.is_empty()), "no location found: Bandcamp's markup may have changed");
        // City AND country (Lille, France): not just the city.
        let dudin = fetch("https://dudin.bandcamp.com/").unwrap().unwrap_or_default().to_lowercase();
        assert!(dudin.contains("lille") && dudin.contains("france"), "location read: {dudin:?}");
    }
}
