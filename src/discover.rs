//! Recherche globale et « discover » Bandcamp — API JSON non documentées de bandcamp.com,
//! utilisables sans cookie (aucun secret n'y est envoyé) :
//!
//! - search   : POST /api/bcsearch_public_api/1/autocomplete_elastic
//! - discover : GET  /api/discover/2/get?g=&s=&p=&f=all[&t=]  (le paramètre `w` du serveur
//!   n'accepte que 0/90/365 — toute autre valeur renvoie 0 résultat — donc le filtrage
//!   par période se fait côté client, cf. `item_matches`)
//!
//! La localisation et la période ne sont pas des paramètres serveur fiables (testé) :
//! elles sont filtrées côté client sur `location_text` et `publish_date` de chaque item.

use crate::bandcamp::{self, Release};
use crate::playlists::art_url_from_id;
use anyhow::{anyhow, Context, Result};
use serde_json::Value;

/// Genres de la page discover de Bandcamp (slug, libellé).
pub const GENRES: &[(&str, &str)] = &[
    ("all", "Tous"),
    ("electronic", "Electronic"),
    ("rock", "Rock"),
    ("metal", "Metal"),
    ("alternative", "Alternative"),
    ("hip-hop-rap", "Hip-Hop/Rap"),
    ("experimental", "Experimental"),
    ("punk", "Punk"),
    ("folk", "Folk"),
    ("pop", "Pop"),
    ("ambient", "Ambient"),
    ("soundtrack", "Soundtrack"),
    ("world", "World"),
    ("jazz", "Jazz"),
    ("acoustic", "Acoustic"),
    ("funk", "Funk"),
    ("r-b-soul", "R&B/Soul"),
    ("devotional", "Devotional"),
    ("classical", "Classical"),
    ("reggae", "Reggae"),
    ("podcasts", "Podcasts"),
    ("country", "Country"),
    ("spoken-word", "Spoken Word"),
    ("comedy", "Comedy"),
    ("blues", "Blues"),
];

/// Tris discover (slug, libellé).
pub const SORTS: &[(&str, &str)] = &[("new", "Nouveautés"), ("rec", "Recommandés"), ("top", "Best-sellers")];

/// Fenêtres de temps proposées (jours, libellé). Le paramètre serveur `w` n'est pas fiable
/// (seules 0/90/365 sont acceptées, les autres donnent 0 résultat) : le filtrage par
/// période se fait donc côté client sur la date de sortie de chaque item (`item_matches`).
pub const TIME_WINDOWS: &[(u32, &str)] = &[
    (0, "Depuis toujours"),
    (7, "7 derniers jours"),
    (30, "30 derniers jours"),
    (180, "6 derniers mois"),
    (365, "Cette année"),
];

/// Jours depuis l'epoch civil (algorithme de H. Hinnant) — évite une dépendance chrono.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Date de sortie -> secondes epoch (approximatif, à la journée près).
pub fn release_epoch(r: &Release) -> i64 {
    days_from_civil(r.year as i64, r.month, r.day) * 86_400
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// Percent-encoding minimal (le tag discover est un slug, mais restons sûrs).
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

// ---------- recherche globale ----------

/// Un résultat de recherche.
#[derive(Debug, Clone)]
pub struct SearchHit {
    /// 'a' = album, 't' = morceau, 'b' = artiste.
    pub kind: char,
    pub name: String,
    pub band: String,
    pub url: String,
    pub art_url: Option<String>,
}

pub fn kind_label(kind: char) -> &'static str {
    match kind {
        'a' => "album",
        't' => "morceau",
        'b' => "artiste",
        _ => "?",
    }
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
    let v: Value = serde_json::from_str(raw).context("réponse search illisible")?;
    let mut out = vec![];
    if let Some(arr) = v.get("auto").and_then(|a| a.get("results")).and_then(Value::as_array) {
        for r in arr {
            let kind = text(r, "type").and_then(|t| t.chars().next()).unwrap_or('a');
            let name = text(r, "name").unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            // URL absolue, ou racine + chemin relatif, ou racine seule (artistes : pas de item_url_path).
            let url = text(r, "item_url_path")
                .filter(|u| u.starts_with("https://"))
                .or_else(|| {
                    let root = text(r, "item_url_root")?;
                    let path = text(r, "item_url_path")?;
                    Some(format!("{}{}", root.trim_end_matches('/'), path))
                })
                .or_else(|| text(r, "item_url_root").filter(|u| u.starts_with("https://")));
            let Some(url) = url else { continue };
            out.push(SearchHit {
                kind,
                name,
                band: text(r, "band_name").unwrap_or_default(),
                url,
                // art_id (albums/morceaux) ou img direct (artistes).
                art_url: r
                    .get("art_id")
                    .and_then(art_url_from_id)
                    .or_else(|| text(r, "img").filter(|u| u.starts_with("https://"))),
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
    let a = crate::library::fold(artist);
    Ok(search(artist, "")?.into_iter().filter(|h| matches!(h.kind, 'a' | 't') && crate::library::fold(&h.band) == a).collect())
}

/// Analyse le `#music-grid` d'une page artiste :
/// `<a href="/album/…">` (kind 'a') ou `<a href="/track/…">` (kind 't', single),
/// `<div class="art"><img src="…"/>…<p class="title">Titre</p>`.
pub fn parse_artist_albums(html: &str, page_url: &str, artist: &str) -> Vec<SearchHit> {
    let Some(gi) = html.find("id=\"music-grid\"") else { return vec![] };
    let mut out: Vec<SearchHit> = vec![];
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut rest = &html[gi..];
    while let Some(off) = ["<a href=\"/album/", "<a href=\"/track/"].iter().filter_map(|p| rest.find(p)).min() {
        let seg = &rest[off..];
        let seg = &seg[..seg.find("</a>").unwrap_or(900).min(seg.len())];
        let Some(href) = bandcamp::extract_attr(seg, "href") else { break };
        let kind = if href.starts_with("/track/") { 't' } else { 'a' };
        let url = bandcamp::join_location(page_url, &href);
        rest = &rest[off + 1..];
        if !seen.insert(url.clone()) {
            continue;
        }
        let art_url =
            bandcamp::extract_attr_after(seg, "<img", "src").filter(|s| s.starts_with("https://"));
        let name = seg
            .find("<p class=\"title\">")
            .map(|i| {
                let t = &seg[i + "<p class=\"title\">".len()..];
                t.split('<').next().unwrap_or("").trim().to_string()
            })
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| href.trim_start_matches('/').replace('-', " "));
        out.push(SearchHit { kind, name, band: artist.to_string(), url, art_url });
    }
    out
}

// ---------- discover ----------

#[derive(Debug, Clone)]
pub struct DiscoverParams {
    /// Slug de genre ("all" = tous).
    pub genre: String,
    /// Tri : "new" | "rec" | "top".
    pub sort: String,
    pub page: u32,
    pub tag: String,
    /// Fenêtre serveur `w` en jours (n'agit qu'avec s=new) ; 0 = depuis toujours.
    pub window_days: u32,
}

impl Default for DiscoverParams {
    fn default() -> Self {
        Self { genre: "all".into(), sort: "top".into(), page: 0, tag: String::new(), window_days: 0 }
    }
}

/// Un item discover.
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

#[derive(Debug, Clone)]
pub struct DiscoverPage {
    pub items: Vec<DiscoverItem>,
    pub total: u64,
    pub page: u32,
}

/// Appel à l'API discover (public, sans cookie).
pub fn discover(p: &DiscoverParams) -> Result<DiscoverPage> {
    let mut url = format!("https://bandcamp.com/api/discover/2/get?s={}&p={}&f=all", p.sort, p.page);
    if p.genre != "all" && !p.genre.is_empty() {
        url.push_str(&format!("&g={}", p.genre));
    }
    // Pas de `w` ici : valeurs serveur fiables seulement 0/90/365, sinon total=0.
    // La période (window_days) est filtrée côté client dans `item_matches`.
    if !p.tag.is_empty() {
        url.push_str(&format!("&t={}", urlencode(&p.tag)));
    }
    let raw = bandcamp::get_json(&url)?;
    parse_discover(&raw, p.page)
}

/// Analyse la réponse de `discover/2/get` (`items[]`, `total_count`).
pub fn parse_discover(raw: &str, page: u32) -> Result<DiscoverPage> {
    let v: Value = serde_json::from_str(raw).context("réponse discover illisible")?;
    if v.get("error").and_then(Value::as_bool).unwrap_or(false) {
        return Err(anyhow!(
            "API discover en erreur : {}",
            v.get("error_message").and_then(Value::as_str).unwrap_or("?")
        ));
    }
    let total = v.get("total_count").and_then(Value::as_u64).unwrap_or(0);
    let mut items = vec![];
    if let Some(arr) = v.get("items").and_then(Value::as_array) {
        for it in arr {
            let title = text(it, "primary_text").unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            // URL via url_hints { subdomain, custom_domain, slug, item_type }.
            let url = it.get("url_hints").and_then(|h| {
                let slug = text(h, "slug")?;
                let path = match text(h, "item_type").as_deref() {
                    Some("t") => "track",
                    _ => "album",
                };
                let host = match text(h, "custom_domain").filter(|d| !d.is_empty()) {
                    Some(d) => d,
                    None => format!("{}.bandcamp.com", text(h, "subdomain")?),
                };
                Some(format!("https://{host}/{path}/{slug}"))
            });
            let Some(url) = url.filter(|u| u.starts_with("https://")) else { continue };
            items.push(DiscoverItem {
                title,
                artist: text(it, "secondary_text").unwrap_or_default(),
                url,
                art_url: it.get("art_id").and_then(art_url_from_id),
                location: text(it, "location_text").filter(|s| !s.is_empty()),
                released: text(it, "publish_date").as_deref().and_then(bandcamp::parse_release),
                genre: text(it, "genre_text").filter(|s| !s.is_empty()),
            });
        }
    }
    Ok(DiscoverPage { items, total, page })
}

/// Filtre côté client : localisation (dans `location_text`, insensible casse/accents)
/// et ancienneté maximale en jours (via la date de sortie). `max_age_days = 0` = sans limite.
pub fn item_matches(it: &DiscoverItem, location_query: &str, max_age_days: u32, now: i64) -> bool {
    if !location_query.trim().is_empty() {
        let loc = crate::library::fold(it.location.as_deref().unwrap_or(""));
        let q = crate::library::fold(location_query);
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
    fn artist_albums_parsing() {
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
        </div>"##;
        let hits = parse_artist_albums(html, "https://noah390.bandcamp.com/", "Noah");
        assert_eq!(hits.len(), 3); // doublon exclu, /track/ inclus (kind 't')
        assert_eq!(hits[0].url, "https://noah390.bandcamp.com/album/lacunae");
        assert_eq!(hits[0].name, "Lacunae");
        assert_eq!(hits[0].art_url.as_deref(), Some("https://f4.bcbits.com/img/a4128034778_2.jpg"));
        assert_eq!(hits[2].kind, 't');
        assert_eq!(hits[2].url, "https://noah390.bandcamp.com/track/un-morceau");
        assert!(hits.iter().all(|h| h.band == "Noah"));
        assert!(parse_artist_albums("<html></html>", "https://x.bandcamp.com/", "X").is_empty());
    }

    #[test]
    fn live_artist_albums() {
        // Lancé seulement avec BCPLAYER_LIVE=1.
        if std::env::var_os("BCPLAYER_LIVE").is_none() {
            return;
        }
        // Page /music normale : grille #music-grid (albums + singles).
        let hits = artist_albums("https://noah390.bandcamp.com/", "Noah").unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| h.url.contains("/album/") || h.url.contains("/track/")));
        // Page artiste qui redirige vers un album vedette : repli par recherche filtrée.
        let hits = artist_albums("https://nosfell.bandcamp.com/", "Nosfell").unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| matches!(h.kind, 'a' | 't')));
    }

    #[test]
    fn civil_dates_connues() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10957);
        assert_eq!(days_from_civil(2024, 1, 1), 19723);
        assert_eq!(release_epoch(&Release { day: 1, month: 1, year: 1970 }), 0);
    }

    #[test]
    fn search_parsing() {
        let raw = r#"{"auto":{"results":[
            {"type":"a","name":"Lacunae","band_name":"Noah","art_id":4128034778,
             "item_url_root":"https://noah390.bandcamp.com","item_url_path":"https://noah390.bandcamp.com/album/lacunae"},
            {"type":"b","name":"Noah","band_name":"","item_url_root":"https://bandcamp.com","item_url_path":"/noah"},
            {"type":"b","name":"Noah390","img_id":35768574,"img":"https://f4.bcbits.com/img/0035768574_23.jpg","item_url_root":"https://noah390.bandcamp.com"},
            {"type":"t","name":"Sans URL"}
        ]}}"#;
        let hits = parse_search(raw).unwrap();
        assert_eq!(hits.len(), 3); // le 4e n'a pas d'URL utilisable
        assert_eq!((hits[0].kind, hits[0].name.as_str(), hits[0].band.as_str()), ('a', "Lacunae", "Noah"));
        assert_eq!(hits[0].url, "https://noah390.bandcamp.com/album/lacunae");
        assert_eq!(hits[0].art_url.as_deref(), Some("https://f4.bcbits.com/img/a4128034778_9.jpg"));
        // URL relative : complétée depuis item_url_root
        assert_eq!(hits[1].url, "https://bandcamp.com/noah");
        // artiste sans item_url_path : racine seule + pochette via img
        assert_eq!(hits[2].url, "https://noah390.bandcamp.com");
        assert_eq!(hits[2].art_url.as_deref(), Some("https://f4.bcbits.com/img/0035768574_23.jpg"));
        assert_eq!(kind_label('t'), "morceau");
    }

    const DISCOVER: &str = r#"{"total_count": 2412, "items": [
        {"primary_text":"WELTMACHT DIGITAL","secondary_text":"Anthony Rother","art_id":907795590,
         "location_text":"Offenbach, Germany","publish_date":"29 Jan 2021 06:26:34 GMT","genre_text":"electronic",
         "url_hints":{"subdomain":"anthonyrother","custom_domain":null,"slug":"weltmacht-digital","item_type":"a"}},
        {"primary_text":"Un single","secondary_text":"Quelqu'un","art_id":null,
         "location_text":"Paris, France","publish_date":"12 Nov 2026 17:41:39 GMT","genre_text":"electronic",
         "url_hints":{"subdomain":"x","custom_domain":"perso.example.com","slug":"un-single","item_type":"t"}},
        {"primary_text":"","secondary_text":"x","url_hints":{"subdomain":"y","slug":"z","item_type":"a"}}
    ]}"#;

    #[test]
    fn discover_parsing() {
        let p = parse_discover(DISCOVER, 0).unwrap();
        assert_eq!(p.total, 2412);
        assert_eq!(p.items.len(), 2); // l'item sans titre est sauté
        let a = &p.items[0];
        assert_eq!(a.title, "WELTMACHT DIGITAL");
        assert_eq!(a.artist, "Anthony Rother");
        assert_eq!(a.url, "https://anthonyrother.bandcamp.com/album/weltmacht-digital");
        assert_eq!(a.art_url.as_deref(), Some("https://f4.bcbits.com/img/a907795590_9.jpg"));
        assert_eq!(a.location.as_deref(), Some("Offenbach, Germany"));
        assert_eq!(a.released, Some(Release { day: 29, month: 1, year: 2021 }));
        // custom_domain prioritaire, item_type t -> /track/
        let b = &p.items[1];
        assert_eq!(b.url, "https://perso.example.com/track/un-single");
        assert_eq!(b.art_url, None);
    }

    #[test]
    fn client_side_filters() {
        let p = parse_discover(DISCOVER, 0).unwrap();
        let now = release_epoch(&Release { day: 13, month: 11, year: 2026 });
        // sans filtre : tout passe
        assert!(p.items.iter().all(|i| item_matches(i, "", 0, now)));
        // localisation, insensible à la casse et aux accents
        assert!(item_matches(&p.items[1], "paris", 0, now));
        assert!(!item_matches(&p.items[0], "paris", 0, now));
        assert!(item_matches(&p.items[0], "offenbach germany", 0, now)); // mots dans le désordre OK
        // ancienneté : l'item de 2021 a plus de 365 jours en nov. 2026
        assert!(!item_matches(&p.items[0], "", 365, now));
        assert!(item_matches(&p.items[1], "", 365, now)); // nov. 2026 < 365 jours
        assert!(item_matches(&p.items[0], "", 2000 * 365, now)); // limite large
        // les deux filtres combinés
        assert!(item_matches(&p.items[1], "france", 30, now));
        assert!(!item_matches(&p.items[0], "france", 365, now));
    }

    #[test]
    fn live_search() {
        if std::env::var_os("BCPLAYER_LIVE").is_none() {
            return;
        }
        let hits = search("lacunae", "").unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().any(|h| h.kind == 'a' && h.url.starts_with("https://")));
        assert!(hits.iter().all(|h| h.url.starts_with("https://")));
        let albums = search("lacunae", "a").unwrap();
        assert!(albums.iter().all(|h| h.kind == 'a'));
        let bands = search("noah", "b").unwrap();
        eprintln!("bands for noah/b: {}", bands.len());
        assert!(bands.iter().all(|h| h.kind == 'b'));
        assert!(!bands.is_empty());
    }

    #[test]
    fn live_discover() {
        if std::env::var_os("BCPLAYER_LIVE").is_none() {
            return;
        }
        let p = DiscoverParams { genre: "electronic".into(), sort: "top".into(), ..Default::default() };
        let page = discover(&p).unwrap();
        assert!(!page.items.is_empty());
        assert!(page.total > 0);
        assert!(page.items.iter().all(|i| i.url.starts_with("https://")));
        assert!(page.items.iter().all(|i| i.art_url.is_some()));
        // page suivante
        let p2 = DiscoverParams { page: 1, ..p };
        let page2 = discover(&p2).unwrap();
        assert!(!page2.items.is_empty());
        assert_ne!(page2.items[0].url, page.items[0].url);
    }
}
