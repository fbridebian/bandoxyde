//! Discover de la page bandcamp.com/discover (`discover_web`, pagination par curseur), tags normalisés, et `discover_auto` qui l'essaie
//! d'abord puis se replie sur l'ancienne API (`discover`).

use super::{discover, DiscoverItem, DiscoverPage, DiscoverParams};
use crate::bandcamp::{self, json_text};
use crate::diag;
use crate::lock::lock_or_recover;
use crate::playlists::art_url_from_id;
use anyhow::{anyhow, Result};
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

/// Texte non vide sous la clé `key` (`bandLocation` vaut `""` quand l'artiste n'a pas de lieu).
fn non_empty(v: &Value, key: &str) -> Option<String> {
    json_text(v, key).filter(|s| !s.is_empty())
}

/// Analyse la réponse de discover_web. Ne lit que les champs vus dans une réponse réelle (`tests/fixtures/discover_web.json`) ; une réponse
/// sans tableau `results` est une erreur, pour que `discover_auto` se replie sur l'ancienne API.
pub fn parse_discover_web(raw: &str, page: u32) -> Result<(DiscoverPage, Option<String>)> {
    let v: Value = bandcamp::json_of(raw, "discover_web")?;
    if v.get("error").and_then(Value::as_bool).unwrap_or(false) {
        return Err(anyhow!("discover_web en erreur : {}", non_empty(&v, "error_message").unwrap_or_else(|| "?".into())));
    }
    let Some(arr) = v.get("results").and_then(Value::as_array) else {
        return Err(anyhow!("discover_web : format de réponse inattendu (pas de `results`)"));
    };
    let mut items = vec![];
    for it in arr {
        let (Some(title), Some(url)) = (non_empty(it, "title"), non_empty(it, "itemUrl")) else { continue };
        // `itemUrl` porte un `?from=discover_page` inutile : on le retire.
        let url = url.split('?').next().unwrap_or("").to_string();
        if !bandcamp::is_https(&url) {
            continue;
        }
        items.push(DiscoverItem {
            title,
            artist: non_empty(it, "bandName").unwrap_or_default(),
            url,
            art_url: it.get("primaryImage").and_then(|i| i.get("imageId")).and_then(art_url_from_id),
            location: non_empty(it, "bandLocation"),
            released: non_empty(it, "releaseDate").as_deref().and_then(bandcamp::parse_release),
            // discover_web ne donne que `bandGenreId` (numérique) : pas de nom de genre.
            genre: None,
        });
    }
    let next = non_empty(&v, "cursor").filter(|c| c != "*");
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
    fn champs_du_corps_discover_web() {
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

    // Extrait d'une réponse RÉELLE (`bandoxyde discover --raw`, 6 décembre 2026, sans cookie : rien de personnel) : quatre résultats gardés
    // tels quels, sauf `playerData` (adresse de flux à jeton, jamais lue). Le format est aussi vérifié sur le serveur par `reseau_discover_web`.
    const DISCOVER_WEB: &str = include_str!("../../tests/fixtures/discover_web.json");

    #[test]
    fn analyse_de_la_reponse_reelle_de_discover_web() {
        let (p, next) = parse_discover_web(DISCOVER_WEB, 0).unwrap();
        assert_eq!(p.items.len(), 4);
        let a = &p.items[0];
        assert_eq!((a.title.as_str(), a.artist.as_str()), ("Entropy", "King Gizzard & The Lizard Wizard"));
        assert_eq!(a.url, "https://kinggizzard.bandcamp.com/album/entropy");
        assert_eq!(a.art_url.as_deref(), Some("https://f4.bcbits.com/img/a743692592_9.jpg"));
        assert_eq!(a.location.as_deref(), Some("Melbourne, Australia"));
        assert_eq!(a.released, Some(Release { day: 4, month: 12, year: 2026 }));
        assert_eq!(a.genre, None);
        assert_eq!(p.items[1].location, None, "un lieu vide (`\"\"`) n'est pas un lieu");
        assert_eq!(p.items[1].released, Some(Release { day: 20, month: 3, year: 2026 }));
        assert_eq!(p.items[3].artist, "Neotropolis Records", "pour un album collectif, `bandName` est le label");
        assert_eq!(next.as_deref(), Some("AoMIQvAKPXin/4ueogMrYTE5MzQzNDIwMjY="));
        assert_eq!(p.total, 6_585_539);
        assert_eq!(p.page, 0);
    }

    // Écrits à la main : les cas que le relevé réel ne contient pas (dernière page, résultat sans titre ou sans adresse https, erreur).
    #[test]
    fn discover_web_derniere_page_resultats_incomplets_et_erreurs() {
        let (p, next) = parse_discover_web(r#"{"results":[]}"#, 3).unwrap();
        assert!(p.items.is_empty() && next.is_none() && p.total == 0 && p.page == 3);
        let raw = r#"{"resultCount":9,"cursor":"c","results":[
            {"title":"Sans URL","bandName":"Y"},
            {"title":"","itemUrl":"https://x.bandcamp.com/album/a"},
            {"title":"Http","itemUrl":"http://x.bandcamp.com/album/b"},
            {"title":"Bon","itemUrl":"https://x.bandcamp.com/track/c"}]}"#;
        let (p, _) = parse_discover_web(raw, 0).unwrap();
        assert_eq!(p.items.len(), 1);
        assert_eq!(p.items[0].url, "https://x.bandcamp.com/track/c");
        assert!(p.items[0].artist.is_empty() && p.items[0].art_url.is_none());
        let (p, next) = parse_discover_web(r#"{"results":[{"title":"A","itemUrl":"https://x.bandcamp.com/album/a"}]}"#, 0).unwrap();
        assert!(p.items.len() == 1 && next.is_none() && p.total == 0, "sans curseur : dernière page, même avec des résultats");
        let (p, _) = parse_discover_web(r#"{"cursor":"*","results":[]}"#, 0).unwrap();
        assert_eq!(p.total, 0, "le curseur `*` n'est pas un curseur de page suivante");
        // format inattendu / erreur : Err (déclenche le repli)
        assert!(parse_discover_web(r#"{"foo":1}"#, 0).is_err());
        assert!(parse_discover_web(r#"{"error":true,"error_message":"nope"}"#, 0).is_err());
        assert!(parse_discover_web("pas du json", 0).is_err());
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn reseau_discover_web() {
        let p = DiscoverParams { genre: "electronic".into(), sort: "top".into(), ..Default::default() };
        let (page, next) = discover_web(&p, "*").unwrap();
        assert!(!page.items.is_empty());
        assert!(page.items.iter().all(|i| bandcamp::is_https(&i.url)));
        assert!(next.is_some(), "pas de curseur de page suivante : champ `cursor` mal nommé ?");
    }
}
