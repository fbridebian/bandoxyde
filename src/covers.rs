//! Téléchargement des pochettes, avec cache disque (`~/.cache/bandoxyde/covers`),
//! plafonné : au-delà de MAX_COVER_FILES entrées, les moins récemment utilisées sont supprimées
//! (chaque lecture depuis le cache met à jour la date de modification : c'est un LRU).

use crate::bandcamp;
use crate::fsutil::{cache_base, evict_oldest, file_url_path, read_file_in, save_private, stable_hash, EvictCounter, EVICT_EVERY};
use anyhow::{bail, Result};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Nombre maximal de pochettes gardées sur disque (~200 Ko par pochette).
const MAX_COVER_FILES: usize = 1500;

/// Taille maximale d'une pochette, locale (`file://`, lue sur disque) ou distante (https) : au-delà, elle est refusée sans être chargée
/// en entier. Bien plus bas que le plafond d'un flux audio (`MAX_DOWNLOAD_BYTES`, `bandcamp/http.rs`) : une pochette pèse quelques
/// centaines de Ko.
const MAX_COVER_BYTES: u64 = 16 << 20;

/// Ménage du dossier : une fois toutes les `EVICT_EVERY` écritures seulement (il liste tout le dossier).
static EVICT: EvictCounter = EvictCounter::new(EVICT_EVERY);

/// Vrai si les octets ressemblent à une image — évite de mettre en cache une page d'erreur
/// HTML à la place d'une pochette (qui resterait cassée jusqu'à l'éviction). Des octets qui arrivent d'ailleurs (réponse distante,
/// cache abîmé, fichier d'un dossier partagé) peuvent être très courts : `get(8..12)` rend `None` sous 12 octets, sans paniquer.
fn looks_like_image(b: &[u8]) -> bool {
    b.len() > 8
        && (b.starts_with(&[0xFF, 0xD8, 0xFF])
            || b.starts_with(b"\x89PNG")
            || b.starts_with(b"GIF8")
            || (b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP".as_slice())))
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

/// Lit la pochette locale `path` (le chemin d'une adresse `file://`, voir `fsutil::file_url_path`), à trois conditions : le fichier, une fois les liens symboliques
/// résolus, est dans l'un des dossiers `roots` (l'`album.json` d'un dossier partagé ou d'un NAS peut désigner n'importe quel chemin) ;
/// c'est un fichier ordinaire (ni `/dev/zero` ni tube) ; il ne dépasse pas `max` octets et ressemble à une image. Les deux premières
/// conditions et le plafond sont ceux de `fsutil::read_file_in`, que la lecture des pistes locales (`player/prefetch.rs`) applique aussi.
fn read_local_in(path: impl AsRef<Path>, roots: &[PathBuf], max: u64) -> Result<Vec<u8>> {
    let bytes = read_file_in(path.as_ref(), roots, max, "pochette locale")?;
    if !looks_like_image(&bytes) {
        bail!("pochette locale refusée : ce n'est pas une image");
    }
    Ok(bytes)
}

/// Octets de la pochette `url` : fichier local (`file://`, dans les dossiers de téléchargement seulement, voir `read_local_in`) ou
/// adresse https (toute autre adresse est refusée), avec cache disque ; une pochette absente ou corrompue du cache est retéléchargée.
pub fn fetch(url: &str) -> Result<Vec<u8>> {
    // Pochette d'un album téléchargé hors ligne : fichier local.
    if let Some(p) = file_url_path(url) {
        return read_local_in(p, &crate::offline::offline_roots(), MAX_COVER_BYTES);
    }
    if !bandcamp::is_https(url) {
        bail!("URL de pochette non sécurisée");
    }
    let path = cache_path(url);
    // Absente ou corrompue (écriture interrompue avant, page d'erreur…) : on la (re)télécharge.
    if let Some(bytes) = path.as_deref().and_then(read_cached) {
        return Ok(bytes);
    }
    let generation = crate::library::generation(); // déconnexion pendant le téléchargement : le cache n'est pas réécrit
    let bytes = bandcamp::download_capped(url, MAX_COVER_BYTES)?;
    if looks_like_image(&bytes) {
        if let Some(p) = &path {
            if let Some(dir) = p.parent() {
                let _ = crate::library::write_if_current(generation, || {
                    let _ = save_private(p, &bytes); // le cache est facultatif ; le dossier manquant est créé en 0700
                    if EVICT.tick() {
                        evict_oldest(dir, MAX_COVER_FILES); // dépassé d'au plus EVICT_EVERY − 1 fichiers entre deux ménages
                    }
                    Ok(())
                });
            }
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dossier temporaire vide propre à un test.
    fn test_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-covers-local-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0xxxxxxxxxxxx";

    #[test]
    fn pochette_locale_dans_une_racine_est_lue() {
        let root = test_dir("inside");
        let album = root.join("Artiste").join("Album");
        fs::create_dir_all(&album).unwrap();
        fs::write(album.join("cover.jpg"), JPEG).unwrap();
        let got = read_local_in(album.join("cover.jpg").to_str().unwrap(), std::slice::from_ref(&root), 1024).unwrap();
        assert_eq!(got, JPEG);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn adresse_de_pochette_locale_avec_espaces_et_accents_lue() {
        let root = test_dir("encoded");
        let album = root.join("Artiste é").join("Un album #1 100%");
        fs::create_dir_all(&album).unwrap();
        fs::write(album.join("cover.jpg"), JPEG).unwrap();
        let url = crate::fsutil::file_url(&album.join("cover.jpg"));
        assert!(!url.contains(' ') && !url.contains('#'), "{url}");
        let path = file_url_path(&url).unwrap();
        assert_eq!(read_local_in(path, std::slice::from_ref(&root), 1024).unwrap(), JPEG);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn pochette_locale_hors_des_racines_ou_par_lien_symbolique_refusee() {
        let (root, other) = (test_dir("root"), test_dir("other"));
        fs::write(other.join("secret.jpg"), JPEG).unwrap();
        let roots = [root.clone()];
        let outside = other.join("secret.jpg");
        assert!(read_local_in(outside.to_str().unwrap(), &roots, 1024).is_err(), "fichier hors des dossiers connus");
        // Un lien symbolique placé dans l'album et pointant dehors ne contourne pas la règle.
        std::os::unix::fs::symlink(&outside, root.join("cover.jpg")).unwrap();
        assert!(read_local_in(root.join("cover.jpg").to_str().unwrap(), &roots, 1024).is_err(), "lien symbolique vers l'extérieur");
        // `..` non plus.
        let sneaky = root.join("..").join(other.file_name().unwrap()).join("secret.jpg");
        assert!(read_local_in(sneaky.to_str().unwrap(), &roots, 1024).is_err(), "chemin avec `..`");
        // Un fichier qui n'existe pas est une erreur, pas une panique.
        assert!(read_local_in(root.join("absent.jpg").to_str().unwrap(), &roots, 1024).is_err());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&other);
    }

    #[test]
    fn pochette_locale_doit_etre_une_petite_image_ordinaire() {
        let root = test_dir("limits");
        let roots = [root.clone()];
        let big = root.join("big.jpg");
        fs::write(&big, [JPEG, &[0u8; 100]].concat()).unwrap();
        let e = read_local_in(big.to_str().unwrap(), &roots, 64).unwrap_err();
        assert!(format!("{e:#}").contains("trop volumineux"), "{e:#}");
        assert!(read_local_in(big.to_str().unwrap(), &roots, 1024).is_ok(), "sous le plafond, elle passe");
        let html = root.join("page.jpg");
        fs::write(&html, b"<html>pas une image</html>").unwrap();
        assert!(read_local_in(html.to_str().unwrap(), &roots, 1024).is_err(), "contenu qui n'est pas une image");
        let dir = root.join("dossier.jpg");
        fs::create_dir_all(&dir).unwrap();
        assert!(read_local_in(dir.to_str().unwrap(), &roots, 1024).is_err(), "un dossier n'est pas un fichier ordinaire");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn octets_magiques_d_image() {
        assert!(looks_like_image(b"\xFF\xD8\xFF\xE0xxxxxxx"));
        assert!(looks_like_image(b"\x89PNG\r\n\x1a\nxxxxx"));
        assert!(looks_like_image(b"RIFF\x00\x00\x00\x00WEBPxxxx"));
        assert!(!looks_like_image(b"<html>oops</html>"));
        assert!(!looks_like_image(b"\xFF\xD8"));
    }

    #[test]
    fn octets_trop_courts_pour_un_webp_ne_font_pas_paniquer() {
        // `RIFF` complété de zéros, de 4 à 11 octets en tout : de 9 à 11 octets, la tranche `8..12` n'existait pas et paniquait.
        for len in 4..12 {
            let mut b = b"RIFF".to_vec();
            b.resize(len, 0);
            assert!(!looks_like_image(&b), "{len} octets");
        }
        assert!(!looks_like_image(b"RIFF\x00\x00\x00\x00WEB")); // 11 octets
        assert!(!looks_like_image(b"RIFF\x00\x00\x00\x00WAVEfmt ")); // un RIFF qui n'est pas du WebP
        assert!(looks_like_image(b"RIFF\x00\x00\x00\x00WEBP")); // 12 octets : le plus court WebP reconnu
    }

    #[test]
    fn lecture_du_cache_rafraichit_la_date_et_ecarte_les_fichiers_corrompus() {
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
