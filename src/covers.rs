//! Téléchargement des pochettes, avec cache disque (`~/.cache/bcplayer/covers`),
//! plafonné : au-delà de MAX_COVER_FILES entrées, les plus anciennes sont supprimées.

use crate::bandcamp;
use anyhow::{bail, Context, Result};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Nombre maximal de pochettes gardées sur disque (~1500 × ~200 Ko ≈ 300 Mo).
const MAX_COVER_FILES: usize = 1500;

/// Supprime les entrées les plus anciennes (mtime) pour revenir sous `max_files`.
/// Utilisé aussi par `infocache` pour son propre cache.
pub(crate) fn evict_oldest(dir: &Path, max_files: usize) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    let excess = files.len().saturating_sub(max_files);
    if excess == 0 {
        return;
    }
    files.sort_by_key(|(mt, _)| *mt);
    for (_, p) in files.into_iter().take(excess) {
        let _ = fs::remove_file(p);
    }
}

/// Écriture atomique (fichier tmp unique + rename) en mode 0600, pour les caches pouvant
/// contenir des données personnelles (URLs de pages, pochettes de playlists privées…).
pub(crate) fn write_atomic_private(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let tmp = p.with_extension(format!("tmp-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    {
        let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
    }
    if let Err(e) = fs::rename(&tmp, p) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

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
    let base = match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".cache"),
    };
    let mut h = DefaultHasher::new();
    url.hash(&mut h);
    Some(base.join("bcplayer").join("covers").join(format!("{:016x}", h.finish())))
}

/// Vrai si la pochette est déjà sur disque (ou locale).
pub fn is_cached(url: &str) -> bool {
    if url.starts_with("file://") {
        return true; // lu directement, pas de cache nécessaire
    }
    cache_path(url).map_or(false, |p| p.exists())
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
    use std::time::Duration;

    #[test]
    fn image_magic_et_ecriture_atomique() {
        use std::os::unix::fs::PermissionsExt;
        assert!(looks_like_image(b"\xFF\xD8\xFF\xE0xxxxxxx"));
        assert!(looks_like_image(b"\x89PNG\r\n\x1a\nxxxxx"));
        assert!(looks_like_image(b"RIFF\x00\x00\x00\x00WEBPxxxx"));
        assert!(!looks_like_image(b"<html>oops</html>"));
        assert!(!looks_like_image(b"\xFF\xD8"));
        let d = std::env::temp_dir().join(format!("bcplayer-test-covers2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let p = d.join("x.bin");
        write_atomic_private(&p, b"hello").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"hello");
        let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // pas de fichier tmp qui traîne
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn eviction_garde_les_plus_recentes() {
        let d = std::env::temp_dir().join(format!("bcplayer-test-covers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        for i in 0..5_u64 {
            let p = d.join(format!("f{i}"));
            fs::write(&p, b"x").unwrap();
            let t = SystemTime::UNIX_EPOCH + Duration::from_secs(i);
            fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        }
        evict_oldest(&d, 3);
        let mut left: Vec<String> = fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        assert_eq!(left, vec!["f2", "f3", "f4"]);
        evict_oldest(&d, 100); // sous le plafond : rien à faire
        assert_eq!(fs::read_dir(&d).unwrap().count(), 3);
        let _ = fs::remove_dir_all(&d);
    }
}
