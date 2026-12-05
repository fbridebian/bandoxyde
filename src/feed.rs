//! Flux du compte (onglet « Flux », sous-commande `bandoxyde feed`) : nouvelles sorties des artistes suivis et suggestions, en lecture seule.
//!
//! Point d'accès non documenté, celui du site (`fan_dash_feed_updates` : POST de formulaire avec `fan_id` et `older_than`, un horodatage Unix, et le
//! cookie `identity`). Le format de la réponse n'est pas garanti : l'analyse est tolérante (chaque champ est cherché sous plusieurs
//! noms, une histoire incomprise est comptée dans `FeedPage::skipped` au lieu de faire échouer toute la page) et
//! `bandoxyde feed --raw` montre la réponse brute pour la faire évoluer si le site change.

use crate::account::Account;
use crate::bandcamp::{page_kind, ItemKind};
use crate::fsutil::now_secs;
use crate::playlists::art_url_from_id;
use anyhow::{bail, Context, Result};
use serde_json::Value;

const FEED_URL: &str = "https://bandcamp.com/fan_dash_feed_updates";

/// Noms sous lesquels on cherche chaque champ d'une histoire (le premier présent l'emporte).
const TITLE_KEYS: [&str; 4] = ["item_title", "album_title", "track_title", "title"];
const ARTIST_KEYS: [&str; 3] = ["band_name", "artist_name", "artist"];
const URL_KEYS: [&str; 4] = ["item_url", "tralbum_url", "album_url", "url"];
const ART_URL_KEYS: [&str; 3] = ["item_art_url", "art_url", "image_url"];
const ART_ID_KEYS: [&str; 3] = ["item_art_id", "art_id", "image_id"];
const TYPE_KEYS: [&str; 2] = ["tralbum_type", "item_type"];
const DATE_KEYS: [&str; 3] = ["story_date", "item_date", "date"];
/// Catégorie d'une suggestion (genre, tag…), quand l'histoire la porte elle-même.
const CATEGORY_KEYS: [&str; 7] = ["suggested_in", "suggestion_category", "category", "genre_name", "tag_name", "genre", "tag"];
/// Titre d'une section de suggestions (« dans la catégorie … ») quand les histoires sont regroupées.
const SECTION_TITLE_KEYS: [&str; 5] = ["title", "name", "category", "tag_name", "genre_name"];
/// Types bruts (`story_type`) qui désignent une suggestion sans contenir « sugg » ni « recomm » (« df » : suggestion du flux du site).
const SUGGESTION_TYPES: [&str; 1] = ["df"];
/// Clés qui contiennent la liste des histoires.
const ENTRY_KEYS: [&str; 4] = ["entries", "items", "stories", "tralbums"];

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
    /// Pour une suggestion : la catégorie (genre, tag…) dans laquelle elle est suggérée, si Bandcamp la donne.
    pub category: Option<String>,
    /// Date de l'histoire (secondes Unix), si elle est numérique dans la réponse.
    pub date: Option<i64>,
    /// Type brut donné par Bandcamp (vide s'il manque) : sert à reconnaître les histoires `Other`.
    pub story_type: String,
}

/// Une page du flux.
#[derive(Debug, Default)]
pub struct FeedPage {
    pub stories: Vec<Story>,
    /// Valeur de `older_than` pour demander la page suivante (la plus ancienne date vue), si on la connaît.
    pub older_than: Option<i64>,
    /// Bandcamp a-t-il encore des histoires plus anciennes ?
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

/// Premier texte non vide trouvé sous l'une des clés `keys`.
fn first_str(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.get(k).and_then(Value::as_str)).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Nombre entier sous la clé `key` (nombre JSON ou texte de chiffres).
fn number_at(v: &Value, key: &str) -> Option<i64> {
    match v.get(key)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Liste d'histoires contenue dans `v` (sous l'une des `ENTRY_KEYS`).
fn entries_of(v: &Value) -> Option<&[Value]> {
    ENTRY_KEYS.iter().find_map(|k| v.get(k).and_then(Value::as_array)).map(Vec::as_slice)
}

/// Histoires principales : `stories.entries`, `stories` (tableau) ou une liste à la racine.
fn main_entries(root: &Value) -> &[Value] {
    match root.get("stories") {
        Some(Value::Array(a)) => a.as_slice(),
        Some(s) => entries_of(s).unwrap_or(&[]),
        None => entries_of(root).unwrap_or(&[]),
    }
}

/// Nature d'une histoire d'après son type brut.
fn kind_of(story_type: &str) -> StoryKind {
    let t = story_type.to_lowercase();
    if t.contains("sugg") || t.contains("recomm") || SUGGESTION_TYPES.contains(&t.as_str()) {
        StoryKind::Suggestion
    } else if t == "nr" || t.contains("release") {
        StoryKind::Release
    } else {
        StoryKind::Other
    }
}

/// Ajoute l'histoire `it` à `out`, ou la compte comme ignorée si elle n'a ni titre ni adresse https.
/// `forced` : nature imposée par la section qui la contient ; `category` : catégorie de cette section.
fn push_story(it: &Value, forced: Option<StoryKind>, category: Option<&str>, out: &mut Vec<Story>, skipped: &mut usize) {
    let url = first_str(it, &URL_KEYS).filter(|u| u.starts_with("https://"));
    let (Some(title), Some(url)) = (first_str(it, &TITLE_KEYS), url) else {
        *skipped += 1;
        return;
    };
    let story_type = it.get("story_type").and_then(Value::as_str).unwrap_or_default().to_string();
    let kind = forced.unwrap_or_else(|| kind_of(&story_type));
    let item = match first_str(it, &TYPE_KEYS).map(|t| t.to_lowercase()) {
        Some(t) => {
            if t == "t" || t == "track" {
                ItemKind::Track
            } else {
                ItemKind::Album
            }
        }
        None => page_kind(&url).unwrap_or(ItemKind::Album),
    };
    let art_url = first_str(it, &ART_URL_KEYS)
        .filter(|u| u.starts_with("https://"))
        .or_else(|| ART_ID_KEYS.iter().find_map(|k| it.get(k).and_then(art_url_from_id)));
    let category =
        if kind == StoryKind::Suggestion { category.map(str::to_string).or_else(|| first_str(it, &CATEGORY_KEYS)) } else { None };
    out.push(Story {
        kind,
        title,
        artist: first_str(it, &ARTIST_KEYS).unwrap_or_default(),
        url,
        item,
        art_url,
        category,
        date: DATE_KEYS.iter().find_map(|k| number_at(it, k)),
        story_type,
    });
}

/// Profondeur maximale des sections imbriquées (une section contenant des sections…).
const MAX_SECTION_DEPTH: u8 = 3;

/// Parcourt une section de suggestions : ses éléments sont des histoires, ou des sous-sections qui portent leur propre titre.
fn gather_section(items: &[Value], category: Option<&str>, depth: u8, out: &mut Vec<Story>, skipped: &mut usize) {
    for it in items {
        match entries_of(it) {
            Some(inner) if depth < MAX_SECTION_DEPTH => {
                let title = first_str(it, &SECTION_TITLE_KEYS);
                gather_section(inner, title.as_deref().or(category), depth + 1, out, skipped);
            }
            _ => push_story(it, Some(StoryKind::Suggestion), category, out, skipped),
        }
    }
}

/// Sections de suggestions placées à côté des histoires principales : toute clé de la racine (ou de `stories`) dont le nom
/// contient « sugg » ou « recomm ».
fn gather_suggestion_sections(root: &Value, out: &mut Vec<Story>, skipped: &mut usize) {
    let mut containers = vec![root];
    if let Some(s) = root.get("stories").filter(|s| s.is_object()) {
        containers.push(s);
    }
    for obj in containers.into_iter().filter_map(Value::as_object) {
        for (key, val) in obj {
            let k = key.to_lowercase();
            if !(k.contains("sugg") || k.contains("recomm")) {
                continue;
            }
            match val {
                Value::Array(items) => gather_section(items, None, 0, out, skipped),
                Value::Object(_) => {
                    if let Some(items) = entries_of(val) {
                        gather_section(items, first_str(val, &SECTION_TITLE_KEYS).as_deref(), 1, out, skipped);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Analyse la réponse de `fan_dash_feed_updates`. Une réponse sans histoire lisible donne une page vide, pas une erreur ;
/// une réponse d'erreur du site (`"error"` renseigné) échoue avec un extrait de la réponse.
pub fn parse_feed(raw: &str) -> Result<FeedPage> {
    let root: Value = serde_json::from_str(raw).context("réponse du flux illisible")?;
    let main = main_entries(&root);
    let failed = root.get("error").is_some_and(|e| !matches!(e, Value::Null | Value::Bool(false)));
    if failed && main.is_empty() {
        let excerpt: String = raw.chars().take(200).collect();
        bail!("Bandcamp a refusé la demande du flux : {excerpt}");
    }
    let (mut stories, mut skipped) = (vec![], 0);
    for it in main {
        // Une entrée sans adresse mais qui contient des histoires est une section (son titre est la catégorie).
        let is_section = first_str(it, &URL_KEYS).is_none();
        match entries_of(it).filter(|_| is_section) {
            Some(inner) => gather_section(inner, first_str(it, &SECTION_TITLE_KEYS).as_deref(), 1, &mut stories, &mut skipped),
            None => push_story(it, None, None, &mut stories, &mut skipped),
        }
    }
    gather_suggestion_sections(&root, &mut stories, &mut skipped);
    // Prochaine page : date la plus ancienne annoncée par le site, sinon la plus ancienne vue.
    let nested = root.get("stories").filter(|s| s.is_object());
    let older_than = [Some(&root), nested]
        .into_iter()
        .flatten()
        .find_map(|o| number_at(o, "oldest_story_date"))
        .or_else(|| stories.iter().filter_map(|s| s.date).min());
    let more_available = [Some(&root), nested]
        .into_iter()
        .flatten()
        .find_map(|o| o.get("more_available").and_then(Value::as_bool))
        .unwrap_or(older_than.is_some() && !main.is_empty());
    Ok(FeedPage { stories, older_than, more_available, skipped })
}

/// Noms des clés de la réponse (racine, puis première histoire) : pour dire quoi ajuster sans publier le contenu du compte.
pub fn describe_feed(raw: &str) -> String {
    let Ok(root) = serde_json::from_str::<Value>(raw) else { return "réponse non JSON".to_string() };
    let keys = |v: &Value| v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let first = main_entries(&root).first().map(keys).unwrap_or_default();
    format!("racine : {} · première histoire : {}", keys(&root), if first.is_empty() { "(aucune)".into() } else { first })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Réponses INVENTÉES d'après les noms de champs des autres API de Bandcamp (aucun exemple réel n'a été consulté) :
    // elles vérifient la tolérance de l'analyse, pas la fidélité au site. Voir `bandoxyde feed --raw`.
    const SAMPLE: &str = r#"{
        "ok": true,
        "stories": {
            "oldest_story_date": 1700000000,
            "entries": [
                {"story_type":"nr","item_title":"Lacunae","band_name":"Noah","item_url":"https://noah390.bandcamp.com/album/lacunae",
                 "tralbum_type":"a","item_art_id":123,"story_date":1700000500},
                {"story_type":"suggested","item_title":"Drift","band_name":"Ana","item_url":"https://ana.bandcamp.com/track/drift",
                 "tralbum_type":"t","tag_name":"ambient","story_date":1700000100},
                {"story_type":"np","item_title":"Autre","band_name":"Bob","item_url":"https://bob.bandcamp.com/album/autre"},
                {"story_type":"nr","band_name":"Sans titre"}
            ]
        }
    }"#;

    #[test]
    fn stories_are_classified_and_incomplete_ones_skipped() {
        let p = parse_feed(SAMPLE).unwrap();
        let kinds: Vec<_> = p.stories.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [StoryKind::Release, StoryKind::Suggestion, StoryKind::Other]);
        assert_eq!(p.skipped, 1);
        assert_eq!(p.stories[0].item, ItemKind::Album);
        assert_eq!(p.stories[0].art_url.as_deref(), Some("https://f4.bcbits.com/img/a123_9.jpg"));
        assert_eq!(p.stories[1].item, ItemKind::Track);
        assert_eq!(p.stories[1].category.as_deref(), Some("ambient"));
        assert_eq!(p.stories[0].category, None, "seule une suggestion porte une catégorie");
        assert_eq!(p.stories[2].story_type, "np");
    }

    #[test]
    fn df_stories_are_suggestions() {
        let raw = r#"{"stories":{"entries":[
            {"story_type":"df","item_title":"A","band_name":"X","item_url":"https://x.bandcamp.com/album/a"},
            {"story_type":"DF","item_title":"B","band_name":"Y","item_url":"https://y.bandcamp.com/album/b"}]}}"#;
        let p = parse_feed(raw).unwrap();
        assert!(p.stories.iter().all(|s| s.kind == StoryKind::Suggestion));
        assert_eq!(kind_of("np"), StoryKind::Other, "les autres types inconnus restent « Autre activité »");
    }

    #[test]
    fn next_page_uses_the_announced_oldest_date_or_the_oldest_seen() {
        let p = parse_feed(SAMPLE).unwrap();
        assert_eq!(p.older_than, Some(1_700_000_000));
        assert!(p.more_available);
        let without = SAMPLE.replace(r#""oldest_story_date": 1700000000,"#, "");
        assert_eq!(parse_feed(&without).unwrap().older_than, Some(1_700_000_100));
        let done = SAMPLE.replace(r#""ok": true,"#, r#""ok": true, "more_available": false,"#);
        assert!(!parse_feed(&done).unwrap().more_available);
    }

    #[test]
    fn suggestion_sections_give_their_title_as_category() {
        let raw = r#"{"stories":{"entries":[]},
            "suggested_stories":[{"title":"jazz","entries":[
                {"item_title":"A","band_name":"X","item_url":"https://x.bandcamp.com/album/a"},
                {"item_title":"B","band_name":"Y","item_url":"https://y.bandcamp.com/album/b"}]}]}"#;
        let p = parse_feed(raw).unwrap();
        assert_eq!(p.stories.len(), 2);
        assert!(p.stories.iter().all(|s| s.kind == StoryKind::Suggestion && s.category.as_deref() == Some("jazz")));
    }

    #[test]
    fn a_section_nested_in_the_main_list_is_read_too() {
        let raw = r#"{"entries":[{"story_type":"suggestions","title":"ambient","items":[
            {"item_title":"A","band_name":"X","item_url":"https://x.bandcamp.com/album/a"}]}]}"#;
        let p = parse_feed(raw).unwrap();
        assert_eq!(p.stories.len(), 1);
        assert_eq!((p.stories[0].kind, p.stories[0].category.as_deref()), (StoryKind::Suggestion, Some("ambient")));
    }

    #[test]
    fn foreign_or_missing_addresses_are_refused() {
        let raw = r#"{"stories":{"entries":[{"item_title":"A","item_url":"http://x.bandcamp.com/album/a"},{"item_title":"B"}]}}"#;
        let p = parse_feed(raw).unwrap();
        assert!(p.stories.is_empty());
        assert_eq!(p.skipped, 2);
    }

    #[test]
    fn errors_and_empty_answers() {
        assert!(parse_feed("pas du json").is_err());
        assert!(parse_feed(r#"{"error":"nope"}"#).is_err());
        let empty = parse_feed(r#"{"stories":{"entries":[]}}"#).unwrap();
        assert!(empty.stories.is_empty() && !empty.more_available);
    }

    #[test]
    fn describe_lists_key_names_only() {
        let d = describe_feed(SAMPLE);
        assert!(d.contains("ok") && d.contains("item_title") && !d.contains("Lacunae"));
        assert_eq!(describe_feed("x"), "réponse non JSON");
    }
}
