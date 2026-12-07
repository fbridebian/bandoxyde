//! Analyse d'une page Bandcamp (album ou morceau) : types `Track` / `Album` / `AlbumInfo`, assemblage des infos à partir de `data-tralbum`,
//! du JSON-LD et des balises `<meta>`. Aucun accès réseau ici (voir `http.rs`). Un fichier par rôle :
//! - `tralbum.rs` : attribut `data-tralbum` (`tralbum_json`, types désérialisés, décodeurs de champs optionnels) ;
//! - `page_meta.rs` : JSON-LD (`parse_ld`) et balises `<meta>` (`meta_content`) ;
//! - `dates.rs` : `Release`, `parse_release` ;
//! - ici : `Track` / `AlbumInfo` / `Album`, `parse_album`, `parse_album_info`, `describe_keys`, `unique_page_urls`, `json_of`, `json_text`.

mod dates;
mod page_meta;
#[cfg(test)]
mod tests;
mod tralbum;

pub use dates::{parse_release, Release};
pub(crate) use tralbum::tralbum_json;

use super::http::{absolute_https, is_https};
use anyhow::{anyhow, Context, Result};
use page_meta::{meta_content, parse_ld};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use tralbum::{art_id_of, text_of, TrAlbum};

/// Décode la réponse JSON `raw` d'un point d'accès ; si elle est illisible, l'erreur dit « réponse {what} illisible ».
pub(crate) fn json_of<T: serde::de::DeserializeOwned>(raw: &str, what: &str) -> Result<T> {
    serde_json::from_str(raw).with_context(|| format!("réponse {what} illisible"))
}

/// Champ texte `key` d'un objet JSON (`None` s'il manque ou n'est pas une chaîne) : lecteur commun des analyses d'API (`discover`, `playlists`).
pub(crate) fn json_text(v: &serde_json::Value, key: &str) -> Option<String> {
    v.get(key).and_then(serde_json::Value::as_str).map(str::to_string)
}

/// Piste jouable : titre, artiste, durée, adresse du flux audio (`stream_url`) ou fichier local pour un album téléchargé.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub number: u32,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub stream_url: String,
    /// Clé du flux retenu (ex. "mp3-128", "mp3-v0").
    pub quality: String,
    /// Page du morceau (`title_link`), si la page en donne une : permet d'ajouter
    /// juste ce morceau à une playlist locale.
    pub url: Option<String>,
    /// Pochette de la piste (dans une playlist, chaque piste peut avoir la sienne) ;
    /// sinon celle de l'album.
    pub art_url: Option<String>,
    /// Page de l'album d'origine (renseigné pour les pistes de playlist) : permet
    /// d'afficher dans l'en-tête les mêmes infos qu'en lecture d'album direct
    /// (date de sortie, tags, à propos, crédits, lien). `None` pour un album chargé
    /// directement (les infos sont déjà celles de la page).
    pub album_url: Option<String>,
    /// Fichier mp3 local (téléchargement hors ligne) : prioritaire sur `stream_url`.
    #[serde(default)]
    pub local_file: Option<PathBuf>,
}

/// Identité d'une page Bandcamp : l'adresse sans `?requête`, sans `#fragment` et sans `/` final.
fn page_key(url: &str) -> &str {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    url[..end].trim_end_matches('/')
}

/// Adresses de pages sans doublon, sous leur forme canonique (voir `page_key`), dans l'ordre du premier passage ; les adresses vides
/// sont écartées. Sert à ne télécharger qu'une fois un album cité par plusieurs morceaux.
pub fn unique_page_urls<I: IntoIterator<Item = String>>(urls: I) -> Vec<String> {
    let mut seen = HashSet::new();
    urls.into_iter()
        .filter_map(|u| {
            let key = page_key(&u).to_string();
            (!key.is_empty() && seen.insert(key.clone())).then_some(key)
        })
        .collect()
}

/// Infos d'album pour l'affichage. Tout est facultatif : une page peut en omettre une partie.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlbumInfo {
    pub url: String,
    pub title: String,
    pub artist: String,
    pub release: Option<Release>,
    pub tags: Vec<String>,
    pub about: Option<String>,
    pub credits: Option<String>,
    /// Pochette (URL https).
    pub art_url: Option<String>,
    /// URL de l'album d'origine quand la page est un morceau (`album_url` racine de
    /// data-tralbum, rendue absolue). Sert notamment à indexer les téléchargements.
    #[serde(default)]
    pub page_album_url: Option<String>,
    /// Nombre de pistes de l'album (y compris celles non écoutables en streaming).
    pub track_count: usize,
    pub duration_secs: f64,
}

/// Album chargé : ses informations (`AlbumInfo`) et ses pistes jouables.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Album {
    pub info: AlbumInfo,
    pub tracks: Vec<Track>,
}

fn fmt_total(secs: f64) -> String {
    let mins = (secs / 60.0).round() as u64;
    if mins >= 60 {
        format!("{} h {:02}", mins / 60, mins % 60)
    } else {
        format!("{mins} min")
    }
}

impl AlbumInfo {
    /// « 8 mars 2024 · 5 pistes · 17 min » (les éléments inconnus sont omis).
    pub fn meta_line(&self) -> String {
        let mut parts = vec![];
        if let Some(r) = &self.release {
            parts.push(r.french());
        }
        if self.track_count > 0 {
            parts.push(format!("{} {}", self.track_count, if self.track_count == 1 { "piste" } else { "pistes" }));
        }
        if self.duration_secs >= 30.0 {
            parts.push(fmt_total(self.duration_secs));
        }
        parts.join(" · ")
    }
}

/// Noms des champs reconnus dans la page (jamais les valeurs) : sert au diagnostic (`bandoxyde info`).
pub fn describe_keys(html: &str) -> String {
    let names = |v: Option<&serde_json::Value>| -> String {
        v.and_then(|v| v.as_object()).map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_else(|| "(absent)".into())
    };
    let tralbum: Option<serde_json::Value> = tralbum_json(html).ok();
    let ld = parse_ld(html);
    format!(
        "data-tralbum : {}\ndata-tralbum.current : {}\nld+json : {}\nog:image : {}",
        names(tralbum.as_ref()),
        names(tralbum.as_ref().and_then(|t| t.get("current"))),
        if ld.keys.is_empty() { "(absent)".to_string() } else { ld.keys.join(", ") },
        if meta_content(html, "og:image").is_some() { "oui" } else { "non" },
    )
}

/// Infos d'album seules (sans exiger de piste écoutable) — utile en lecture de playlist,
/// où l'album d'une piste peut n'être pas écoutable en streaming.
pub fn parse_album_info(html: &str, page_url: &str) -> Result<AlbumInfo> {
    Ok(parse_album_parts(html, page_url)?.0)
}

fn parse_album_parts(html: &str, page_url: &str) -> Result<(AlbumInfo, Vec<Track>)> {
    let data: TrAlbum = tralbum_json(html)?;
    let cur = data.current.unwrap_or_default();
    let album = cur.title.clone().unwrap_or_default();
    let album_artist = data.artist.unwrap_or_default();
    let track_count = data.trackinfo.len();
    let duration_secs: f64 = data.trackinfo.iter().filter_map(|t| t.duration).sum();

    let ld = parse_ld(html);
    let release = [text_of(&cur.release_date), text_of(&data.album_release_date), ld.date.clone()]
        .into_iter()
        .flatten()
        .find_map(|s| parse_release(&s));
    let art_url = meta_content(html, "og:image")
        .or_else(|| ld.image.clone())
        .filter(|u| is_https(u))
        .or_else(|| art_id_of(&cur.art_id).or_else(|| art_id_of(&data.art_id)).map(|id| format!("https://f4.bcbits.com/img/a{id}_16.jpg")));
    let page_album_url = data.album_url.as_deref().and_then(|u| absolute_https(page_url, u));
    let info = AlbumInfo {
        url: page_url.to_string(),
        title: album.clone(),
        artist: album_artist.clone(),
        release,
        tags: ld.tags.into_iter().take(10).collect(),
        about: text_of(&cur.about),
        credits: text_of(&cur.credits),
        art_url,
        page_album_url,
        track_count,
        duration_secs,
    };

    let tracks: Vec<Track> = data
        .trackinfo
        .into_iter()
        .enumerate()
        .filter_map(|(i, t)| {
            // Pas de flux = morceau non écoutable en streaming (achat seul).
            // On prend la meilleure qualité proposée.
            let mut files = t.file?;
            files.retain(|_, u| is_https(u)); // flux en http:// ou adresse du réseau local : écarté, comme un morceau sans flux
            let quality = ["mp3-v0", "mp3-320", "mp3-128"]
                .iter()
                .find(|k| files.contains_key(**k))
                .map(|k| k.to_string())
                .or_else(|| files.keys().find(|k| k.starts_with("mp3")).cloned())?;
            let url = files.get(&quality)?.clone();
            // Page du morceau (title_link, souvent relatif) rendue absolue.
            let page = t.title_link.and_then(|l| absolute_https(page_url, &l));
            Some(Track {
                number: t.track_num.unwrap_or(i as u32 + 1),
                title: t.title.unwrap_or_else(|| "(sans titre)".into()),
                artist: t.artist.filter(|a| !a.is_empty()).unwrap_or_else(|| album_artist.clone()),
                album: album.clone(),
                duration_secs: t.duration.unwrap_or(0.0),
                stream_url: url,
                quality,
                url: page,
                art_url: info.art_url.clone(),
                album_url: None, // l'album est déjà affiché en entier
                local_file: None,
            })
        })
        .collect();

    Ok((info, tracks))
}

/// Analyse une page d'album ou de morceau : infos + pistes écoutables.
pub fn parse_album(html: &str, page_url: &str) -> Result<Album> {
    let (info, tracks) = parse_album_parts(html, page_url)?;
    if tracks.is_empty() {
        return Err(anyhow!("aucune piste écoutable trouvée sur cette page"));
    }
    Ok(Album { info, tracks })
}
