//! Discover de la page bandcamp.com/discover (`discover_web`, pagination par curseur), tags normalisés, et `discover_auto` qui l'essaie
//! d'abord puis se replie sur l'ancienne API (`discover`).

use super::{discover, text, url_from_hints, DiscoverItem, DiscoverPage, DiscoverParams};
use crate::bandcamp;
use crate::diag;
use crate::lock::lock_or_recover;
use crate::playlists::art_url_from_id;
use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;

/// Nombre de résultats demandés par page (`size`).
pub const WEB_PAGE_SIZE: u32 = 48;

/// Valeur de `DiscoverPage::total` quand le serveur ne donne pas de total mais qu'une page suivante existe.
/// (`0` après une page non vide = plus rien à charger.)
pub const TOTAL_UNKNOWN: u64 = u64::MAX;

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
/// `category_id` (format : 0 = tous) et `time_facet_id` (fenêtre de temps : null = depuis toujours) sont
/// envoyés à ces valeurs fixes ; la période est filtrée côté client (`window_days`).
pub fn web_body(p: &DiscoverParams, cursor: &str) -> Value {
    serde_json::json!({
        "category_id": 0,
        "tag_norm_names": web_tags(p),
        "geoname_id": p.geoname_id,
        "slice": p.sort,
        "time_facet_id": null,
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
        lock_or_recover(&CURSORS).as_ref().filter(|t| t.0 == fp).and_then(|t| t.1.get(&p.page).cloned())
    };
    let Some(cursor) = cursor else { return discover(p) };
    match discover_web(p, &cursor) {
        Ok((page, next)) => {
            let mut g = lock_or_recover(&CURSORS);
            if p.page == 0 || g.as_ref().map(|t| t.0 != fp).unwrap_or(true) {
                *g = Some((fp, HashMap::new()));
            }
            if let (Some(t), Some(n)) = (g.as_mut(), next) {
                t.1.insert(p.page + 1, n);
            }
            Ok(page)
        }
        Err(e) if p.page == 0 => {
            *lock_or_recover(&CURSORS) = None;
            if p.geoname_id != 0 {
                // L'ancienne API ne sait pas filtrer par lieu : mieux vaut une erreur que des résultats hors sujet.
                return Err(e.context("discover_web indisponible : le filtre de lieu n'existe pas avec l'ancienne API"));
            }
            diag::report("discover", format_args!("discover_web indisponible ({e:#}) : repli sur l'ancienne API"));
            discover(p)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::Release;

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
        let p = DiscoverParams { genre: "jazz".into(), sort: "new".into(), geoname_id: 2988507, ..Default::default() };
        let b = web_body(&p, "*");
        assert_eq!(b["tag_norm_names"], serde_json::json!(["jazz"]));
        assert_eq!(b["slice"], "new");
        assert_eq!(b["category_id"], 0);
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
    #[ignore = "réseau : cargo test -- --ignored"]
    fn live_discover_web() {
        let p = DiscoverParams { genre: "electronic".into(), sort: "top".into(), ..Default::default() };
        let (page, next) = discover_web(&p, "*").unwrap();
        assert!(!page.items.is_empty());
        assert!(page.items.iter().all(|i| i.url.starts_with("https://")));
        assert!(next.is_some(), "pas de curseur de page suivante : champ `cursor` mal nommé ?");
    }
}
