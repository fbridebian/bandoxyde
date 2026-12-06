//! Téléchargement des pochettes, avec cache disque (`~/.cache/bandoxyde/covers`),
//! plafonné : au-delà de MAX_COVER_FILES entrées, les moins récemment utilisées sont supprimées
//! (chaque lecture depuis le cache met à jour la date de modification : c'est un LRU).

use crate::bandcamp;
use crate::fsutil::{cache_base, evict_oldest, stable_hash, write_atomic_private, EvictCounter, EVICT_EVERY};
use anyhow::{bail, Context, Result};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Nombre maximal de pochettes gardées sur disque (~200 Ko par pochette).
const MAX_COVER_FILES: usize = 1500;

/// Ménage du dossier : une fois toutes les `EVICT_EVERY` écritures seulement (il liste tout le dossier).
static EVICT: EvictCounter = EvictCounter::new(EVICT_EVERY);

/// Vrai si les octets ressemblent à une image — évite de mettre en cache une page d'erreur
/// HTML à la place d'une pochette (qui resterait cassée jusqu'à l'éviction).
fn looks_like_image(b: &[u8]) -> bool {
    b.len() > 8
        && (b.starts_with(&[0xFF, 0xD8, 0xFF])
            || b.starts_with(b"\x89PNG")
            || b.starts_with(b"GIF8")
            || (b.starts_with(b"RIFF") && &b[8..12] == b"WEBP"))
}

fn cache_dir() -> Option<PathBuf> {
    Some(cache_base()?.join("bandoxyde").join("covers"))
}

fn cache_path(url: &str) -> Option<PathBuf> {
    Some(cache_dir()?.join(format!("{:016x}", stable_hash(url))))
}

/// Supprime toutes les pochettes en cache (à la déconnexion : elles montrent ce que contiennent la collection et les souhaits).
pub fn clear() {
    if let Some(d) = cache_dir() {
        let _ = fs::remove_dir_all(d);
    }
}

/// Lit une pochette du cache et, si c'est bien une image, la marque « utilisée à l'instant » (date de
/// modification) : le ménage supprime les plus anciennes, donc une pochette régulièrement affichée survit.
/// `None` si absente ou corrompue. Une seule ouverture (lecture + écriture) ; si l'écriture est refusée,
/// on lit quand même, sans toucher la date (retour au comportement FIFO pour ce fichier).
fn read_cached(p: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let touch = match fs::OpenOptions::new().read(true).write(true).open(p) {
        Ok(mut f) => {
            f.read_to_end(&mut bytes).ok()?;
            Some(f)
        }
        Err(_) => {
            bytes = fs::read(p).ok()?;
            None
        }
    };
    if !looks_like_image(&bytes) {
        return None;
    }
    if let Some(f) = touch {
        let _ = f.set_modified(SystemTime::now()); // facultatif : une erreur ne doit pas faire échouer la lecture
    }
    Some(bytes)
}

/// Vrai si la pochette est déjà sur disque (ou locale).
pub fn is_cached(url: &str) -> bool {
    if url.starts_with("file://") {
        return true; // lu directement, pas de cache nécessaire
    }
    cache_path(url).is_some_and(|p| p.exists())
}

/// Octets de la pochette `url` : fichier local (`file://`) ou adresse https (toute autre adresse est refusée), avec cache disque ;
/// une pochette absente ou corrompue du cache est retéléchargée.
pub fn fetch(url: &str) -> Result<Vec<u8>> {
    // Pochette d'un album téléchargé hors ligne : fichier local.
    if let Some(p) = url.strip_prefix("file://") {
        return fs::read(p).with_context(|| format!("lecture de {p} impossible"));
    }
    if !url.starts_with("https://") {
        bail!("URL de pochette non sécurisée");
    }
    let path = cache_path(url);
    // Absente ou corrompue (écriture interrompue avant, page d'erreur…) : on la (re)télécharge.
    if let Some(bytes) = path.as_deref().and_then(read_cached) {
        return Ok(bytes);
    }
    let bytes = bandcamp::download(url)?;
    if looks_like_image(&bytes) {
        if let Some(p) = &path {
            if let Some(dir) = p.parent() {
                let _ = fs::create_dir_all(dir);
                let _ = write_atomic_private(p, &bytes); // le cache est facultatif
                if EVICT.tick() {
                    evict_oldest(dir, MAX_COVER_FILES); // dépassé d'au plus EVICT_EVERY − 1 fichiers entre deux ménages
                }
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

    #[test]
    fn lecture_du_cache_rafraichit_la_date_et_ecarte_les_corrompues() {
        use std::time::Duration;
        let d = std::env::temp_dir().join(format!("bandoxyde-test-covers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let vieux = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let mtime = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
        let mk = |name: &str, bytes: &[u8]| {
            let p = d.join(name);
            fs::write(&p, bytes).unwrap();
            fs::File::options().write(true).open(&p).unwrap().set_modified(vieux).unwrap();
            p
        };

        let ok = mk("ok", b"\xFF\xD8\xFF\xE0xxxxxxxx");
        assert_eq!(read_cached(&ok).as_deref(), Some(&b"\xFF\xD8\xFF\xE0xxxxxxxx"[..]));
        assert!(mtime(&ok) > vieux, "une lecture réussie rajeunit le fichier");

        let html = mk("html", b"<html>erreur</html>");
        assert!(read_cached(&html).is_none());
        assert_eq!(mtime(&html), vieux, "une entrée corrompue n'est pas rajeunie");
        assert!(read_cached(&d.join("absente")).is_none());

        // LRU : la pochette relue survit au ménage, la plus récente non relue part avant elle.
        let relue = mk("a-relue", b"\xFF\xD8\xFF\xE0xxxxxxxx");
        let autre = d.join("b-autre");
        fs::write(&autre, b"\xFF\xD8\xFF\xE0xxxxxxxx").unwrap();
        fs::File::options().write(true).open(&autre).unwrap().set_modified(vieux + Duration::from_secs(10)).unwrap();
        assert!(read_cached(&relue).is_some());
        evict_oldest(&d, 2); // 4 fichiers : ok (relu), html, a-relue (relue), b-autre → il en reste 2
        assert!(ok.exists() && relue.exists());
        assert!(!autre.exists() && !html.exists());
        let _ = fs::remove_dir_all(&d);
    }
}
