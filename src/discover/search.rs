//! Recherche globale (`search`, `parse_search`) et albums d'un artiste (`artist_albums`, `parse_artist_albums`) : `SearchHit` et son
//! genre (`ItemKind`).

use crate::bandcamp::{self, json_text, ItemKind};
use crate::playlists::art_url_from_id;
use anyhow::Result;
use serde_json::Value;

/// Un résultat de recherche.
#[derive(Debug, Clone)]
pub struct SearchHit {
    /// Genre du résultat (`Other` pour un type que l'appli ne connaît pas).
    pub kind: ItemKind,
    pub name: String,
    pub band: String,
    pub url: String,
    pub art_url: Option<String>,
}

/// Recherche globale Bandcamp. `filter` : "" (tout), "a" (albums), "t" (morceaux), "b" (artistes).
pub fn search(query: &str, filter: &str) -> Result<Vec<SearchHit>> {
    let body = serde_json::json!({
        "search_text": query,
        "search_filter": filter,
        "full_page": true,
    });
    let raw = bandcamp::post_json("https://bandcamp.com/api/bcsearch_public_api/1/autocomplete_elastic", &body.to_string())?;
    parse_search(&raw)
}

/// Analyse la réponse de `autocomplete_elastic` (`auto.results[]`).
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
            // URL absolue, ou racine + chemin relatif, ou racine seule (artistes : pas de item_url_path).
            let url = json_text(r, "item_url_path")
                .filter(|u| bandcamp::is_https(u))
                .or_else(|| {
                    let root = json_text(r, "item_url_root")?;
                    let path = json_text(r, "item_url_path")?;
                    Some(format!("{}{}", root.trim_end_matches('/'), path))
                })
                .or_else(|| json_text(r, "item_url_root").filter(|u| bandcamp::is_https(u)));
            let Some(url) = url else { continue };
            out.push(SearchHit {
                kind,
                name,
                band: json_text(r, "band_name").unwrap_or_default(),
                url,
                // art_id (albums/morceaux) ou img direct (artistes).
                art_url: r.get("art_id").and_then(art_url_from_id).or_else(|| json_text(r, "img").filter(|u| bandcamp::is_https(u))),
            });
        }
    }
    Ok(out)
}

/// Albums et morceaux d'un artiste (sans cookie) :
/// 1. la grille `#music-grid` de sa page `/music` (liens `/album/` et `/track/`) ;
/// 2. repli : recherche globale filtrée aux sorties de ce nom de band — certaines pages
///    artiste redirigent (303) vers un album vedette, sans grille.
pub fn artist_albums(url: &str, artist: &str) -> Result<Vec<SearchHit>> {
    let music_url = format!("{}/music", url.trim_end_matches('/'));
    if let Ok(html) = bandcamp::fetch_page(&music_url, None) {
        let hits = parse_artist_albums(&html, &music_url, artist);
        if !hits.is_empty() {
            return Ok(hits);
        }
    }
    let a = crate::text::fold(artist);
    Ok(search(artist, "")?.into_iter().filter(|h| h.kind.is_playable() && crate::text::fold(&h.band) == a).collect())
}

/// Analyse le `#music-grid` d'une page artiste :
/// `<a href="/album/…">` (`ItemKind::Album`) ou `<a href="/track/…">` (`ItemKind::Track`, single),
/// `<div class="art"><img src="…"/>…<p class="title">Titre</p>`.
pub fn parse_artist_albums(html: &str, page_url: &str, artist: &str) -> Vec<SearchHit> {
    let Some(gi) = html.find("id=\"music-grid\"") else { return vec![] };
    let mut out: Vec<SearchHit> = vec![];
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut rest = &html[gi..];
    while let Some(off) = ["<a href=\"/album/", "<a href=\"/track/"].iter().filter_map(|p| rest.find(p)).min() {
        let seg = &rest[off..];
        // Sans `</a>` (page tronquée), repli sur 900 octets au plus, ramenés au début du caractère en cours : couper au milieu d'un
        // caractère accentué ferait paniquer l'analyse.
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
                // Le HTML échappe les apostrophes et les « & » (`L&#39;Hexagone`) : on décode comme pour le reste des pages.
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
    fn analyse_des_albums_d_un_artiste() {
        let html = r##"<div id="music-grid" class="music-grid">
            <li class="music-grid-item"><a href="/album/lacunae">
                <div class="art"><img src="https://f4.bcbits.com/img/a4128034778_2.jpg" alt="" /></div>
                <p class="title">Lacunae</p></a></li>
            <li class="music-grid-item"><a href="/album/d-executor">
                <div class="art"><img src="https://f4.bcbits.com/img/a2538068791_2.jpg" /></div>
                <p class="title">D:EXECUTOR</p></a></li>
            <li class="music-grid-item"><a href="/album/lacunae">
                <p class="title">Doublon</p></a></li>
            <li class="music-grid-item"><a href="/track/un-morceau">
                <p class="title">Un morceau</p></a></li>
            <li class="music-grid-item"><a href="/album/lhexagone-en-apn-e">
                <p class="title">L&#39;Hexagone &amp; l&#x27;apnée</p></a></li>
        </div>"##;
        let hits = parse_artist_albums(html, "https://noah390.bandcamp.com/", "Noah");
        assert_eq!(hits.len(), 4); // doublon exclu, /track/ inclus (`ItemKind::Track`)
        assert_eq!(hits[0].url, "https://noah390.bandcamp.com/album/lacunae");
        assert_eq!(hits[0].name, "Lacunae");
        assert_eq!(hits[0].art_url.as_deref(), Some("https://f4.bcbits.com/img/a4128034778_2.jpg"));
        assert_eq!(hits[2].kind, ItemKind::Track);
        assert_eq!(hits[2].url, "https://noah390.bandcamp.com/track/un-morceau");
        assert_eq!(hits[3].name, "L'Hexagone & l'apnée"); // entités décodées dans le titre
        assert!(hits.iter().all(|h| h.band == "Noah"));
        assert!(parse_artist_albums("<html></html>", "https://x.bandcamp.com/", "X").is_empty());
    }

    #[test]
    fn page_tronquee_coupee_au_milieu_d_un_caractere_ne_fait_pas_paniquer() {
        // Aucun `</a>` : le repli à 900 octets tombe ici au milieu du « é » (octets 899 et 900 du segment).
        let debut = r#"<div id="music-grid"><a href="/album/x"><p class="title">"#;
        let segment_debut = r#"<a href="/album/x"><p class="title">"#;
        let html = format!("{debut}{}é suite", "a".repeat(899 - segment_debut.len()));
        let hits = parse_artist_albums(&html, "https://noah390.bandcamp.com/", "Noah");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://noah390.bandcamp.com/album/x");
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn reseau_albums_d_un_artiste() {
        // Page /music normale : grille #music-grid (albums + singles).
        let hits = artist_albums("https://noah390.bandcamp.com/", "Noah").unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| h.url.contains("/album/") || h.url.contains("/track/")));
        // Page artiste qui redirige vers un album vedette : repli par recherche filtrée.
        let hits = artist_albums("https://nosfell.bandcamp.com/", "Nosfell").unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| h.kind.is_playable()));
    }

    #[test]
    fn analyse_de_la_recherche() {
        let raw = r#"{"auto":{"results":[
            {"type":"a","name":"Lacunae","band_name":"Noah","art_id":4128034778,
             "item_url_root":"https://noah390.bandcamp.com","item_url_path":"https://noah390.bandcamp.com/album/lacunae"},
            {"type":"b","name":"Noah","band_name":"","item_url_root":"https://bandcamp.com","item_url_path":"/noah"},
            {"type":"b","name":"Noah390","img_id":35768574,"img":"https://f4.bcbits.com/img/0035768574_23.jpg","item_url_root":"https://noah390.bandcamp.com"},
            {"type":"t","name":"Sans URL"}
        ]}}"#;
        let hits = parse_search(raw).unwrap();
        assert_eq!(hits.len(), 3); // le 4e n'a pas d'URL utilisable
        assert_eq!((hits[0].kind, hits[0].name.as_str(), hits[0].band.as_str()), (ItemKind::Album, "Lacunae", "Noah"));
        assert_eq!(hits[0].url, "https://noah390.bandcamp.com/album/lacunae");
        assert_eq!(hits[0].art_url.as_deref(), Some("https://f4.bcbits.com/img/a4128034778_9.jpg"));
        // URL relative : complétée depuis item_url_root
        assert_eq!(hits[1].url, "https://bandcamp.com/noah");
        // artiste sans item_url_path : racine seule + pochette via img
        assert_eq!(hits[2].url, "https://noah390.bandcamp.com");
        assert_eq!(hits[2].art_url.as_deref(), Some("https://f4.bcbits.com/img/0035768574_23.jpg"));
        assert_eq!(hits[0].kind.label(), "album");
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn reseau_recherche() {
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
