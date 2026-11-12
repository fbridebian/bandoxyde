//! Accès au compte Bandcamp (collection, liste de souhaits) via le cookie `identity`.
//!
//! Ces points d'accès ne sont pas documentés officiellement : ils peuvent changer.
//! Toutes les erreurs incluent le code HTTP et un extrait de la réponse pour faciliter le diagnostic.
//! Le cookie n'est jamais affiché.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";
const SUMMARY_URL: &str = "https://bandcamp.com/api/fan/2/collection_summary";
const COLLECTION_URL: &str = "https://bandcamp.com/api/fancollection/1/collection_items";
const WISHLIST_URL: &str = "https://bandcamp.com/api/fancollection/1/wishlist_items";
const PLAYLISTS_URL: &str = "https://bandcamp.com/api/fan_collection/1/playlists";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Collection,
    Wishlist,
}

#[derive(Debug, Clone)]
pub struct Fan {
    pub id: i64,
    pub username: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub title: String,
    pub artist: String,
    /// Lien de la page de l'album ou du morceau (à donner à `bandcamp::fetch_tracks`).
    pub url: Option<String>,
    /// "a" = album, "t" = morceau.
    pub kind: String,
    /// Pochette (URL fournie par Bandcamp, ou reconstruite à partir de l'identifiant).
    pub art_url: Option<String>,
}

#[derive(Debug, Default)]
pub struct Page {
    pub items: Vec<Item>,
    pub last_token: Option<String>,
    pub more_available: bool,
}

pub struct Account {
    identity: String,
}

/// Playlist du compte (créée sur bandcamp.com, éventuellement privée).
#[derive(Debug, Clone)]
pub struct FanPlaylist {
    pub id: i64,
    pub title: String,
    /// Page de la playlist (à donner à `bandcamp::fetch_fan_playlist`).
    pub url: String,
    pub description: String,
    pub image_url: Option<String>,
    pub is_private: bool,
    pub num_tracks: u32,
    pub duration_secs: f64,
}

#[derive(Deserialize)]
struct RawSummary {
    fan_id: Option<i64>,
    collection_summary: Option<RawSummaryInner>,
}

#[derive(Deserialize)]
struct RawSummaryInner {
    fan_id: Option<i64>,
    username: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
struct RawPage {
    #[serde(default)]
    items: Vec<RawItem>,
    last_token: Option<String>,
    #[serde(default)]
    more_available: bool,
}

#[derive(Deserialize)]
struct RawItem {
    item_title: Option<String>,
    album_title: Option<String>,
    band_name: Option<String>,
    item_url: Option<String>,
    tralbum_type: Option<String>,
    item_type: Option<String>,
    item_art_url: Option<String>,
    item_art_id: Option<serde_json::Value>,
}

fn snippet(s: &str) -> String {
    let t: String = s.chars().take(300).collect();
    t.replace('\n', " ")
}

impl Account {
    pub fn new(identity: &str) -> Self {
        Self { identity: identity.to_string() }
    }

    fn request(&self, method: &str, url: &str, body: Option<String>) -> Result<String> {
        let req = ureq::request(method, url)
            .set("User-Agent", USER_AGENT)
            .set("Accept", "application/json")
            .set("Cookie", &format!("identity={}", self.identity));
        let res = match body {
            Some(b) => req.set("Content-Type", "application/json").send_string(&b),
            None => req.call(),
        };
        match res {
            Ok(r) => Ok(r.into_string()?),
            Err(ureq::Error::Status(code, r)) => {
                let body = r.into_string().unwrap_or_default();
                bail!("HTTP {code} sur {url} : {}", snippet(&body))
            }
            Err(e) => Err(anyhow!(e)).context("requête échouée"),
        }
    }

    /// Identité du compte connecté. Échoue si le cookie est invalide ou expiré.
    pub fn fan(&self) -> Result<(Fan, String)> {
        let raw = self.request("GET", SUMMARY_URL, None)?;
        let fan = parse_fan(&raw)?;
        Ok((fan, raw))
    }

    /// Une page de la collection ou de la liste de souhaits.
    /// `token` = `last_token` de la page précédente (None pour la première).
    pub fn items(&self, kind: ListKind, fan_id: i64, token: Option<&str>, count: u32) -> Result<(Page, String)> {
        let url = match kind {
            ListKind::Collection => COLLECTION_URL,
            ListKind::Wishlist => WISHLIST_URL,
        };
        let token = match token {
            Some(t) => t.to_string(),
            None => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
                format!("{now}::a::")
            }
        };
        let body = serde_json::json!({
            "fan_id": fan_id,
            "older_than_token": token,
            "count": count,
        })
        .to_string();
        let raw = self.request("POST", url, Some(body))?;
        let page = parse_page(&raw)?;
        Ok((page, raw))
    }

    /// Toutes les playlists du compte (créées sur bandcamp.com), paginées.
    pub fn playlists(&self, fan_id: i64) -> Result<Vec<FanPlaylist>> {
        let mut out = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..100 {
            let mut body = serde_json::json!({ "page_fan_id": fan_id, "page_size": 20, "query": "" });
            if let Some(c) = &cursor {
                body["next_cursor"] = serde_json::Value::String(c.clone());
            }
            let raw = self.request("POST", PLAYLISTS_URL, Some(body.to_string()))?;
            let (items, next) = parse_fan_playlists(&raw)?;
            let empty = items.is_empty();
            out.extend(items);
            cursor = next.filter(|_| !empty);
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }
}

pub fn parse_fan(raw: &str) -> Result<Fan> {
    let s: RawSummary = serde_json::from_str(raw).context("réponse collection_summary illisible")?;
    let inner = s.collection_summary;
    let id = s
        .fan_id
        .or_else(|| inner.as_ref().and_then(|i| i.fan_id))
        .ok_or_else(|| anyhow!("fan_id absent de la réponse (cookie invalide ou format changé ?)"))?;
    Ok(Fan {
        id,
        username: inner.as_ref().and_then(|i| i.username.clone()).unwrap_or_default(),
        url: inner.as_ref().and_then(|i| i.url.clone()).unwrap_or_default(),
    })
}

pub fn parse_page(raw: &str) -> Result<Page> {
    let p: RawPage = serde_json::from_str(raw).context("réponse de liste illisible")?;
    let items = p
        .items
        .into_iter()
        .map(|i| Item {
            title: i.item_title.or(i.album_title).unwrap_or_else(|| "(sans titre)".into()),
            artist: i.band_name.unwrap_or_default(),
            url: i.item_url,
            kind: i.tralbum_type.or(i.item_type).unwrap_or_default(),
            art_url: i.item_art_url.filter(|u| u.starts_with("https://")).or_else(|| {
                let id = match i.item_art_id? {
                    serde_json::Value::Number(n) => n.to_string(),
                    serde_json::Value::String(s) if s.chars().all(|c| c.is_ascii_digit()) => s,
                    _ => return None,
                };
                Some(format!("https://f4.bcbits.com/img/a{id}_9.jpg"))
            }),
        })
        .collect();
    Ok(Page { items, last_token: p.last_token, more_available: p.more_available })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFanPlaylists {
    #[serde(default)]
    items: Vec<RawFanPlaylist>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFanPlaylist {
    item_id: Option<i64>,
    item_url: Option<String>,
    title: Option<String>,
    description: Option<String>,
    image_id: Option<serde_json::Value>,
    is_private: Option<bool>,
    tracks_summary: Option<RawTracksSummary>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTracksSummary {
    total_count: Option<u32>,
    total_duration: Option<f64>,
}

/// Liste des playlists d'une réponse (et curseur de suite éventuel).
fn parse_fan_playlists(raw: &str) -> Result<(Vec<FanPlaylist>, Option<String>)> {
    let p: RawFanPlaylists = serde_json::from_str(raw).context("réponse playlists illisible")?;
    let items = p
        .items
        .into_iter()
        .map(|i| FanPlaylist {
            id: i.item_id.unwrap_or(0),
            title: i.title.clone().unwrap_or_else(|| "(sans titre)".into()),
            url: i.item_url.clone().unwrap_or_default(),
            description: i.description.clone().unwrap_or_default(),
            image_url: i.image_id.as_ref().and_then(|v| v.as_i64()).map(|id| format!("https://f4.bcbits.com/img/{id}_9.jpg")),
            is_private: i.is_private.unwrap_or(true),
            num_tracks: i.tracks_summary.as_ref().and_then(|s| s.total_count).unwrap_or(0),
            duration_secs: i.tracks_summary.as_ref().and_then(|s| s.total_duration).unwrap_or(0.0),
        })
        .collect();
    Ok((items, p.next_cursor.filter(|c| !c.is_empty())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fan_from_summary() {
        let f = parse_fan(r#"{"fan_id":42,"collection_summary":{"fan_id":42,"username":"bob","url":"https://bandcamp.com/bob"}}"#).unwrap();
        assert_eq!((f.id, f.username.as_str()), (42, "bob"));
        assert!(parse_fan(r#"{"error":true}"#).is_err());
    }

    #[test]
    fn art_url_variants() {
        let p = parse_page(r#"{"items":[{"item_art_id":123},{"item_art_id":"456"},{"item_art_url":"https://f4.bcbits.com/img/a9_9.jpg","item_art_id":1},{"item_art_id":"x/../y"}]}"#).unwrap();
        let u: Vec<_> = p.items.iter().map(|i| i.art_url.clone()).collect();
        assert_eq!(u[0].as_deref(), Some("https://f4.bcbits.com/img/a123_9.jpg"));
        assert_eq!(u[1].as_deref(), Some("https://f4.bcbits.com/img/a456_9.jpg"));
        assert_eq!(u[2].as_deref(), Some("https://f4.bcbits.com/img/a9_9.jpg"));
        assert_eq!(u[3], None);
    }

    #[test]
    fn page_parsing_is_lenient() {
        let p = parse_page(
            r#"{"items":[{"item_title":"Lacunae","band_name":"Noah","item_url":"https://noah390.bandcamp.com/album/lacunae","tralbum_type":"a","extra":1},
                          {"album_title":"Autre","tralbum_type":"t"}],"last_token":"1:2:a::","more_available":true}"#,
        )
        .unwrap();
        assert_eq!(p.items.len(), 2);
        assert_eq!(p.items[0].url.as_deref(), Some("https://noah390.bandcamp.com/album/lacunae"));
        assert_eq!(p.items[1].title, "Autre");
        assert_eq!(p.items[1].art_url, None);
        assert!(p.more_available);
        assert_eq!(p.last_token.as_deref(), Some("1:2:a::"));
    }

    #[test]
    fn fan_playlists_parsing() {
        let raw = r#"{"items":[{"attribution":{"accountType":"fan","name":"bob","imageId":null,"url":"https://bandcamp.com/bob"},"creatorId":42,"description":null,"imageId":555,"isFeatured":null,"isPrivate":true,"itemId":777,"itemUrl":"https://bandcamp.com/bob/playlist/x?id=777","modDate":"2025","title":"Écoute du soir","tracksSummary":{"totalCount":12,"totalDuration":3600.0}}],"nextCursor":"c1","totalCount":2}"#;
        let (items, next) = parse_fan_playlists(raw).unwrap();
        assert_eq!(next.as_deref(), Some("c1"));
        assert_eq!(items.len(), 1);
        let p = &items[0];
        assert_eq!((p.id, p.num_tracks, p.is_private), (777, 12, true));
        assert_eq!(p.title, "Écoute du soir");
        assert_eq!(p.url, "https://bandcamp.com/bob/playlist/x?id=777");
        assert_eq!(p.image_url.as_deref(), Some("https://f4.bcbits.com/img/555_9.jpg"));

        let (items, next) = parse_fan_playlists(r#"{"items":[],"nextCursor":null,"totalCount":0}"#).unwrap();
        assert!(items.is_empty() && next.is_none());
    }
}
