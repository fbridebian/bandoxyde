//! Récupération et analyse d'une page Bandcamp (album ou morceau).
//!
//! Bandcamp n'a pas d'API publique : les infos de lecture sont dans l'attribut
//! `data-tralbum` d'une balise <script>, au format JSON.

mod http;
mod parse;

pub use http::*;
pub use parse::*;

use anyhow::Result;

/// Télécharge une page et renvoie ses pistes jouables (sans identification).
pub fn fetch_tracks(url: &str) -> Result<Vec<Track>> {
    fetch_tracks_auth(url, None)
}

/// Comme `fetch_tracks`, avec le cookie `identity` si fourni. Le cookie n'est envoyé qu'aux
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
