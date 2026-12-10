//! Album tags, used to filter the collection and the wishlist by tag.
//!
//! Bandcamp's lists (`collection_items`, `wishlist_items`) do not include tags: they are read
//! from the page of each album or track (one request per item, never unless a “Tag” field is
//! in use). The result is kept on disk (`~/.cache/bandoxyde/tags.json`, mode 0600): an empty list
//! means “page read, no tags” and is not read again.

use crate::{bandcamp, fsutil};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::PathBuf;

fn path() -> Option<PathBuf> {
    Some(fsutil::cache_base()?.join("bandoxyde").join("tags.json"))
}

/// Disk cache: item page URL → tags. Unreadable = empty.
pub fn load() -> HashMap<String, Vec<String>> {
    path().and_then(|p| fsutil::load_json(&p)).unwrap_or_default()
}

/// Writes the album tags disk cache (atomic write, mode 0600).
pub fn save(map: &HashMap<String, Vec<String>>) -> Result<()> {
    let p = path().context("cache directory not found")?;
    fsutil::save_json(&p, map)
}

/// Deletes the cache (on logout: it reveals the contents of the collection).
pub fn clear() {
    if let Some(p) = path() {
        let _ = std::fs::remove_file(p);
    }
}

/// Reads the item's page (without a cookie: tags are public) and returns its tags.
pub fn fetch(item_url: &str) -> Result<Vec<String>> {
    Ok(bandcamp::fetch_album_info_auth(item_url, None)?.tags)
}

/// True if `folded_tags` (tags passed through `fold`, separated by spaces) contains every word of the query.
pub fn matches(folded_tags: &str, folded_query: &str) -> bool {
    crate::text::words_match(folded_tags, folded_query)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_query_words_present() {
        assert!(matches("ambient drone field recording", "drone"));
        assert!(matches("ambient drone field recording", "field ambient"));
        assert!(!matches("ambient drone", "jazz"));
        assert!(matches("", ""));
        assert!(!matches("", "jazz"));
    }
}
