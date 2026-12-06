//! Lecture de l'attribut `data-tralbum` : types désérialisés (`TrAlbum`, `Current`, `TrackInfo`), `tralbum_json` et petits décodeurs
//! de champs optionnels (`text_of`, `art_id_of`). Aucun accès réseau.

use crate::bandcamp::html::extract_attr;
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
pub(super) struct TrAlbum {
    pub(super) artist: Option<String>,
    pub(super) current: Option<Current>,
    /// Sur une page de morceau : URL (souvent relative) de l'album d'origine.
    pub(super) album_url: Option<String>,
    #[serde(default)]
    pub(super) trackinfo: Vec<TrackInfo>,
    // Champs optionnels lus en `Value` : un type inattendu ne doit jamais empêcher la lecture.
    pub(super) album_release_date: Option<serde_json::Value>,
    pub(super) art_id: Option<serde_json::Value>,
}

#[derive(Deserialize, Default)]
pub(super) struct Current {
    pub(super) title: Option<String>,
    pub(super) release_date: Option<serde_json::Value>,
    pub(super) about: Option<serde_json::Value>,
    pub(super) credits: Option<serde_json::Value>,
    pub(super) art_id: Option<serde_json::Value>,
}

#[derive(Deserialize)]
pub(super) struct TrackInfo {
    pub(super) title: Option<String>,
    pub(super) artist: Option<String>,
    pub(super) track_num: Option<u32>,
    pub(super) duration: Option<f64>,
    pub(super) title_link: Option<String>,
    pub(super) file: Option<HashMap<String, String>>,
}

/// Décode l'attribut `data-tralbum` de la page, seul point de lecture de cet attribut : soit en un type précis (`TrAlbum`), soit en
/// `serde_json::Value` (identifiants de `collect.rs`, noms de champs de `describe_keys`). Échoue si l'attribut est absent ou si son
/// JSON est invalide.
pub(crate) fn tralbum_json<T: serde::de::DeserializeOwned>(html: &str) -> Result<T> {
    let raw = extract_attr(html, "data-tralbum")
        .ok_or_else(|| anyhow!("données data-tralbum introuvables (page non Bandcamp ou format changé ?)"))?;
    serde_json::from_str(&raw).context("JSON data-tralbum invalide")
}

pub(super) fn text_of(v: &Option<serde_json::Value>) -> Option<String> {
    match v {
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

pub(super) fn art_id_of(v: &Option<serde_json::Value>) -> Option<String> {
    match v.as_ref()? {
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => Some(s.clone()),
        _ => None,
    }
}
