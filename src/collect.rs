//! Ajout d'un album ou d'un morceau aux souhaits Bandcamp (ou retrait) : les mêmes requêtes que le bouton « wishlist »
//! (cœur) du site : `collect_item_cb` pour ajouter, `uncollect_item_cb` pour retirer.
//!
//! Ce point d'accès n'est pas documenté officiellement (il a été relevé sur le site et chez d'autres outils tiers) :
//! il peut changer sans préavis. Toute réponse inattendue est donc renvoyée telle quelle dans l'erreur, pour pouvoir
//! diagnostiquer. Déroulement : lecture de la page de l'élément **avec la session** (elle porte les identifiants de
//! l'élément et un « crumb », jeton propre à chaque point d'accès), puis `POST https://bandcamp.com/collect_item_cb`
//! (ou `uncollect_item_cb`, avec ses propres champs et son propre crumb).
//! Bandcamp exige le domaine de base, l'en-tête `X-Requested-With` et une origine `bandcamp.com`.
//! Les pages sur un domaine personnalisé d'artiste ne sont pas gérées : le cookie n'y est jamais envoyé.

use crate::bandcamp::{self, ItemKind};
use anyhow::{bail, Context, Result};
use serde_json::Value;

const COLLECT_URL: &str = "https://bandcamp.com/collect_item_cb";
const UNCOLLECT_URL: &str = "https://bandcamp.com/uncollect_item_cb";

/// Ce qu'on demande à Bandcamp : ajouter aux souhaits, ou en retirer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Add,
    Remove,
}

impl Action {
    fn url(self) -> &'static str {
        match self {
            Action::Add => COLLECT_URL,
            Action::Remove => UNCOLLECT_URL,
        }
    }
    /// Nom du point d'accès dans `data-crumbs`.
    fn crumb_key(self) -> &'static str {
        match self {
            Action::Add => "collect_item_cb",
            Action::Remove => "uncollect_item_cb",
        }
    }
}

/// Ce qu'il faut savoir d'une page pour demander son ajout aux souhaits (ou son retrait).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub item_id: i64,
    pub band_id: i64,
    /// `album` ou `track`.
    pub item_type: &'static str,
    pub crumb: String,
}

/// Lit les identifiants de l'élément (`data-tralbum`) et le crumb du point d'accès de `action`
/// (`collect_item_cb` ou `uncollect_item_cb`, dans `data-crumbs`) dans la page.
fn parse_target_for(html: &str, page_url: &str, action: Action) -> Result<Target> {
    let kind = bandcamp::page_kind(page_url)
        .context("seules les pages d'album ou de morceau sur bandcamp.com peuvent être ajoutées aux souhaits")?;
    let data: Value = bandcamp::tralbum_json(html)?;
    // L'identifiant est en général à la racine, parfois seulement dans `current`.
    let pick =
        |key: &str| data.get(key).and_then(Value::as_i64).or_else(|| data.get("current").and_then(|c| c.get(key)).and_then(Value::as_i64));
    let item_id = pick("id").context("identifiant de l'élément introuvable dans la page")?;
    let band_id = pick("band_id").context("identifiant de l'artiste introuvable dans la page")?;
    let crumb = find_crumb(html, action).context("jeton « crumb » introuvable : session expirée, ou page sur un domaine personnalisé ?")?;
    let item_type = if kind == ItemKind::Track { "track" } else { "album" };
    Ok(Target { item_id, band_id, item_type, crumb })
}

/// Crumb du point d'accès de `action` dans l'attribut `data-crumbs` (JSON : point d'accès → jeton).
fn find_crumb(html: &str, action: Action) -> Option<String> {
    let raw = bandcamp::extract_attr(html, "data-crumbs")?;
    let crumbs: Value = serde_json::from_str(&raw).ok()?;
    let map = crumbs.as_object()?;
    let key = action.crumb_key();
    let found = map
        .get(key)
        .or_else(|| map.iter().find(|(k, _)| k.contains(key) && (action == Action::Remove || !k.contains("uncollect"))).map(|(_, v)| v));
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

/// Envoie le formulaire. Comme `Account::request_as`, le cookie ne part que vers bandcamp.com en https, et sans suivre de redirection
/// (l'agent partagé en suivrait, avec le cookie) : une réponse 3xx est une erreur, jamais suivie.
fn post(url: &str, fields: &[(&'static str, String)], identity: &str) -> Result<String> {
    if !bandcamp::is_cookie_target(url) {
        bail!("adresse refusée, le cookie n'est envoyé qu'à bandcamp.com en https : {url}");
    }
    let pairs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let resp = bandcamp::call_with_retry(
        || {
            let req = bandcamp::with_session(bandcamp::agent_noredir().post(url), Some(identity)).set("Accept", "application/json");
            bandcamp::with_site_form(req).send_form(&pairs)
        },
        true,
    )?;
    if (300..400).contains(&resp.status()) {
        bail!("redirection inattendue (HTTP {}) sur la demande à Bandcamp", resp.status());
    }
    Ok(resp.into_string()?)
}

/// Nombre d'envois d'une demande : le premier, puis un seul nouvel essai avec le jeton (`crumb`) que Bandcamp renvoie quand il rejette le premier.
const MAX_SUBMIT_ATTEMPTS: usize = 2;

/// Envoie la demande de `action` pour la page `page_url` (le crumb est relu dans la page, avec la session).
fn submit(action: Action, page_url: &str, identity: &str, fan_id: i64) -> Result<()> {
    let html = bandcamp::fetch_page(page_url, Some(identity))?;
    let target = parse_target_for(&html, page_url, action)?;
    let mut crumb = target.crumb.clone();
    for attempt in 1..=MAX_SUBMIT_ATTEMPTS {
        let body = post(action.url(), &form_fields(&target, fan_id, &crumb), identity)?;
        match interpret(&body) {
            Reply::Done => return Ok(()),
            Reply::Retry(c) if attempt < MAX_SUBMIT_ATTEMPTS => crumb = c,
            Reply::Retry(_) => bail!("Bandcamp a refusé la demande malgré un nouveau jeton"),
            Reply::Refused(s) => bail!("réponse inattendue de Bandcamp : {s}"),
        }
    }
    bail!("Bandcamp n'a pas confirmé la demande")
}

/// Ajoute la page `page_url` (album ou morceau) aux souhaits du fan `fan_id`, identifié par le cookie `identity`.
pub fn add_to_wishlist(page_url: &str, identity: &str, fan_id: i64) -> Result<()> {
    submit(Action::Add, page_url, identity, fan_id)
}

/// Retire la page `page_url` (album ou morceau) des souhaits du fan `fan_id`.
pub fn remove_from_wishlist(page_url: &str, identity: &str, fan_id: i64) -> Result<()> {
    submit(Action::Remove, page_url, identity, fan_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALBUM: &str = "https://artiste.bandcamp.com/album/mon-album";

    fn page(tralbum: &str, crumbs: &str) -> String {
        format!(r#"<div id="js-crumbs-data" data-crumbs="{crumbs}"></div><script data-tralbum="{tralbum}"></script>"#)
    }

    #[test]
    fn lit_les_identifiants_et_le_crumb() {
        let html = page(
            "{&quot;id&quot;:123,&quot;band_id&quot;:456,&quot;current&quot;:{&quot;id&quot;:123}}",
            "{&quot;collect_item_cb&quot;:&quot;|collect_item_cb|171|abc&quot;,&quot;uncollect_item_cb&quot;:&quot;nope&quot;}",
        );
        let t = parse_target_for(&html, ALBUM, Action::Add).unwrap();
        assert_eq!(t, Target { item_id: 123, band_id: 456, item_type: "album", crumb: "|collect_item_cb|171|abc".into() });
    }

    #[test]
    fn retrait_utilise_le_crumb_de_uncollect() {
        let html = page(
            "{&quot;id&quot;:123,&quot;band_id&quot;:456}",
            "{&quot;collect_item_cb&quot;:&quot;ajout&quot;,&quot;uncollect_item_cb&quot;:&quot;retrait&quot;}",
        );
        assert_eq!(parse_target_for(&html, ALBUM, Action::Remove).unwrap().crumb, "retrait");
        assert_eq!(parse_target_for(&html, ALBUM, Action::Add).unwrap().crumb, "ajout");
        let only_add = page("{&quot;id&quot;:1,&quot;band_id&quot;:2}", "{&quot;collect_item_cb&quot;:&quot;ajout&quot;}");
        assert!(parse_target_for(&only_add, ALBUM, Action::Remove).is_err());
    }

    #[test]
    fn page_de_morceau_et_identifiants_seulement_dans_current() {
        let html = page(
            "{&quot;current&quot;:{&quot;id&quot;:7,&quot;band_id&quot;:8}}",
            "{&quot;api/x/collect_item_cb&quot;:&quot;tok&quot;,&quot;api/x/uncollect_item_cb&quot;:&quot;no&quot;}",
        );
        let t = parse_target_for(&html, "https://artiste.bandcamp.com/track/mon-titre", Action::Add).unwrap();
        assert_eq!((t.item_id, t.band_id, t.item_type, t.crumb.as_str()), (7, 8, "track", "tok"));
    }

    #[test]
    fn elements_manquants_signales() {
        let ids = "{&quot;id&quot;:1,&quot;band_id&quot;:2}";
        let no_crumb = parse_target_for(&page(ids, "{}"), ALBUM, Action::Add).unwrap_err();
        assert!(format!("{no_crumb:#}").contains("crumb"));
        let no_ids = parse_target_for(&page("{}", "{&quot;collect_item_cb&quot;:&quot;t&quot;}"), ALBUM, Action::Add).unwrap_err();
        assert!(format!("{no_ids:#}").contains("identifiant"));
        let custom_domain = parse_target_for(&page(ids, "{}"), "https://artiste.example.org/album/x", Action::Add).unwrap_err();
        assert!(format!("{custom_domain:#}").contains("bandcamp.com"));
    }

    #[test]
    fn formulaire_a_les_champs_attendus() {
        let t = Target { item_id: 1, band_id: 2, item_type: "album", crumb: "c".into() };
        let f = form_fields(&t, 99, "c2");
        let get = |k: &str| f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("fan_id"), Some("99"));
        assert_eq!((get("item_id"), get("band_id"), get("item_type"), get("crumb")), (Some("1"), Some("2"), Some("album"), Some("c2")));
    }

    #[test]
    fn reponses_interpretees() {
        assert_eq!(interpret(r#"{"ok":true}"#), Reply::Done);
        assert_eq!(interpret(r#"{"error":true,"crumb":"neuf"}"#), Reply::Retry("neuf".into()));
        assert_eq!(interpret(r#"{"ok":false}"#), Reply::Refused(r#"{"ok":false}"#.into()));
        assert_eq!(interpret("<html>oops</html>"), Reply::Refused("<html>oops</html>".into()));
    }
}
