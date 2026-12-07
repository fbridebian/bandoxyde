//! Récupération et analyse d'une page Bandcamp (album ou morceau).
//!
//! Bandcamp n'a pas d'API publique : les infos de lecture sont dans l'attribut
//! `data-tralbum` d'une balise <script>, au format JSON.
//!
//! Contenu (les noms publics sont ré-exportés explicitement ci-dessous : une nouvelle fonction ou un nouveau type public de
//! `http.rs` ou `parse/` doit être ajouté à la liste `pub use` correspondante, sinon il reste invisible hors du module) :
//! - `http.rs` : agents `ureq`, cadence des requêtes et nouvelles tentatives 429/503 (`call_with_retry`, `set_rate_limit_hook`),
//!   pause des travaux de fond (`bulk_pause`, la seule pause « de politesse » de l'appli),
//!   garde-fous sur l'hôte du cookie (`is_bandcamp_host`, `is_cookie_target`) et sur le schéma des adresses distantes (`is_https`, `absolute_https` : lien d'une page rendu absolu, https seulement), `fetch_page`, `get_json`, `post_json`, `download` (plafond `MAX_DOWNLOAD_BYTES`, réservé au noyau : aussi celui de la lecture d'une piste locale) ;
//! - `html.rs` : mini-outils HTML (`extract_attr`, `extract_attr_after`, `inner_html`, `text_content`, décodage des entités) ;
//! - `kind.rs` : `ItemKind` (album, morceau, artiste), le genre d'un élément, partagé par la recherche, les listes du compte et
//!   l'Explorer, `page_kind` (genre de la page pointée par une URL) et `path_kind` (le même, d'après le seul chemin) ;
//! - `parse/` : analyse des pages d'album (`mod.rs` : types `Track` / `Album` / `AlbumInfo`, assemblage ; `tralbum.rs` : `data-tralbum` ; `page_meta.rs` : JSON-LD et `<meta>` ;
//!   `dates.rs` : `Release`), `parse_album`, `parse_album_info`, `parse_release`, `unique_page_urls`, `describe_keys`, et, réservés au noyau, `json_of` (décodage d'une réponse JSON), `json_text` (champ texte d'un objet JSON)
//!   et `tralbum_json` (décodage de `data-tralbum`, le seul point de lecture de cet attribut) ;
//! - ici : `fetch_tracks_auth`, `fetch_album_auth`, `fetch_album_info_auth`, `inspect` (réseau + analyse).

mod html;
mod http;
mod kind;
mod parse;

pub use html::{extract_attr, extract_attr_after};
pub(crate) use html::{inner_html, text_content};
pub use http::{agent, bulk_pause, download, fetch_page, get_json, is_bandcamp_host, is_https, origin_of, post_json, set_rate_limit_hook};
pub(crate) use http::{
    agent_noredir, call_with_retry, download_capped, is_cookie_target, join_location, with_session, with_site_form, MAX_DOWNLOAD_BYTES,
    MAX_REDIRECTS,
};
pub use kind::{page_kind, path_kind, ItemKind};
pub use parse::{describe_keys, parse_album, parse_album_info, parse_release, unique_page_urls, Album, AlbumInfo, Release, Track};
pub(crate) use parse::{json_of, json_text, tralbum_json};

use anyhow::Result;

/// Télécharge une page et renvoie ses pistes jouables, avec le cookie `identity` si fourni. Le cookie n'est envoyé qu'aux
/// domaines bandcamp.com ; les redirections sont suivies à la main pour garder ce contrôle
/// (un sous-domaine bandcamp.com peut rediriger vers le domaine personnel d'un artiste).
pub fn fetch_tracks_auth(url: &str, identity: Option<&str>) -> Result<Vec<Track>> {
    fetch_album_auth(url, identity).map(|a| a.tracks)
}

/// Infos de l'album + pistes (avec le cookie si fourni, même garde-fous que ci-dessus).
pub fn fetch_album_auth(url: &str, identity: Option<&str>) -> Result<Album> {
    parse_album(&fetch_page(url, identity)?, url)
}

/// Album + champs détectés dans la page (noms seulement), en une seule requête. Pour diagnostic.
pub fn inspect(url: &str, identity: Option<&str>) -> Result<(Album, String)> {
    let html = fetch_page(url, identity)?;
    Ok((parse_album(&html, url)?, describe_keys(&html)))
}

/// Infos d'album d'une page distante (avec le cookie si fourni).
pub fn fetch_album_info_auth(url: &str, identity: Option<&str>) -> Result<AlbumInfo> {
    let html = fetch_page(url, identity)?;
    parse_album_info(&html, url)
}
