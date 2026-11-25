//! Localisation des artistes, pour filtrer la collection et les souhaits par lieu.
//!
//! Les listes de Bandcamp (`collection_items`, `wishlist_items`) ne donnent pas le lieu des artistes :
//! il se lit sur la page de l'artiste (`<span class="location secondaryText">Paris, France</span>`).
//! Une seule requête par artiste (clé = origine de l'URL de l'élément), résultat gardé sur disque
//! (`~/.cache/bandoxyde/locations.json`, droits 0600). Une valeur vide signifie « page lue, aucun
//! lieu affiché » : on ne la relit pas.

use crate::{bandcamp, covers};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::PathBuf;

/// Clé d'un artiste : l'origine de la page de l'élément (`https://artiste.bandcamp.com/`).
/// `None` si l'élément n'a pas d'adresse exploitable.
pub fn artist_key(item_url: &str) -> Option<String> {
    if item_url.starts_with("https://") || item_url.starts_with("http://") {
        Some(bandcamp::origin_of(item_url))
    } else {
        None
    }
}

fn decode_entities(s: &str) -> String {
    // `&amp;` en dernier, pour ne pas décoder deux fois.
    s.replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Balises sans contenu ni balise fermante.
const VOID_TAGS: &[&str] = &["br", "hr", "img", "input", "meta", "link", "wbr"];

/// Contenu HTML d'un élément : de `start` (juste après le `>` de sa balise ouvrante) jusqu'à sa balise
/// fermante, en tenant compte des éléments imbriqués. `None` si elle est introuvable (ou trop loin).
fn inner_html(html: &str, start: usize) -> Option<&str> {
    let mut depth = 0_i32;
    let mut i = start;
    while let Some(off) = html[i..].find('<') {
        let lt = i + off;
        if lt - start > 5000 {
            return None;
        }
        let rest = &html[lt + 1..];
        if rest.starts_with("!--") {
            i = lt + 1 + rest.find("-->")? + 3;
            continue;
        }
        let gt = lt + 1 + rest.find('>')?;
        let tag = &html[lt + 1..gt];
        if tag.starts_with('/') {
            if depth == 0 {
                return Some(&html[start..lt]);
            }
            depth -= 1;
        } else {
            let name = tag.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
            if !tag.ends_with('/') && !VOID_TAGS.contains(&name.as_str()) {
                depth += 1;
            }
        }
        i = gt + 1;
    }
    None
}

/// Texte d'un fragment HTML : balises retirées (chacune compte pour une espace), entités décodées,
/// espaces normalisées. `<span>Lille</span>, <span>France</span>` donne `Lille, France`.
fn text_of(inner: &str) -> String {
    let mut out = String::new();
    let mut rest = inner;
    while let Some(p) = rest.find('<') {
        out.push_str(&rest[..p]);
        out.push(' ');
        let after = &rest[p..];
        let end = if after.starts_with("<!--") { after.find("-->").map(|e| e + 3) } else { after.find('>').map(|e| e + 1) };
        match end {
            Some(e) => rest = &after[e..],
            None => return clean(&out),
        }
    }
    out.push_str(rest);
    clean(&out)
}

fn clean(s: &str) -> String {
    decode_entities(s).split_whitespace().collect::<Vec<_>>().join(" ").replace(" ,", ",")
}

/// Textes des (au plus `max`) éléments de classe `location` non vides, dans l'ordre, sans doublon.
fn location_elements(html: &str, max: usize) -> Vec<String> {
    const NEEDLE: &str = "class=\"location";
    let mut out: Vec<String> = Vec::new();
    let mut from = 0;
    while out.len() < max {
        let Some(i) = html[from..].find(NEEDLE) else { break };
        let at = from + i + NEEDLE.len();
        from = at;
        // `class="location"` ou `class="location secondaryText"`, mais pas `class="location-xyz"`.
        if !matches!(html[at..].chars().next(), Some('"') | Some(' ')) {
            continue;
        }
        let Some(gt) = html[at..].find('>') else { break };
        let Some(inner) = inner_html(html, at + gt + 1) else { continue };
        let text = text_of(inner);
        if !text.is_empty() && !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

/// Lieu d'une page d'artiste ou d'album. Quand le bloc `band-name-location` existe, on y lit TOUS les
/// éléments « location » (ville et pays peuvent être des éléments séparés : `Lille` + `France` donne
/// `Lille, France`) et rien d'autre ; sinon, le premier élément « location » non vide de la page.
pub fn parse_location(html: &str) -> Option<String> {
    if let Some(p) = html.find("id=\"band-name-location\"") {
        if let Some(gt) = html[p..].find('>') {
            if let Some(block) = inner_html(html, p + gt + 1) {
                let parts = location_elements(block, 4);
                if !parts.is_empty() {
                    // Un morceau déjà contenu dans un autre plus long (`Lille` dans `Lille, France`) est inutile.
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
    let base = match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".cache"),
    };
    Some(base.join("bandoxyde").join("locations.json"))
}

/// Cache disque : origine d'artiste → lieu (chaîne vide = aucun lieu sur la page). Illisible = vide.
pub fn load() -> HashMap<String, String> {
    path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(map: &HashMap<String, String>) -> Result<()> {
    let p = path().context("dossier de cache introuvable")?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    covers::write_atomic_private(&p, &serde_json::to_vec(map)?)?;
    Ok(())
}

/// Supprime le cache (à la déconnexion : il révèle les artistes suivis).
pub fn clear() {
    if let Some(p) = path() {
        let _ = std::fs::remove_file(p);
    }
}

/// Lit la page de l'artiste (sans cookie) et en extrait le lieu. `Ok(None)` : page lue, aucun lieu.
pub fn fetch(artist_origin: &str) -> Result<Option<String>> {
    let html = bandcamp::fetch_page(artist_origin, None)?;
    Ok(parse_location(&html))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_the_origin_of_the_page() {
        assert_eq!(artist_key("https://noah390.bandcamp.com/album/lacunae").as_deref(), Some("https://noah390.bandcamp.com/"));
        assert_eq!(artist_key("https://musique.exemple.fr/track/x?a=1").as_deref(), Some("https://musique.exemple.fr/"));
        assert_eq!(artist_key("pas une url"), None);
        assert_eq!(artist_key(""), None);
    }

    #[test]
    fn location_is_read_from_the_band_header() {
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
        assert_eq!(parse_location(r#"<div class="location-picker">Nulle part</div>"#), None);
        // Un élément vide est sauté, le suivant est lu.
        let html = r#"<span class="location"></span><span class="location secondaryText">Lille, France</span>"#;
        assert_eq!(parse_location(html).as_deref(), Some("Lille, France"));
        // Balise jamais fermée : pas de panique.
        assert_eq!(parse_location(r#"<span class="location secondaryText">Paris"#), None);
    }

    #[test]
    fn city_and_country_in_separate_elements_are_both_kept() {
        // Frères : deux éléments « location » dans le bloc de l'artiste.
        let siblings = r#"<p id="band-name-location"><span class="title">Dudin</span>
            <span class="location secondaryText">Lille</span><span class="location secondaryText">France</span></p>"#;
        assert_eq!(parse_location(siblings).as_deref(), Some("Lille, France"));
        // Imbriqués : tout le texte de l'élément, pas seulement celui d'avant la première balise.
        let nested = r#"<span class="location secondaryText"><span>Lille</span>, <span>France</span></span>"#;
        assert_eq!(parse_location(nested).as_deref(), Some("Lille, France"));
        let mixed = r#"<span class="location">Lille<span class="country">, France</span></span>"#;
        assert_eq!(parse_location(mixed).as_deref(), Some("Lille, France"));
        // Un lieu qui en contient un autre n'est pas répété.
        let twice = r#"<p id="band-name-location"><span class="location">Lille, France</span><span class="location">Lille</span></p>"#;
        assert_eq!(parse_location(twice).as_deref(), Some("Lille, France"));
    }

    #[test]
    fn only_the_artist_block_is_read_when_it_exists() {
        let html = r#"<div class="location">Ailleurs</div>
            <p id="band-name-location"><span class="title">Dudin</span><span class="location secondaryText">Lille, France</span></p>
            <div class="location">Encore ailleurs</div>"#;
        assert_eq!(parse_location(html).as_deref(), Some("Lille, France"));
        // Sans ce bloc : premier élément non vide de la page.
        assert_eq!(parse_location(r#"<div class="location">Ailleurs</div>"#).as_deref(), Some("Ailleurs"));
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn live_artist_location() {
        // Vérifie que le balisage attendu existe toujours sur une vraie page d'artiste.
        let loc = fetch("https://noah390.bandcamp.com/").unwrap();
        assert!(loc.is_some_and(|l| !l.is_empty()), "aucun lieu trouvé : le balisage de Bandcamp a peut-être changé");
        // Ville ET pays (Lille, France) : pas seulement la ville.
        let dudin = fetch("https://dudin.bandcamp.com/").unwrap().unwrap_or_default().to_lowercase();
        assert!(dudin.contains("lille") && dudin.contains("france"), "lieu lu : {dudin:?}");
    }
}
