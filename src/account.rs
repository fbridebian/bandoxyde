//! Accès au compte Bandcamp (collection, liste de souhaits) via le cookie `identity`.
//!
//! Ces points d'accès ne sont pas documentés officiellement : ils peuvent changer.
//! Toutes les erreurs incluent le code HTTP et un extrait de la réponse pour faciliter le diagnostic.
//! Le cookie n'est jamais affiché.

use crate::bandcamp::{json_of, ItemKind};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

const SUMMARY_URL: &str = "https://bandcamp.com/api/fan/2/collection_summary";
const COLLECTION_URL: &str = "https://bandcamp.com/api/fancollection/1/collection_items";
const WISHLIST_URL: &str = "https://bandcamp.com/api/fancollection/1/wishlist_items";

/// Liste du compte : la collection (achats) ou la liste de souhaits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Collection,
    Wishlist,
}

/// Identité du fan connecté : identifiant, nom d'utilisateur et adresse de son profil.
#[derive(Debug, Clone)]
pub struct Fan {
    pub id: i64,
    pub username: String,
    pub url: String,
}

/// Élément d'une liste du compte (album ou morceau de la collection ou des souhaits).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub title: String,
    pub artist: String,
    /// Lien de la page de l'album ou du morceau (à donner à `bandcamp::fetch_album_auth`).
    pub url: Option<String>,
    /// Album ou morceau. Sur disque (cache) et dans l'API c'est un texte : `"t"` = morceau, tout le reste = album.
    #[serde(with = "kind_text")]
    pub kind: ItemKind,
    /// Pochette (URL fournie par Bandcamp, ou reconstruite à partir de l'identifiant).
    pub art_url: Option<String>,
}

/// Le cache disque garde le genre d'un élément de liste sous forme de texte (`"a"` / `"t"`). Les anciens caches, qui gardent le texte brut
/// de l'API, restent lisibles : tout ce qui n'est pas `"t"` est un album.
mod kind_text {
    use crate::bandcamp::ItemKind;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(kind: &ItemKind, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_char(kind.code())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ItemKind, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(ItemKind::from_list_type(&text))
    }
}

/// Une page d'une liste du compte ; `last_token` sert à demander la suivante tant que `more_available` est vrai.
#[derive(Debug, Default)]
pub struct Page {
    pub items: Vec<Item>,
    pub last_token: Option<String>,
    pub more_available: bool,
}

/// Session Bandcamp authentifiée par le cookie `identity` : toutes les requêtes du compte passent par elle.
pub struct Account {
    identity: String,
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

/// Le cookie ne part que vers bandcamp.com (ou un sous-domaine) en https.
fn cookie_target_ok(url: &str) -> bool {
    crate::bandcamp::is_cookie_target(url)
}

/// 307/308 conservent la méthode et le corps ; un GET reste un GET ; toute autre redirection est refusée.
fn redirect_keeps_semantics(status: u16, method: &str) -> bool {
    matches!(status, 307 | 308) || method == "GET"
}

impl Account {
    /// Client pour le cookie `identity` donné (aucune requête n'est faite ici).
    pub fn new(identity: &str) -> Self {
        Self { identity: identity.to_string() }
    }

    /// Cookie `identity` de ce compte.
    pub(crate) fn identity(&self) -> &str {
        &self.identity
    }

    /// Requête authentifiée (`method`, `url`, corps JSON facultatif) vers bandcamp.com ; renvoie le corps de la réponse.
    /// Les redirections sont suivies à la main (`MAX_REDIRECTS` au plus, voir `bandcamp/http.rs`) et le cookie ne part que vers bandcamp.com en https.
    pub(crate) fn request(&self, method: &str, url: &str, body: Option<String>) -> Result<String> {
        self.request_as(method, url, body, "application/json")
    }

    /// Comme `request`, avec le type du corps : `application/json` ou `application/x-www-form-urlencoded`. Les anciens points d'accès
    /// du site (hors `/api/`) attendent un formulaire, envoyé comme le fait le navigateur (`X-Requested-With`, `Origin`, `Referer`).
    pub(crate) fn request_as(&self, method: &str, url: &str, body: Option<String>, content_type: &str) -> Result<String> {
        use crate::bandcamp::{agent_noredir, call_with_retry, join_location, with_session, with_site_form, MAX_REDIRECTS};
        let form = content_type.starts_with("application/x-www-form-urlencoded");
        let mut current = url.to_string();
        let method = method.to_string();
        for _ in 0..=MAX_REDIRECTS {
            // Le cookie ne part jamais ailleurs que vers bandcamp.com en https : ni au premier appel,
            // ni après une redirection (suivie à la main, une destination étrangère est refusée).
            if !cookie_target_ok(&current) {
                bail!("adresse refusée, le cookie n'est envoyé qu'à bandcamp.com en https : {current}");
            }
            // Même limiteur de débit et même reprise sur 429/503 que les autres appels bandcamp.com.
            let resp = call_with_retry(
                || {
                    let req = with_session(agent_noredir().request(&method, &current), Some(&self.identity));
                    let mut req = req.set("Accept", "application/json");
                    if form {
                        req = with_site_form(req);
                    }
                    match &body {
                        Some(b) => req.set("Content-Type", content_type).send_string(b),
                        None => req.call(),
                    }
                },
                true,
            )?;
            let status = resp.status();
            if (300..400).contains(&status) {
                let loc = resp.header("Location").context("redirection sans destination")?.to_string();
                current = join_location(&current, &loc);
                // 307/308 conservent la méthode et le corps ; un GET reste un GET ; le reste est inattendu.
                if !redirect_keeps_semantics(status, &method) {
                    bail!("redirection inattendue (HTTP {status}) sur une requête {method}");
                }
                continue;
            }
            return Ok(resp.into_string()?);
        }
        bail!("trop de redirections")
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
                let now = crate::fsutil::now_secs();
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
}

/// Extrait l'identifiant, le nom et l'adresse du fan de la réponse JSON de `collection_summary`.
pub fn parse_fan(raw: &str) -> Result<Fan> {
    let s: RawSummary = json_of(raw, "collection_summary")?;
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

/// Analyse une page de liste (collection ou souhaits) : éléments, jeton de pagination et indicateur « encore des éléments ».
pub fn parse_page(raw: &str) -> Result<Page> {
    let p: RawPage = json_of(raw, "de liste")?;
    let items = p
        .items
        .into_iter()
        .map(|i| Item {
            title: i.item_title.or(i.album_title).unwrap_or_else(|| "(sans titre)".into()),
            artist: i.band_name.unwrap_or_default(),
            url: i.item_url.filter(|u| crate::bandcamp::is_https(u)), // part vers le navigateur et vers `fetch_page` : https seulement
            kind: ItemKind::from_list_type(&i.tralbum_type.or(i.item_type).unwrap_or_default()),
            art_url: i.item_art_url.filter(|u| crate::bandcamp::is_https(u)).or_else(|| {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_envoye_seulement_a_bandcamp_en_https() {
        assert!(cookie_target_ok("https://bandcamp.com/api/fan/2/collection_summary"));
        assert!(cookie_target_ok("https://noah390.bandcamp.com/album/lacunae"));
        assert!(!cookie_target_ok("http://bandcamp.com/api/x"), "pas de http en clair");
        assert!(!cookie_target_ok("https://evil.com/.bandcamp.com"));
        assert!(!cookie_target_ok("https://bandcamp.com.evil.com/x"));
        assert!(!cookie_target_ok("https://bandcamp.com@evil.com/x"));
        assert!(!cookie_target_ok("https://music.artiste-perso.com/album/x"), "domaine personnalisé d'artiste");
        assert!(!cookie_target_ok(""));
    }

    #[test]
    fn politique_de_redirection() {
        assert!(redirect_keeps_semantics(301, "GET"));
        assert!(redirect_keeps_semantics(302, "GET"));
        assert!(redirect_keeps_semantics(307, "POST"));
        assert!(redirect_keeps_semantics(308, "POST"));
        assert!(!redirect_keeps_semantics(301, "POST"));
        assert!(!redirect_keeps_semantics(302, "POST"));
        assert!(!redirect_keeps_semantics(303, "POST"));
    }

    #[test]
    fn fan_depuis_le_resume() {
        let f = parse_fan(r#"{"fan_id":42,"collection_summary":{"fan_id":42,"username":"bob","url":"https://bandcamp.com/bob"}}"#).unwrap();
        assert_eq!((f.id, f.username.as_str()), (42, "bob"));
        assert!(parse_fan(r#"{"error":true}"#).is_err());
    }

    #[test]
    fn variantes_d_adresse_de_pochette() {
        let p = parse_page(r#"{"items":[{"item_art_id":123},{"item_art_id":"456"},{"item_art_url":"https://f4.bcbits.com/img/a9_9.jpg","item_art_id":1},{"item_art_id":"x/../y"}]}"#).unwrap();
        let u: Vec<_> = p.items.iter().map(|i| i.art_url.clone()).collect();
        assert_eq!(u[0].as_deref(), Some("https://f4.bcbits.com/img/a123_9.jpg"));
        assert_eq!(u[1].as_deref(), Some("https://f4.bcbits.com/img/a456_9.jpg"));
        assert_eq!(u[2].as_deref(), Some("https://f4.bcbits.com/img/a9_9.jpg"));
        assert_eq!(u[3], None);
    }

    #[test]
    fn adresses_des_elements_en_https_seulement() {
        let p = parse_page(
            r#"{"items":[{"item_title":"A","item_url":"http://noah390.bandcamp.com/album/a"},
                          {"item_title":"B","item_url":"javascript:alert(1)"},
                          {"item_title":"C","item_url":"https://noah390.bandcamp.com/album/c"}]}"#,
        )
        .unwrap();
        let urls: Vec<_> = p.items.iter().map(|i| i.url.as_deref()).collect();
        assert_eq!(urls, [None, None, Some("https://noah390.bandcamp.com/album/c")]);
    }

    #[test]
    fn analyse_de_page_tolerante() {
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
}
