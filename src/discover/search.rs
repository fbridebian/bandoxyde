//! Global search (`search`, `parse_search`) and an artist's albums (`artist_albums`, `parse_artist_albums`): `SearchHit` and its
//! genre (`ItemKind`).

use crate::bandcamp::{self, art_url_from_id, json_text, ItemKind};
use anyhow::Result;
use serde_json::Value;

/// A search result.
#[derive(Debug, Clone)]
pub struct SearchHit {
    /// Kind of the result (`Other` for a type the app does not know).
    pub kind: ItemKind,
    pub name: String,
    pub band: String,
    pub url: String,
    pub art_url: Option<String>,
}

/// Bandcamp global search. `filter`: "" (all), "a" (albums), "t" (tracks), "b" (artists).
pub fn search(query: &str, filter: &str) -> Result<Vec<SearchHit>> {
    let body = serde_json::json!({
        "search_text": query,
        "search_filter": filter,
        "full_page": true,
    });
    let raw = bandcamp::post_json("https://bandcamp.com/api/bcsearch_public_api/1/autocomplete_elastic", &body.to_string())?;
    parse_search(&raw)
}

/// `item_url_root` and `item_url_path` as one address: exactly one `/` between them, and none added if the path is empty.
fn join_root_path(root: &str, path: &str) -> String {
    let root = root.trim_end_matches('/');
    match path.trim_start_matches('/') {
        "" => root.to_string(),
        rest => format!("{root}/{rest}"),
    }
}

/// Parses the response of `autocomplete_elastic` (`auto.results[]`).
pub fn parse_search(raw: &str) -> Result<Vec<SearchHit>> {
    let v: Value = bandcamp::json_of(raw, "search")?;
    let mut out = vec![];
    if let Some(arr) = v.get("auto").and_then(|a| a.get("results")).and_then(Value::as_array) {
        for r in arr {
            let kind = ItemKind::from_code(json_text(r, "type").and_then(|t| t.chars().next()).unwrap_or('a'));
            let name = json_text(r, "name").unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            // Absolute URL, or root + relative path (https only, like the two other branches), or root alone (artists: no item_url_path).
            let url = json_text(r, "item_url_path")
                .filter(|u| bandcamp::is_https(u))
                .or_else(|| {
                    let root = json_text(r, "item_url_root")?;
                    let path = json_text(r, "item_url_path")?;
                    Some(join_root_path(&root, &path)).filter(|u| bandcamp::is_https(u))
                })
                .or_else(|| json_text(r, "item_url_root").filter(|u| bandcamp::is_https(u)));
            let Some(url) = url else { continue };
            out.push(SearchHit {
                kind,
                name,
                band: json_text(r, "band_name").unwrap_or_default(),
                url,
                // art_id (albums/tracks) or direct img (artists).
                art_url: r.get("art_id").and_then(art_url_from_id).or_else(|| json_text(r, "img").filter(|u| bandcamp::is_https(u))),
            });
        }
    }
    Ok(out)
}

/// An artist's albums and tracks (without a cookie):
/// 1. the `#music-grid` grid of their `/music` page (`/album/` and `/track/` links);
/// 2. fallback: global search filtered to the releases of that band name — some artist
///    pages redirect (303) to a featured album, without a grid.
///
/// Without a name (`artist` empty) there is no fallback: the grid alone, and the page's loading error is returned.
pub fn artist_albums(url: &str, artist: &str) -> Result<Vec<SearchHit>> {
    let music_url = format!("{}/music", url.trim_end_matches('/'));
    let page = bandcamp::fetch_page(&music_url, None);
    if artist.trim().is_empty() {
        return Ok(parse_artist_albums(&page?, &music_url, ""));
    }
    if let Ok(html) = page {
        let hits = parse_artist_albums(&html, &music_url, artist);
        if !hits.is_empty() {
            return Ok(hits);
        }
    }
    let a = crate::text::fold(artist);
    Ok(search(artist, "")?.into_iter().filter(|h| h.kind.is_playable() && crate::text::fold(&h.band) == a).collect())
}

/// Parses the `#music-grid` of an artist page:
/// `<a href="/album/…">` (`ItemKind::Album`) or `<a href="/track/…">` (`ItemKind::Track`, single),
/// `<div class="art"><img src="…"/>…<p class="title">Title</p>`.
pub fn parse_artist_albums(html: &str, page_url: &str, artist: &str) -> Vec<SearchHit> {
    let Some(gi) = html.find("id=\"music-grid\"") else { return vec![] };
    let mut out: Vec<SearchHit> = vec![];
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut rest = &html[gi..];
    while let Some(off) = ["<a href=\"/album/", "<a href=\"/track/"].iter().filter_map(|p| rest.find(p)).min() {
        let seg = &rest[off..];
        // Without `</a>` (truncated page), fall back to 900 bytes at most, brought back to the start of the current character: cutting in the middle of an
        // accented character would make the parser panic.
        let end = seg.find("</a>").unwrap_or(900).min(seg.len());
        let seg = &seg[..(0..=end).rev().find(|&i| seg.is_char_boundary(i)).unwrap_or(0)];
        let Some(href) = bandcamp::extract_attr(seg, "href") else { break };
        let kind = if href.starts_with("/track/") { ItemKind::Track } else { ItemKind::Album };
        let url = bandcamp::join_location(page_url, &href);
        rest = &rest[off + 1..];
        if !seen.insert(url.clone()) {
            continue;
        }
        let art_url = bandcamp::extract_attr_after(seg, "<img", "src").filter(|s| bandcamp::is_https(s));
        let name = seg
            .find("<p class=\"title\">")
            .map(|i| {
                let t = &seg[i + "<p class=\"title\">".len()..];
                // The HTML escapes apostrophes and “&” (`L&#39;Hexagone`): we decode as for the rest of the pages.
                bandcamp::text_content(t.split('<').next().unwrap_or(""))
            })
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| href.trim_start_matches('/').replace('-', " "));
        out.push(SearchHit { kind, name, band: artist.to_string(), url, art_url });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_an_artists_albums() {
        let html = r##"<div id="music-grid" class="music-grid">
            <li class="music-grid-item"><a href="/album/lacunae">
                <div class="art"><img src="https://f4.bcbits.com/img/a4128034778_2.jpg" alt="" /></div>
                <p class="title">Lacunae</p></a></li>
            <li class="music-grid-item"><a href="/album/d-executor">
                <div class="art"><img src="https://f4.bcbits.com/img/a2538068791_2.jpg" /></div>
                <p class="title">D:EXECUTOR</p></a></li>
            <li class="music-grid-item"><a href="/album/lacunae">
                <p class="title">Doublon</p></a></li>
            <li class="music-grid-item"><a href="/track/a-track">
                <p class="title">A track</p></a></li>
            <li class="music-grid-item"><a href="/album/lhexagone-en-apn-e">
                <p class="title">L&#39;Hexagone &amp; l&#x27;apnée</p></a></li>
        </div>"##;
        let hits = parse_artist_albums(html, "https://noah390.bandcamp.com/", "Noah");
        assert_eq!(hits.len(), 4); // doublon exclu, /track/ inclus (`ItemKind::Track`)
        assert_eq!(hits[0].url, "https://noah390.bandcamp.com/album/lacunae");
        assert_eq!(hits[0].name, "Lacunae");
        assert_eq!(hits[0].art_url.as_deref(), Some("https://f4.bcbits.com/img/a4128034778_2.jpg"));
        assert_eq!(hits[2].kind, ItemKind::Track);
        assert_eq!(hits[2].url, "https://noah390.bandcamp.com/track/a-track");
        assert_eq!(hits[3].name, "L'Hexagone & l'apnée"); // entities decoded in the title
        assert!(hits.iter().all(|h| h.band == "Noah"));
        assert!(parse_artist_albums("<html></html>", "https://x.bandcamp.com/", "X").is_empty());
    }

    #[test]
    fn truncated_page_cut_in_the_middle_of_a_character_does_not_panic() {
        // No `</a>`: the 900-byte fallback lands here in the middle of the “é” (bytes 899 and 900 of the segment).
        let start = r#"<div id="music-grid"><a href="/album/x"><p class="title">"#;
        let segment_start = r#"<a href="/album/x"><p class="title">"#;
        let html = format!("{start}{}é rest", "a".repeat(899 - segment_start.len()));
        let hits = parse_artist_albums(&html, "https://noah390.bandcamp.com/", "Noah");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://noah390.bandcamp.com/album/x");
    }

    #[test]
    #[ignore = "network: cargo test -- --ignored"]
    fn network_albums_of_an_artist() {
        // Normal /music page: #music-grid grid (albums + singles).
        let hits = artist_albums("https://noah390.bandcamp.com/", "Noah").unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| h.url.contains("/album/") || h.url.contains("/track/")));
        // Artist page that redirects to a featured album: fallback via filtered search.
        let hits = artist_albums("https://nosfell.bandcamp.com/", "Nosfell").unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| h.kind.is_playable()));
    }

    #[test]
    fn parsing_the_search() {
        let raw = r#"{"auto":{"results":[
            {"type":"a","name":"Lacunae","band_name":"Noah","art_id":4128034778,
             "item_url_root":"https://noah390.bandcamp.com","item_url_path":"https://noah390.bandcamp.com/album/lacunae"},
            {"type":"b","name":"Noah","band_name":"","item_url_root":"https://bandcamp.com","item_url_path":"/noah"},
            {"type":"b","name":"Noah390","img_id":35768574,"img":"https://f4.bcbits.com/img/0035768574_23.jpg","item_url_root":"https://noah390.bandcamp.com"},
            {"type":"t","name":"No URL"}
        ]}}"#;
        let hits = parse_search(raw).unwrap();
        assert_eq!(hits.len(), 3); // the 4th has no usable URL
        assert_eq!((hits[0].kind, hits[0].name.as_str(), hits[0].band.as_str()), (ItemKind::Album, "Lacunae", "Noah"));
        assert_eq!(hits[0].url, "https://noah390.bandcamp.com/album/lacunae");
        assert_eq!(hits[0].art_url.as_deref(), Some("https://f4.bcbits.com/img/a4128034778_9.jpg"));
        // Relative URL: completed from item_url_root
        assert_eq!(hits[1].url, "https://bandcamp.com/noah");
        // artist without item_url_path: root alone + cover via img
        assert_eq!(hits[2].url, "https://noah390.bandcamp.com");
        assert_eq!(hits[2].art_url.as_deref(), Some("https://f4.bcbits.com/img/0035768574_23.jpg"));
        assert_eq!(hits[0].kind.label(), "album");
    }

    #[test]
    fn search_address_built_from_a_root_is_https_only() {
        let raw = r#"{"auto":{"results":[
            {"type":"a","name":"Plain http","item_url_root":"http://x.bandcamp.com","item_url_path":"/album/a"},
            {"type":"a","name":"Not a web address","item_url_root":"javascript:alert(1)//","item_url_path":"/album/a"},
            {"type":"a","name":"No slash","item_url_root":"https://x.bandcamp.com/","item_url_path":"album/b"},
            {"type":"a","name":"Both slashes","item_url_root":"https://x.bandcamp.com/","item_url_path":"/album/c"}
        ]}}"#;
        let hits = parse_search(raw).unwrap();
        let urls: Vec<&str> = hits.iter().map(|h| h.url.as_str()).collect();
        assert_eq!(urls, ["https://x.bandcamp.com/album/b", "https://x.bandcamp.com/album/c"]);
        assert_eq!(join_root_path("https://x.bandcamp.com/", ""), "https://x.bandcamp.com");
    }

    #[test]
    #[ignore = "network: cargo test -- --ignored"]
    fn network_search() {
        let hits = search("lacunae", "").unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().any(|h| h.kind == ItemKind::Album && bandcamp::is_https(&h.url)));
        assert!(hits.iter().all(|h| bandcamp::is_https(&h.url)));
        let albums = search("lacunae", "a").unwrap();
        assert!(albums.iter().all(|h| h.kind == ItemKind::Album));
        let bands = search("noah", "b").unwrap();
        assert!(bands.iter().all(|h| h.kind == ItemKind::Artist));
        assert!(!bands.is_empty());
    }
}
