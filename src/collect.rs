//! Ajout d'un album ou d'un morceau aux souhaits Bandcamp : la même requête que le bouton « wishlist » (cœur) du site.
//!
//! Ce point d'accès n'est pas documenté officiellement (il a été relevé sur le site et chez d'autres outils tiers) :
//! il peut changer sans préavis. Toute réponse inattendue est donc renvoyée telle quelle dans l'erreur, pour pouvoir
//! diagnostiquer. Déroulement : lecture de la page de l'élément **avec la session** (elle porte les identifiants de
//! l'élément et un « crumb », jeton propre à ce point d'accès), puis `POST https://bandcamp.com/collect_item_cb`.
//! Bandcamp exige le domaine de base, l'en-tête `X-Requested-With` et une origine `bandcamp.com`.
//! Les pages sur un domaine personnalisé d'artiste ne sont pas gérées : le cookie n'y est jamais envoyé.

use crate::bandcamp::{self, USER_AGENT};
use crate::local::{self, EntryKind};
use anyhow::{bail, Context, Result};
use serde_json::Value;

const COLLECT_URL: &str = "https://bandcamp.com/collect_item_cb";

/// Ce qu'il faut savoir d'une page pour demander son ajout aux souhaits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub item_id: i64,
    pub band_id: i64,
    /// `album` ou `track`.
    pub item_type: &'static str,
    pub crumb: String,
}

/// Lit les identifiants de l'élément (`data-tralbum`) et le crumb de `collect_item_cb` (`data-crumbs`) dans la page.
pub fn parse_target(html: &str, page_url: &str) -> Result<Target> {
    let kind =
        local::page_kind(page_url).context("seules les pages d'album ou de morceau sur bandcamp.com peuvent être ajoutées aux souhaits")?;
    let raw = bandcamp::extract_attr(html, "data-tralbum").context("données de la page introuvables (data-tralbum)")?;
    let data: Value = serde_json::from_str(&raw).context("JSON data-tralbum invalide")?;
    // L'identifiant est en général à la racine, parfois seulement dans `current`.
    let pick =
        |key: &str| data.get(key).and_then(Value::as_i64).or_else(|| data.get("current").and_then(|c| c.get(key)).and_then(Value::as_i64));
    let item_id = pick("id").context("identifiant de l'élément introuvable dans la page")?;
    let band_id = pick("band_id").context("identifiant de l'artiste introuvable dans la page")?;
    let crumb = find_crumb(html).context("jeton « crumb » introuvable : session expirée, ou page sur un domaine personnalisé ?")?;
    let item_type = match kind {
        EntryKind::Album => "album",
        EntryKind::Track => "track",
    };
    Ok(Target { item_id, band_id, item_type, crumb })
}

/// Crumb de `collect_item_cb` dans l'attribut `data-crumbs` (JSON : point d'accès → jeton).
fn find_crumb(html: &str) -> Option<String> {
    let raw = bandcamp::extract_attr(html, "data-crumbs")?;
    let crumbs: Value = serde_json::from_str(&raw).ok()?;
    let map = crumbs.as_object()?;
    let found = map
        .get("collect_item_cb")
        .or_else(|| map.iter().find(|(k, _)| k.contains("collect_item_cb") && !k.contains("uncollect")).map(|(_, v)| v));
    found.and_then(Value::as_str).map(str::to_string)
}

/// Champs du formulaire envoyé à `collect_item_cb`.
fn form_fields(t: &Target, fan_id: i64, crumb: &str) -> Vec<(&'static str, String)> {
    vec![
        ("fan_id", fan_id.to_string()),
        ("item_id", t.item_id.to_string()),
        ("item_type", t.item_type.to_string()),
        ("band_id", t.band_id.to_string()),
        ("crumb", crumb.to_string()),
    ]
}

/// Ce que Bandcamp a répondu.
#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Done,
    /// Refus avec un crumb de remplacement : un seul nouvel essai.
    Retry(String),
    /// Autre réponse : début du corps, pour le diagnostic.
    Refused(String),
}

fn interpret(body: &str) -> Reply {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if v.get("ok").and_then(Value::as_bool) == Some(true) {
        return Reply::Done;
    }
    if let Some(c) = v.get("crumb").and_then(Value::as_str) {
        return Reply::Retry(c.to_string());
    }
    Reply::Refused(body.trim().chars().take(200).collect())
}

fn post(fields: &[(&'static str, String)], identity: &str) -> Result<String> {
    let pairs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let resp = bandcamp::call_with_retry(
        || {
            bandcamp::agent()
                .post(COLLECT_URL)
                .set("User-Agent", USER_AGENT)
                .set("Accept", "application/json")
                .set("X-Requested-With", "XMLHttpRequest")
                .set("Origin", "https://bandcamp.com")
                .set("Referer", "https://bandcamp.com/")
                .set("Cookie", &format!("identity={identity}"))
                .send_form(&pairs)
        },
        true,
    )?;
    Ok(resp.into_string()?)
}

/// Ajoute la page `page_url` (album ou morceau) aux souhaits du fan `fan_id`, identifié par le cookie `identity`.
pub fn add_to_wishlist(page_url: &str, identity: &str, fan_id: i64) -> Result<()> {
    let html = bandcamp::fetch_page(page_url, Some(identity))?;
    let target = parse_target(&html, page_url)?;
    let mut crumb = target.crumb.clone();
    for attempt in 0..2 {
        let body = post(&form_fields(&target, fan_id, &crumb), identity)?;
        match interpret(&body) {
            Reply::Done => return Ok(()),
            Reply::Retry(c) if attempt == 0 => crumb = c,
            Reply::Retry(_) => bail!("Bandcamp a refusé la demande deux fois (jeton rejeté)"),
            Reply::Refused(s) => bail!("réponse inattendue de Bandcamp : {s}"),
        }
    }
    bail!("Bandcamp n'a pas confirmé l'ajout")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALBUM: &str = "https://artiste.bandcamp.com/album/mon-album";

    fn page(tralbum: &str, crumbs: &str) -> String {
        format!(r#"<div id="js-crumbs-data" data-crumbs="{crumbs}"></div><script data-tralbum="{tralbum}"></script>"#)
    }

    #[test]
    fn reads_ids_and_crumb() {
        let html = page(
            "{&quot;id&quot;:123,&quot;band_id&quot;:456,&quot;current&quot;:{&quot;id&quot;:123}}",
            "{&quot;collect_item_cb&quot;:&quot;|collect_item_cb|171|abc&quot;,&quot;uncollect_item_cb&quot;:&quot;nope&quot;}",
        );
        let t = parse_target(&html, ALBUM).unwrap();
        assert_eq!(t, Target { item_id: 123, band_id: 456, item_type: "album", crumb: "|collect_item_cb|171|abc".into() });
    }

    #[test]
    fn track_page_and_ids_only_in_current() {
        let html = page(
            "{&quot;current&quot;:{&quot;id&quot;:7,&quot;band_id&quot;:8}}",
            "{&quot;api/x/collect_item_cb&quot;:&quot;tok&quot;,&quot;api/x/uncollect_item_cb&quot;:&quot;no&quot;}",
        );
        let t = parse_target(&html, "https://artiste.bandcamp.com/track/mon-titre").unwrap();
        assert_eq!((t.item_id, t.band_id, t.item_type, t.crumb.as_str()), (7, 8, "track", "tok"));
    }

    #[test]
    fn missing_pieces_are_reported() {
        let ids = "{&quot;id&quot;:1,&quot;band_id&quot;:2}";
        let no_crumb = parse_target(&page(ids, "{}"), ALBUM).unwrap_err();
        assert!(format!("{no_crumb:#}").contains("crumb"));
        let no_ids = parse_target(&page("{}", "{&quot;collect_item_cb&quot;:&quot;t&quot;}"), ALBUM).unwrap_err();
        assert!(format!("{no_ids:#}").contains("identifiant"));
        let custom_domain = parse_target(&page(ids, "{}"), "https://artiste.example.org/album/x").unwrap_err();
        assert!(format!("{custom_domain:#}").contains("bandcamp.com"));
    }

    #[test]
    fn form_has_the_expected_fields() {
        let t = Target { item_id: 1, band_id: 2, item_type: "album", crumb: "c".into() };
        let f = form_fields(&t, 99, "c2");
        let get = |k: &str| f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("fan_id"), Some("99"));
        assert_eq!((get("item_id"), get("band_id"), get("item_type"), get("crumb")), (Some("1"), Some("2"), Some("album"), Some("c2")));
    }

    #[test]
    fn replies_are_interpreted() {
        assert_eq!(interpret(r#"{"ok":true}"#), Reply::Done);
        assert_eq!(interpret(r#"{"error":true,"crumb":"neuf"}"#), Reply::Retry("neuf".into()));
        assert_eq!(interpret(r#"{"ok":false}"#), Reply::Refused(r#"{"ok":false}"#.into()));
        assert_eq!(interpret("<html>oops</html>"), Reply::Refused("<html>oops</html>".into()));
    }
}
