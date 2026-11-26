//! Recherche globale et « discover » Bandcamp — API JSON non documentées de bandcamp.com,
//! utilisables sans cookie (aucun secret n'y est envoyé) :
//!
//! - search   : POST /api/bcsearch_public_api/1/autocomplete_elastic
//! - discover : GET  /api/discover/2/get?g=&s=&p=&f=all[&t=]  (le paramètre `w` du serveur
//!   n'accepte que 0/90/365 — toute autre valeur renvoie 0 résultat — donc le filtrage
//!   par période se fait côté client, cf. `item_matches`)
//!
//! - discover_web : POST /api/discover/1/discover_web (celle de la page bandcamp.com/discover ; pagination par
//!   curseur). FORMAT NON VÉRIFIÉ : à confirmer dans les outils de développement du navigateur
//!   (onglet Réseau) ou avec `bandoxyde discover --raw`. `discover_auto` l'essaie d'abord et se replie
//!   sur l'ancienne API `discover/2/get` si elle échoue.
//!
//! Avec l'ancienne API, la localisation et la période ne sont pas des paramètres serveur fiables (testé) :
//! elles sont filtrées côté client sur `location_text` et `publish_date` de chaque item.

use crate::bandcamp::{self, Release};
use crate::playlists::art_url_from_id;
use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;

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

/// Tris discover (slug, libellé). « Recommandés » (`rec`) est retiré : il ne fonctionne pas avec discover_web.
pub const SORTS: &[(&str, &str)] = &[("new", "Nouveautés"), ("top", "Best-sellers")];

/// Fenêtres de temps proposées (jours, libellé). Le paramètre serveur `w` n'est pas fiable
/// (seules 0/90/365 sont acceptées, les autres donnent 0 résultat) : le filtrage par
/// période se fait donc côté client sur la date de sortie de chaque item (`item_matches`).
pub const TIME_WINDOWS: &[(u32, &str)] =
    &[(0, "Depuis toujours"), (7, "7 derniers jours"), (30, "30 derniers jours"), (180, "6 derniers mois"), (365, "Cette année")];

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
                art_url: r.get("art_id").and_then(art_url_from_id).or_else(|| text(r, "img").filter(|u| u.starts_with("https://"))),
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
        let art_url = bandcamp::extract_attr_after(seg, "<img", "src").filter(|s| s.starts_with("https://"));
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
    /// Tri : "new" | "top".
    pub sort: String,
    pub page: u32,
    pub tag: String,
    /// Fenêtre serveur `w` en jours (n'agit qu'avec s=new) ; 0 = depuis toujours.
    pub window_days: u32,
    /// discover_web : identifiant de lieu (`geoname_id`) ; 0 = partout. Aucune table de lieux pour l'instant.
    pub geoname_id: u64,
    /// discover_web : format (`category_id`) ; 0 = tous. Voir `FORMATS`.
    pub format_id: u32,
    /// discover_web : fenêtre de temps (`time_facet_id`) ; `None` = depuis toujours.
    pub time_facet_id: Option<u32>,
}

impl Default for DiscoverParams {
    fn default() -> Self {
        Self {
            genre: "all".into(),
            sort: "top".into(),
            page: 0,
            tag: String::new(),
            window_days: 0,
            geoname_id: 0,
            format_id: 0,
            time_facet_id: None,
        }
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

/// URL d'un item via `url_hints { subdomain, custom_domain, slug, item_type }`.
fn url_from_hints(it: &Value) -> Option<String> {
    let h = it.get("url_hints")?;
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
}

/// Appel à l'ancienne API discover (public, sans cookie).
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
        return Err(anyhow!("API discover en erreur : {}", v.get("error_message").and_then(Value::as_str).unwrap_or("?")));
    }
    let total = v.get("total_count").and_then(Value::as_u64).unwrap_or(0);
    let mut items = vec![];
    if let Some(arr) = v.get("items").and_then(Value::as_array) {
        for it in arr {
            let title = text(it, "primary_text").unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let url = url_from_hints(it);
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

// ---------- discover_web (API de la page bandcamp.com/discover) ----------

/// Nombre de résultats demandés par page (`size`).
pub const WEB_PAGE_SIZE: u32 = 48;

/// Valeur de `DiscoverPage::total` quand le serveur ne donne pas de total mais qu'une page suivante existe.
/// (`0` après une page non vide = plus rien à charger.)
pub const TOTAL_UNKNOWN: u64 = u64::MAX;

/// Formats proposés par la page discover (`category_id`, libellé). Seul « tous » est connu avec certitude :
/// compléter avec les identifiants relevés dans les requêtes de la page.
pub const FORMATS: &[(u32, &str)] = &[(0, "Tous formats")];

/// Forme normalisée d'un tag (`tag_norm_names`) : minuscules, espaces -> tirets (« Field Recording » -> `field-recording`).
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

/// `tag_norm_names` : le genre choisi (c'est un tag pour Bandcamp) puis les tags saisis, séparés par des virgules.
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

/// Corps JSON de la requête discover_web. `cursor` : `"*"` pour la première page.
pub fn web_body(p: &DiscoverParams, cursor: &str) -> Value {
    serde_json::json!({
        "category_id": p.format_id,
        "tag_norm_names": web_tags(p),
        "geoname_id": p.geoname_id,
        "slice": p.sort,
        "time_facet_id": p.time_facet_id,
        "cursor": cursor,
        "size": WEB_PAGE_SIZE,
        "include_result_types": ["a", "s"],
    })
}

const WEB_URL: &str = "https://bandcamp.com/api/discover/1/discover_web";

/// Réponse brute de discover_web (pour `bandoxyde discover --raw` : vérifier le format réel).
pub fn discover_web_raw(p: &DiscoverParams, cursor: &str) -> Result<String> {
    bandcamp::post_json(WEB_URL, &web_body(p, cursor).to_string())
}

/// Une page discover_web : la page et le curseur de la suivante (`None` = dernière page).
pub fn discover_web(p: &DiscoverParams, cursor: &str) -> Result<(DiscoverPage, Option<String>)> {
    parse_discover_web(&discover_web_raw(p, cursor)?, p.page)
}

/// Premier texte non vide parmi plusieurs noms de champ possibles (le format exact n'est pas vérifié).
fn first_text(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| text(v, k)).filter(|s| !s.is_empty())
}

/// Analyse la réponse de discover_web. Tolérante sur les noms de champs (non vérifiés) ; une réponse sans
/// tableau de résultats est une erreur, pour que `discover_auto` se replie sur l'ancienne API.
pub fn parse_discover_web(raw: &str, page: u32) -> Result<(DiscoverPage, Option<String>)> {
    let v: Value = serde_json::from_str(raw).context("réponse discover_web illisible")?;
    if v.get("error").and_then(Value::as_bool).unwrap_or(false) {
        return Err(anyhow!("discover_web en erreur : {}", first_text(&v, &["error_message", "message"]).unwrap_or_else(|| "?".into())));
    }
    let arr = ["results", "items"]
        .iter()
        .find_map(|k| v.get(*k).and_then(Value::as_array))
        .ok_or_else(|| anyhow!("discover_web : format de réponse inattendu (ni `results` ni `items`)"))?;
    let mut items = vec![];
    for it in arr {
        let Some(title) = first_text(it, &["title", "primary_text"]) else { continue };
        // `itemUrl` porte un `?from=discover_page` inutile : on le retire.
        let url = first_text(it, &["itemUrl", "item_url", "tralbum_url"])
            .map(|u| u.split('?').next().unwrap_or("").to_string())
            .filter(|u| u.starts_with("https://"))
            .or_else(|| url_from_hints(it));
        let Some(url) = url.filter(|u| u.starts_with("https://")) else { continue };
        items.push(DiscoverItem {
            title,
            artist: first_text(it, &["bandName", "band_name", "secondary_text"]).unwrap_or_default(),
            url,
            art_url: it
                .get("primaryImage")
                .and_then(|i| i.get("imageId"))
                .or_else(|| it.get("art_id"))
                .and_then(art_url_from_id)
                .or_else(|| first_text(it, &["art_url"]).filter(|u| u.starts_with("https://"))),
            location: first_text(it, &["bandLocation", "location", "band_location", "location_text"]),
            released: first_text(it, &["releaseDate", "publishDate", "publish_date", "release_date"])
                .as_deref()
                .and_then(bandcamp::parse_release),
            genre: first_text(it, &["genre", "genre_text"]),
        });
    }
    let next = first_text(&v, &["cursor", "nextCursor", "next_cursor"]).filter(|c| c != "*");
    // `resultCount` = total serveur. Sans curseur suivant, c'est la dernière page : total 0 = « terminé »
    // (sinon « Charger plus » resterait affiché et retomberait sur l'ancienne API).
    let total = match (&next, v.get("resultCount").and_then(Value::as_u64)) {
        (None, _) => 0,
        (Some(_), Some(n)) => n,
        (Some(_), None) => TOTAL_UNKNOWN,
    };
    Ok((DiscoverPage { items, total, page }, next))
}

// ---------- recherche de lieux (geoname_search) ----------

/// Un lieu proposé par `geoname_search` : `id` = GeoNames ID, à passer en `geoname_id` à discover_web.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub id: u64,
    pub name: String,
    /// Nom affiché, avec la région (« Paris, Île-de-France »).
    pub fullname: String,
}

/// Texte envoyé à `geoname_search` : le serveur ne comprend que le nom de la ville (« Lille, France » ou
/// « Lille fr » ne donnent rien) ; on garde donc ce qui précède la première virgule.
fn place_query(q: &str) -> &str {
    q.split(',').next().unwrap_or("").trim()
}

/// Cherche des lieux par leur nom (POST /api/location/1/geoname_search, sans cookie).
pub fn search_places(q: &str, n: u32) -> Result<Vec<Place>> {
    let body = serde_json::json!({ "q": place_query(q), "n": n, "geocoder_fallback": false });
    parse_places(&bandcamp::post_json("https://bandcamp.com/api/location/1/geoname_search", &body.to_string())?)
}

/// Analyse la réponse de `geoname_search` (`results[]` : `id` en texte, `name`, `fullname`).
pub fn parse_places(raw: &str) -> Result<Vec<Place>> {
    let v: Value = serde_json::from_str(raw).context("réponse geoname_search illisible")?;
    if v.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(anyhow!("recherche de lieux en erreur"));
    }
    let arr = v.get("results").and_then(Value::as_array).ok_or_else(|| anyhow!("geoname_search : format de réponse inattendu"))?;
    Ok(arr
        .iter()
        .filter_map(|r| {
            let id = match r.get("id")? {
                Value::String(s) => s.parse::<u64>().ok()?,
                Value::Number(n) => n.as_u64()?,
                _ => return None,
            };
            let name = text(r, "name")?;
            let fullname = text(r, "fullname").filter(|f| !f.is_empty()).unwrap_or_else(|| name.clone());
            Some(Place { id, name, fullname })
        })
        .collect())
}

/// Curseurs de la pagination discover_web : (empreinte des filtres, numéro de page -> curseur de cette page).
/// L'interface pagine par numéro de page ; on garde ici le curseur de chaque page suivante. L'empreinte évite
/// d'utiliser le curseur d'une autre recherche.
static CURSORS: Mutex<Option<(String, HashMap<u32, String>)>> = Mutex::new(None);

/// Discover « comme le site » : discover_web d'abord, ancienne API en repli.
/// - page 0 : discover_web ; en cas d'échec (réseau, format inattendu), repli sur `discover` ;
/// - page > 0 : curseur gardé à la page précédente ; sans curseur (la page 0 venait de l'ancienne API), `discover`.
pub fn discover_auto(p: &DiscoverParams) -> Result<DiscoverPage> {
    let fp = web_body(p, "").to_string();
    let cursor = if p.page == 0 {
        Some("*".to_string())
    } else {
        CURSORS.lock().ok().and_then(|g| g.as_ref().filter(|t| t.0 == fp).and_then(|t| t.1.get(&p.page).cloned()))
    };
    let Some(cursor) = cursor else { return discover(p) };
    match discover_web(p, &cursor) {
        Ok((page, next)) => {
            if let Ok(mut g) = CURSORS.lock() {
                if p.page == 0 || g.as_ref().map(|t| t.0 != fp).unwrap_or(true) {
                    *g = Some((fp, HashMap::new()));
                }
                if let (Some(t), Some(n)) = (g.as_mut(), next) {
                    t.1.insert(p.page + 1, n);
                }
            }
            Ok(page)
        }
        Err(e) if p.page == 0 => {
            if let Ok(mut g) = CURSORS.lock() {
                *g = None;
            }
            if p.geoname_id != 0 {
                // L'ancienne API ne sait pas filtrer par lieu : mieux vaut une erreur que des résultats hors sujet.
                return Err(e.context("discover_web indisponible : le filtre de lieu n'existe pas avec l'ancienne API"));
            }
            eprintln!("discover_web indisponible ({e:#}) : repli sur l'ancienne API");
            discover(p)
        }
        Err(e) => Err(e),
    }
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
    #[ignore = "réseau : cargo test -- --ignored"]
    fn live_artist_albums() {
        // Réseau requis (ignoré par défaut) : .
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
    fn tags_normalises() {
        assert_eq!(norm_tag("Field Recording"), "field-recording");
        assert_eq!(norm_tag("  Hip-Hop "), "hip-hop");
        assert_eq!(norm_tag("R&B/Soul"), "rbsoul");
        assert_eq!(norm_tag(""), "");
        let p = DiscoverParams { genre: "electronic".into(), tag: "Dark Ambient, drone, electronic".into(), ..Default::default() };
        assert_eq!(web_tags(&p), vec!["electronic", "dark-ambient", "drone"]);
        assert!(web_tags(&DiscoverParams::default()).is_empty());
    }

    #[test]
    fn web_body_fields() {
        let p = DiscoverParams { genre: "jazz".into(), sort: "new".into(), format_id: 2, geoname_id: 2988507, ..Default::default() };
        let b = web_body(&p, "*");
        assert_eq!(b["tag_norm_names"], serde_json::json!(["jazz"]));
        assert_eq!(b["slice"], "new");
        assert_eq!(b["category_id"], 2);
        assert_eq!(b["geoname_id"], 2988507);
        assert_eq!(b["cursor"], "*");
        assert_eq!(b["size"], WEB_PAGE_SIZE);
        assert!(b["time_facet_id"].is_null());
        assert_eq!(b["include_result_types"], serde_json::json!(["a", "s"]));
    }

    // Réponse SUPPOSÉE (format non vérifié) : à remplacer par une vraie réponse relevée dans le navigateur.
    const DISCOVER_WEB: &str = r#"{"resultCount":1982962,"batchResultCount":2,"cursor":"abc123","results":[
        {"itemId":321472596,"itemType":"a","title":"Lacunae","itemUrl":"https://noah390.bandcamp.com/album/lacunae?from=discover_page",
         "primaryImage":{"imageId":4128034778,"isArt":true},"bandName":"Noah",
         "bandLocation":"Roubaix, France","bandGenreId":10,"releaseDate":"2021-01-29 00:00:00 UTC"},
        {"title":"Via hints","band_name":"X","url_hints":{"subdomain":"x","slug":"via-hints","item_type":"t"}},
        {"title":"Sans URL","band_name":"Y"}
    ]}"#;

    #[test]
    fn discover_web_parsing() {
        let (p, next) = parse_discover_web(DISCOVER_WEB, 0).unwrap();
        assert_eq!(p.items.len(), 2); // l'item sans URL est sauté
        assert_eq!(p.items[0].artist, "Noah");
        assert_eq!(p.items[0].url, "https://noah390.bandcamp.com/album/lacunae");
        assert_eq!(p.items[0].released, Some(Release { day: 29, month: 1, year: 2021 }));
        assert_eq!(p.items[0].location.as_deref(), Some("Roubaix, France"));
        assert_eq!(p.items[0].art_url.as_deref(), Some("https://f4.bcbits.com/img/a4128034778_9.jpg"));
        assert_eq!(p.items[1].url, "https://x.bandcamp.com/track/via-hints");
        assert_eq!(next.as_deref(), Some("abc123"));
        assert_eq!(p.total, 1_982_962);
        // dernière page : plus de curseur
        let (p, next) = parse_discover_web(r#"{"results":[]}"#, 3).unwrap();
        assert!(p.items.is_empty() && next.is_none() && p.total == 0);
        // format inattendu / erreur : Err (déclenche le repli)
        assert!(parse_discover_web(r#"{"foo":1}"#, 0).is_err());
        assert!(parse_discover_web(r#"{"error":true,"error_message":"nope"}"#, 0).is_err());
        assert!(parse_discover_web("pas du json", 0).is_err());
    }

    #[test]
    fn places_parsing() {
        let raw = r#"{"ok":true,"results":[
            {"id":"2988507","name":"Paris","fullname":"Paris, Île-de-France"},
            {"id":4303602,"name":"Paris","fullname":"Paris, Kentucky"},
            {"id":"x","name":"Cassé","fullname":"Cassé"}],"count":3}"#;
        let v = parse_places(raw).unwrap();
        assert_eq!(v.len(), 2); // l'identifiant illisible est sauté
        assert_eq!(v[0], Place { id: 2988507, name: "Paris".into(), fullname: "Paris, Île-de-France".into() });
        assert_eq!(v[1].id, 4303602);
        assert!(parse_places(r#"{"ok":true,"results":[],"count":0}"#).unwrap().is_empty());
        assert!(parse_places(r#"{"ok":false}"#).is_err());
        assert!(parse_places(r#"{"ok":true}"#).is_err());
        assert_eq!(place_query("Lille, France"), "Lille");
        assert_eq!(place_query("  Paris "), "Paris");
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn live_places_and_geo_filter() {
        let paris = search_places("Paris", 5).unwrap();
        assert_eq!(paris.first().map(|p| p.id), Some(2988507));
        let p = DiscoverParams { genre: "electronic".into(), geoname_id: 2988507, ..Default::default() };
        let (page, _) = discover_web(&p, "*").unwrap();
        assert!(!page.items.is_empty());
        assert!(page.items.iter().all(|i| i.location.as_deref().is_some_and(|l| l.contains("Paris"))));
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn live_discover_web() {
        let p = DiscoverParams { genre: "electronic".into(), sort: "top".into(), ..Default::default() };
        let (page, next) = discover_web(&p, "*").unwrap();
        assert!(!page.items.is_empty());
        assert!(page.items.iter().all(|i| i.url.starts_with("https://")));
        assert!(next.is_some(), "pas de curseur de page suivante : champ `cursor` mal nommé ?");
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn live_search() {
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
    #[ignore = "réseau : cargo test -- --ignored"]
    fn live_discover() {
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
