//! Chemins des téléchargements : répertoires de lecture hors ligne, noms de fichiers sûrs, dossier d'un album.

use crate::bandcamp::{Album, AlbumInfo};
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// Répertoire de téléchargement par défaut dédié à l'application.
pub fn data_root() -> Result<PathBuf> {
    let base = crate::fsutil::data_base().context("HOME non défini")?;
    Ok(base.join("bandoxyde").join("music"))
}

/// Racines consultées pour la lecture hors ligne : le répertoire de téléchargement
/// configuré d'abord, puis le répertoire par défaut de l'appli s'il est différent
/// (les albums téléchargés avant un changement de réglage restent trouvés).
pub fn offline_roots() -> Vec<PathBuf> {
    let mut roots = vec![crate::config::download_dir()];
    if let Ok(def) = data_root() {
        if !roots.contains(&def) {
            roots.push(def);
        }
    }
    roots
}

/// Nom de fichier/dossier sûr (pas de séparateurs, ni de points finales, longueur bornée).
pub fn sanitize(name: &str) -> String {
    let mut s: String = name.chars().map(|c| if "/\\:*?\"<>|".contains(c) || c.is_control() { '_' } else { c }).collect();
    s = s.trim().trim_matches('.').trim().to_string();
    if s.is_empty() {
        s = "sans-nom".to_string();
    }
    let s: String = s.chars().take(80).collect();
    truncate_bytes(&s, MAX_NAME_BYTES)
}

/// Plafond (en octets) d'un nom de dossier ou de fichier : 255 octets au maximum sur la plupart des systèmes
/// de fichiers, et il faut garder de la marge pour « NN - », « .mp3 », les suffixes « (2) » et les fichiers
/// temporaires. 80 caractères en occupent jusqu'à 320 s'ils sont tous sur 4 octets (émojis).
pub(super) const MAX_NAME_BYTES: usize = 200;

/// Coupe `s` à `max` octets au plus, sans jamais couper un caractère en deux.
fn truncate_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].trim_end().to_string()
}

/// Ce dossier contient-il déjà CET album (d'après son `album.json`) ?
fn dir_is_album(dir: &Path, info: &AlbumInfo) -> bool {
    let Ok(raw) = fs::read(dir.join("album.json")) else { return false };
    let Ok(saved) = serde_json::from_slice::<Album>(&raw) else { return false };
    let mine = [Some(info.url.as_str()), info.page_album_url.as_deref()];
    let theirs = [Some(saved.info.url.as_str()), saved.info.page_album_url.as_deref()];
    mine.iter().flatten().any(|m| theirs.iter().flatten().any(|t| t == m))
}

/// Dossier d'un album : `<root>/<Artiste>/<Album>`, suffixé « (2) », « (3) »… si ce nom est déjà pris par un
/// AUTRE album (deux noms différents peuvent devenir identiques une fois nettoyés : « AC/DC » et « AC:DC »,
/// ou deux sorties du même titre). Un album déjà téléchargé retrouve toujours son propre dossier.
pub fn album_dir_for(info: &AlbumInfo, root: &Path) -> PathBuf {
    let artist_dir = root.join(sanitize(&info.artist));
    let name = sanitize(&info.title);
    for n in 1..=99u32 {
        let candidate = artist_dir.join(if n == 1 { name.clone() } else { format!("{name} ({n})") });
        if !candidate.exists() || dir_is_album(&candidate, info) {
            return candidate;
        }
    }
    artist_dir.join(format!("{name} (100)")) // improbable : 99 albums de même nom
}
