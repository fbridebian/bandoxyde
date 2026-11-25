//! Tags des albums, pour filtrer la collection et les souhaits par tag.
//!
//! Les listes de Bandcamp (`collection_items`, `wishlist_items`) ne donnent pas les tags : ils se lisent
//! sur la page de chaque album ou morceau (une requête par élément, jamais sans qu'un champ « Tag » soit
//! utilisé). Résultat gardé sur disque (`~/.cache/bandoxyde/tags.json`, droits 0600) : une liste vide
//! signifie « page lue, aucun tag » et n'est pas relue.

use crate::{bandcamp, covers};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::PathBuf;

fn path() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".cache"),
    };
    Some(base.join("bandoxyde").join("tags.json"))
}

/// Cache disque : URL de la page de l'élément → tags. Illisible = vide.
pub fn load() -> HashMap<String, Vec<String>> {
    path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(map: &HashMap<String, Vec<String>>) -> Result<()> {
    let p = path().context("dossier de cache introuvable")?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    covers::write_atomic_private(&p, &serde_json::to_vec(map)?)?;
    Ok(())
}

/// Supprime le cache (à la déconnexion : il révèle le contenu de la collection).
pub fn clear() {
    if let Some(p) = path() {
        let _ = std::fs::remove_file(p);
    }
}

/// Lit la page de l'élément (sans cookie : les tags sont publics) et en renvoie les tags.
pub fn fetch(item_url: &str) -> Result<Vec<String>> {
    Ok(bandcamp::fetch_album_info_auth(item_url, None)?.tags)
}

/// Vrai si `folded_tags` (tags passés par `fold`, séparés par des espaces) contient tous les mots de la requête.
pub fn matches(folded_tags: &str, folded_query: &str) -> bool {
    folded_query.split_whitespace().all(|w| folded_tags.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_words_must_all_appear() {
        assert!(matches("ambient drone field recording", "drone"));
        assert!(matches("ambient drone field recording", "field ambient"));
        assert!(!matches("ambient drone", "jazz"));
        assert!(matches("", ""));
        assert!(!matches("", "jazz"));
    }
}
