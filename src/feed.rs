//! Flux du compte (onglet « Flux », sous-commande `bandoxyde feed`) : nouvelles sorties des artistes suivis et suggestions, en lecture seule.
//!
//! Point d'accès non documenté, celui du site (`fan_dash_feed_updates` : POST de formulaire avec `fan_id` et `older_than`, un horodatage Unix, et le
//! cookie `identity`). L'analyse ne lit que les champs vus dans une réponse réelle (`tests/fixtures/feed_suggestions.json`, extrait de
//! `bandoxyde feed --raw`) : une histoire qui n'a pas ces champs est comptée dans `FeedPage::skipped` au lieu de faire échouer toute la page, et
//! `bandoxyde feed --raw` montre la réponse brute pour faire évoluer l'analyse si le site change. Seul le type `nr` (nouvelle sortie) n'a jamais
//! été vu dans une réponse réelle : il vient des tests écrits à la main.

use crate::account::Account;
use crate::bandcamp::{json_of, page_kind, ItemKind};
use crate::fsutil::now_secs;
use anyhow::{bail, Result};
use serde_json::Value;

const FEED_URL: &str = "https://bandcamp.com/fan_dash_feed_updates";

/// Type brut (`story_type`) d'une suggestion du flux du site : seul type vu dans les réponses réelles.
const SUGGESTION_TYPE: &str = "df";
/// Type brut d'une nouvelle sortie d'un artiste suivi. NON VÉRIFIÉ : aucune réponse réelle n'en contenait.
const RELEASE_TYPE: &str = "nr";

/// Nature d'une histoire du flux.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoryKind {
    /// Nouvelle sortie d'un artiste ou d'un label suivi.
    Release,
    /// Suggestion (« suggéré dans la catégorie … »).
    Suggestion,
    /// Autre activité du flux, affichée telle quelle (type : `Story::story_type`).
    Other,
}

/// Une histoire du flux : un album ou un morceau, avec ce qui explique sa présence.
#[derive(Debug, Clone)]
pub struct Story {
    pub kind: StoryKind,
    pub title: String,
    pub artist: String,
    /// Page Bandcamp de l'album ou du morceau (https, à donner à `bandcamp::fetch_album_auth`).
    pub url: String,
    /// Album ou morceau.
    pub item: ItemKind,
    pub art_url: Option<String>,
    /// Pour une suggestion : la catégorie dans laquelle elle est suggérée (le tag, sinon le genre de `discover_spec`), si Bandcamp la donne.
    pub category: Option<String>,
    /// Type brut donné par Bandcamp (vide s'il manque) : sert à reconnaître les histoires `Other`.
    pub story_type: String,
}

/// Une page du flux.
#[derive(Debug, Default)]
pub struct FeedPage {
    pub stories: Vec<Story>,
    /// Valeur de `older_than` pour demander la page suivante (`oldest_story_date` de la réponse), si on la connaît.
    pub older_than: Option<i64>,
    /// Y a-t-il probablement des histoires plus anciennes ? La réponse ne le dit pas : on le déduit d'une page non vide avec `older_than`.
    pub more_available: bool,
    /// Entrées de la réponse qu'on n'a pas su lire (sans titre ni adresse) : un nombre élevé signale un format changé.
    pub skipped: usize,
}

impl Account {
    /// Une page du flux. `older_than` = `FeedPage::older_than` de la page précédente (`None` : les plus récentes).
    /// Renvoie aussi le texte brut de la réponse (diagnostic).
    pub fn feed(&self, fan_id: i64, older_than: Option<i64>) -> Result<(FeedPage, String)> {
        let older = older_than.unwrap_or_else(|| i64::try_from(now_secs()).unwrap_or(i64::MAX));
        // Point d'accès à l'ancienne (hors `/api/`) : formulaire, pas JSON (un corps JSON y donne « HTTP 400 : oops »).
        let body = format!("fan_id={fan_id}&older_than={older}");
        let raw = self.request_as("POST", FEED_URL, Some(body), "application/x-www-form-urlencoded")?;
        let page = parse_feed(&raw)?;
        Ok((page, raw))
    }
}

/// Texte non vide (sans espaces autour) sous la clé `key`.
fn str_at(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Histoires de la réponse : `stories.entries`.
fn entries_of(root: &Value) -> &[Value] {
    root.get("stories").and_then(|s| s.get("entries")).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// Nature d'une histoire d'après son type brut.
fn kind_of(story_type: &str) -> StoryKind {
    match story_type {
        SUGGESTION_TYPE => StoryKind::Suggestion,
        RELEASE_TYPE => StoryKind::Release,
        _ => StoryKind::Other,
    }
}

/// Catégorie d'une suggestion : le tag de la rubrique de découverte (« drone ») ou, sans tag, son genre (« punk »), d'après `discover_spec`.
fn category_of(it: &Value) -> Option<String> {
    let spec = it.get("discover_spec")?;
    str_at(spec, "tag_pretty_name").or_else(|| str_at(spec, "genre_norm_name"))
}

/// L'histoire que décrit `it`, ou `None` s'il lui manque le titre ou une adresse https.
fn story_of(it: &Value) -> Option<Story> {
    let url = str_at(it, "item_url").filter(|u| u.starts_with("https://"))?;
    let title = str_at(it, "item_title")?;
    let story_type = str_at(it, "story_type").unwrap_or_default();
    let kind = kind_of(&story_type);
    let item = match str_at(it, "tralbum_type").as_deref() {
        Some("t") => ItemKind::Track,
        Some(_) => ItemKind::Album,
        None => page_kind(&url).unwrap_or(ItemKind::Album),
    };
    Some(Story {
        kind,
        title,
        artist: str_at(it, "band_name").unwrap_or_default(),
        url,
        item,
        art_url: str_at(it, "item_art_url").filter(|u| u.starts_with("https://")),
        category: if kind == StoryKind::Suggestion { category_of(it) } else { None },
        story_type,
    })
}

/// Analyse la réponse de `fan_dash_feed_updates`. Une réponse sans histoire lisible donne une page vide, pas une erreur ;
/// une réponse d'erreur du site (`"error"` renseigné) échoue avec un extrait de la réponse.
pub fn parse_feed(raw: &str) -> Result<FeedPage> {
    let root: Value = json_of(raw, "du flux")?;
    let entries = entries_of(&root);
    let failed = root.get("error").is_some_and(|e| !matches!(e, Value::Null | Value::Bool(false)));
    if failed && entries.is_empty() {
        let excerpt: String = raw.chars().take(200).collect();
        bail!("Bandcamp a refusé la demande du flux : {excerpt}");
    }
    let stories: Vec<Story> = entries.iter().filter_map(story_of).collect();
    let skipped = entries.len() - stories.len();
    // Prochaine page : la date de la plus ancienne histoire, annoncée par le site.
    let older_than = root.get("stories").and_then(|s| s.get("oldest_story_date")).and_then(Value::as_i64);
    let more_available = older_than.is_some() && !entries.is_empty();
    Ok(FeedPage { stories, older_than, more_available, skipped })
}

/// Noms des clés de la réponse (racine, puis première histoire) : pour dire quoi ajuster sans publier le contenu du compte.
pub fn describe_feed(raw: &str) -> String {
    let Ok(root) = serde_json::from_str::<Value>(raw) else { return "réponse non JSON".to_string() };
    let keys = |v: &Value| v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let first = entries_of(&root).first().map(keys).unwrap_or_default();
    format!("racine : {} · première histoire : {}", keys(&root), if first.is_empty() { "(aucune)".into() } else { first })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Extrait d'une réponse RÉELLE (`bandoxyde feed --raw`, 6 décembre 2026) : trois histoires gardées telles quelles ; `story_collectors`,
    // `band_info`, `track_list` (adresses de flux à jeton), `query_times` et `item_lookup` sont retirés (pseudos d'autres fans, artistes suivis).
    // Toutes les histoires de ce relevé sont de type `df` : les cas `nr`, morceau et erreur ci-dessous sont écrits à la main.
    const REEL: &str = include_str!("../tests/fixtures/feed_suggestions.json");

    #[test]
    fn reponse_reelle_lue_en_suggestions_avec_leur_categorie() {
        let p = parse_feed(REEL).unwrap();
        assert_eq!(p.skipped, 0);
        assert!(p.stories.iter().all(|s| s.kind == StoryKind::Suggestion && s.story_type == "df" && s.item == ItemKind::Album));
        let s = &p.stories[0];
        assert_eq!((s.title.as_str(), s.artist.as_str()), ("The Last Nail", "Disfear"));
        assert_eq!(s.url, "https://disfear.bandcamp.com/album/the-last-nail");
        assert_eq!(s.art_url.as_deref(), Some("https://f4.bcbits.com/img/a0463397397_9.jpg"));
        let categories: Vec<_> = p.stories.iter().map(|s| s.category.as_deref()).collect();
        assert_eq!(categories, [Some("punk"), Some("drone"), Some("indie")], "le tag l'emporte sur le genre");
    }

    #[test]
    fn page_suivante_vient_de_la_plus_ancienne_date_annoncee() {
        let p = parse_feed(REEL).unwrap();
        assert_eq!(p.older_than, Some(1_796_589_541));
        assert!(p.more_available);
        let sans_date = REEL.replace("\"oldest_story_date\"", "\"autre_cle\"");
        let p = parse_feed(&sans_date).unwrap();
        assert_eq!((p.older_than, p.more_available), (None, false), "sans date annoncée, pas de page suivante");
    }

    #[test]
    fn description_ne_liste_que_les_noms_de_cles() {
        let d = describe_feed(REEL);
        assert!(d.contains("stories") && d.contains("item_title") && d.contains("discover_spec"));
        assert!(!d.contains("The Last Nail") && !d.contains("Disfear"));
        assert_eq!(describe_feed("x"), "réponse non JSON");
    }

    // Écrite à la main : le relevé réel ne contient aucune nouvelle sortie (`nr`) ni morceau.
    #[test]
    fn nouvelle_sortie_morceau_et_autre_activite_classes() {
        let raw = r#"{"stories":{"oldest_story_date":1700000000,"entries":[
            {"story_type":"nr","item_title":"Lacunae","band_name":"Noah","item_url":"https://noah390.bandcamp.com/album/lacunae","tralbum_type":"a"},
            {"story_type":"df","item_title":"Drift","band_name":"Ana","item_url":"https://ana.bandcamp.com/track/drift","tralbum_type":"t"},
            {"story_type":"np","item_title":"Autre","band_name":"Bob","item_url":"https://bob.bandcamp.com/album/autre"}]}}"#;
        let p = parse_feed(raw).unwrap();
        let kinds: Vec<_> = p.stories.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [StoryKind::Release, StoryKind::Suggestion, StoryKind::Other]);
        assert_eq!(p.stories[1].item, ItemKind::Track);
        assert_eq!(p.stories[2].item, ItemKind::Album, "sans `tralbum_type`, le genre vient de l'adresse");
        assert_eq!(p.stories[2].story_type, "np");
        assert_eq!(p.stories[0].category, None, "seule une suggestion porte une catégorie");
        assert_eq!(p.stories[1].category, None, "sans `discover_spec`, pas de catégorie");
    }

    #[test]
    fn adresses_etrangeres_titres_absents_et_sections_comptes_comme_ignores() {
        let raw = r#"{"stories":{"entries":[
            {"item_title":"A","item_url":"http://x.bandcamp.com/album/a"},
            {"item_title":"B"},
            {"story_type":"nr","band_name":"Sans titre","item_url":"https://x.bandcamp.com/album/c"},
            {"title":"jazz","entries":[{"item_title":"D","item_url":"https://x.bandcamp.com/album/d"}]}]}}"#;
        let p = parse_feed(raw).unwrap();
        assert!(p.stories.is_empty());
        assert_eq!(p.skipped, 4);
    }

    #[test]
    fn erreurs_et_reponses_vides() {
        assert!(parse_feed("pas du json").is_err());
        assert!(parse_feed(r#"{"error":"nope"}"#).is_err());
        let vide = parse_feed(r#"{"stories":{"entries":[]}}"#).unwrap();
        assert!(vide.stories.is_empty() && !vide.more_available);
    }
}
