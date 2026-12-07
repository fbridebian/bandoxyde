//! Recherche globale et « discover » Bandcamp — API JSON non documentées de bandcamp.com,
//! utilisables sans cookie (aucun secret n'y est envoyé) :
//!
//! - search   : POST /api/bcsearch_public_api/1/autocomplete_elastic
//! - discover : GET  /api/discover/2/get?g=&s=&p=&f=all[&t=]  (le paramètre `w` du serveur
//!   n'accepte que 0/90/365 — toute autre valeur renvoie 0 résultat — donc le filtrage
//!   par période se fait côté client, cf. `item_matches`)
//!
//! - discover_web : POST /api/discover/1/discover_web (celle de la page bandcamp.com/discover ; pagination par
//!   curseur). Le test `reseau_discover_web` vérifie sur le vrai serveur l'essentiel de la réponse (résultats, adresses https,
//!   curseur) ; l'analyse ne lit que les champs vus dans une réponse réelle (`tests/fixtures/discover_web.json`, API non documentée), et la
//!   réponse brute se relit avec `bandoxyde discover --raw`. `discover_auto` l'essaie d'abord et se replie sur l'ancienne API `discover/2/get` si elle échoue.
//!
//! Avec l'ancienne API, la localisation et la période ne sont pas des paramètres serveur fiables (testé) :
//! elles sont filtrées côté client sur `location_text` et `publish_date` de chaque item.
//!
//! Contenu :
//! - ici : tris et fenêtres de temps, dates, `DiscoverParams` / `DiscoverItem` / `DiscoverPage`, l'ancienne API (`discover`,
//!   `parse_discover`) et le filtrage côté client (`item_matches`) ;
//! - `search.rs` : recherche globale et albums d'un artiste (`SearchHit`) ;
//! - `web.rs` : `discover_web` (page bandcamp.com/discover), tags normalisés, `discover_auto` ;
//! - `places.rs` : recherche de lieux (`geoname_search`).
//!
//! Les noms publics des sous-modules sont ré-exportés explicitement ci-dessous : un nouveau nom public doit être ajouté à la liste
//! `pub use` correspondante, sinon il reste invisible hors du module.

use crate::bandcamp::{self, json_text, Release};
use crate::playlists::art_url_from_id;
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

/// Tris discover (slug, libellé). « Recommandés » (`rec`) est retiré : il ne fonctionne pas avec discover_web.
pub const SORTS: &[(&str, &str)] = &[("new", "Nouveautés"), ("top", "Best-sellers")];

/// Tri proposé d'emblée (un slug de `SORTS`) : celui de `DiscoverParams::default` et du sélecteur de l'Explorer.
pub const DEFAULT_SORT: &str = "top";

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

/// Paramètres d'une recherche discover : genre, tri, page, tag, fenêtre de dates et lieu.
#[derive(Debug, Clone)]
pub struct DiscoverParams {
    /// Slug de genre ("all" = tous).
    pub genre: String,
    /// Tri : "new" | "top".
    pub sort: String,
    pub page: u32,
    pub tag: String,
    /// Fenêtre de temps en jours (voir `TIME_WINDOWS`) ; 0 = depuis toujours. Jamais envoyée au serveur : la période se filtre côté client
    /// (`item_matches`).
    pub window_days: u32,
    /// discover_web : identifiant de lieu (`geoname_id`, voir `search_places`) ; 0 = partout. L'ancienne API ne sait pas filtrer par lieu.
    pub geoname_id: u64,
}

impl Default for DiscoverParams {
    fn default() -> Self {
        Self { genre: "all".into(), sort: DEFAULT_SORT.into(), page: 0, tag: String::new(), window_days: 0, geoname_id: 0 }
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

/// Une page de résultats discover : les items, le total annoncé par Bandcamp et le numéro de page.
#[derive(Debug, Clone)]
pub struct DiscoverPage {
    pub items: Vec<DiscoverItem>,
    pub total: u64,
    pub page: u32,
}

/// URL d'un item via `url_hints { subdomain, custom_domain, slug, item_type }`.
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
    let v: Value = bandcamp::json_of(raw, "discover")?;
    if v.get("error").and_then(Value::as_bool).unwrap_or(false) {
        return Err(anyhow!("API discover en erreur : {}", v.get("error_message").and_then(Value::as_str).unwrap_or("?")));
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

/// Filtre côté client : localisation (dans `location_text`, insensible casse/accents)
/// et ancienneté maximale en jours (via la date de sortie). `max_age_days = 0` = sans limite.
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
    fn dates_civiles_connues() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10957);
        assert_eq!(days_from_civil(2024, 1, 1), 19723);
        assert_eq!(release_epoch(&Release { day: 1, month: 1, year: 1970 }), 0);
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
    fn analyse_de_discover() {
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
    fn filtres_cote_client() {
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
    #[ignore = "réseau : cargo test -- --ignored"]
    fn reseau_lieux_et_filtre_geographique() {
        let paris = search_places("Paris", 5).unwrap();
        assert_eq!(paris.first().map(|p| p.id), Some(2988507));
        let p = DiscoverParams { genre: "electronic".into(), geoname_id: 2988507, ..Default::default() };
        let (page, _) = discover_web(&p, "*").unwrap();
        assert!(!page.items.is_empty());
        assert!(page.items.iter().all(|i| i.location.as_deref().is_some_and(|l| l.contains("Paris"))));
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn reseau_discover() {
        let p = DiscoverParams { genre: "electronic".into(), sort: "top".into(), ..Default::default() };
        let page = discover(&p).unwrap();
        assert!(!page.items.is_empty());
        assert!(page.total > 0);
        assert!(page.items.iter().all(|i| bandcamp::is_https(&i.url)));
        assert!(page.items.iter().all(|i| i.art_url.is_some()));
        // page suivante
        let p2 = DiscoverParams { page: 1, ..p };
        let page2 = discover(&p2).unwrap();
        assert!(!page2.items.is_empty());
        assert_ne!(page2.items[0].url, page.items[0].url);
    }
}
