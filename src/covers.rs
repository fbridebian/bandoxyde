//! Téléchargement des pochettes, avec cache disque (`~/.cache/bandoxyde/covers`),
//! plafonné : au-delà de MAX_COVER_FILES entrées, les plus anciennes sont supprimées.

use crate::bandcamp;
use crate::fsutil::{cache_base, evict_oldest, stable_hash, write_atomic_private};
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::PathBuf;

/// Nombre maximal de pochettes gardées sur disque (~1500 × ~200 Ko ≈ 300 Mo).
const MAX_COVER_FILES: usize = 1500;

/// Vrai si les octets ressemblent à une image — évite de mettre en cache une page d'erreur
/// HTML à la place d'une pochette (qui resterait cassée jusqu'à l'éviction).
fn looks_like_image(b: &[u8]) -> bool {
    b.len() > 8
        && (b.starts_with(&[0xFF, 0xD8, 0xFF])
            || b.starts_with(b"\x89PNG")
            || b.starts_with(b"GIF8")
            || (b.starts_with(b"RIFF") && &b[8..12] == b"WEBP"))
}

fn cache_path(url: &str) -> Option<PathBuf> {
    let base = cache_base()?;
    Some(base.join("bandoxyde").join("covers").join(format!("{:016x}", stable_hash(url))))
}

/// Vrai si la pochette est déjà sur disque (ou locale).
pub fn is_cached(url: &str) -> bool {
    if url.starts_with("file://") {
        return true; // lu directement, pas de cache nécessaire
    }
    cache_path(url).is_some_and(|p| p.exists())
}

pub fn fetch(url: &str) -> Result<Vec<u8>> {
    // Pochette d'un album téléchargé hors ligne : fichier local.
    if let Some(p) = url.strip_prefix("file://") {
        return fs::read(p).with_context(|| format!("lecture de {p} impossible"));
    }
    if !url.starts_with("https://") {
        bail!("URL de pochette non sécurisée");
    }
    let path = cache_path(url);
    if let Some(p) = &path {
        if let Ok(bytes) = fs::read(p) {
            if looks_like_image(&bytes) {
                return Ok(bytes);
            }
            // entrée corrompue (écriture interrompue avant, page d'erreur…)) : on la remplace
        }
    }
    let bytes = bandcamp::download(url)?;
    if looks_like_image(&bytes) {
        if let Some(p) = &path {
            if let Some(dir) = p.parent() {
                let _ = fs::create_dir_all(dir);
                let _ = write_atomic_private(p, &bytes); // le cache est facultatif
                evict_oldest(dir, MAX_COVER_FILES);
            }
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_magic() {
        assert!(looks_like_image(b"\xFF\xD8\xFF\xE0xxxxxxx"));
        assert!(looks_like_image(b"\x89PNG\r\n\x1a\nxxxxx"));
        assert!(looks_like_image(b"RIFF\x00\x00\x00\x00WEBPxxxx"));
        assert!(!looks_like_image(b"<html>oops</html>"));
        assert!(!looks_like_image(b"\xFF\xD8"));
    }
}
