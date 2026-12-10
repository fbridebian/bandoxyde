//! Reading the `data-tralbum` attribute: deserialized types (`TrAlbum`, `Current`, `TrackInfo`), `tralbum_json` and small decoders
//! for optional fields (`text_of`, `art_id_of`). No network access.

use crate::bandcamp::html::extract_attr;
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
pub(super) struct TrAlbum {
    pub(super) artist: Option<String>,
    pub(super) current: Option<Current>,
    /// On a track page: URL (often relative) of the original album.
    pub(super) album_url: Option<String>,
    #[serde(default)]
    pub(super) trackinfo: Vec<TrackInfo>,
    // Optional fields read as `Value`: an unexpected type must never prevent reading.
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

/// Decodes the page's `data-tralbum` attribute, the only place this attribute is read: either into a precise type (`TrAlbum`), or into
/// `serde_json::Value` (identifiers in `collect.rs`, field names for `describe_keys`). Fails if the attribute is missing or if its
/// JSON is invalid.
pub(crate) fn tralbum_json<T: serde::de::DeserializeOwned>(html: &str) -> Result<T> {
    let raw = extract_attr(html, "data-tralbum")
        .ok_or_else(|| anyhow!("data-tralbum data not found (not a Bandcamp page or format changed?)"))?;
    serde_json::from_str(&raw).context("invalid data-tralbum JSON")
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
