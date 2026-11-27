//! Écriture d'un album sur disque : pistes mp3, pochette, `album.json`, mise en place atomique et mise à jour de l'index.

use super::albums::album_from_dir;
use super::index::{load_index, save_index, IndexEntry};
use super::paths::{album_dir_for, sanitize};
use crate::bandcamp::{self, Album, Track};
use crate::fsutil::now_secs as now;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// Remplace `dir` par `staging` (le nouvel album complet). L'ancien contenu n'est supprimé qu'une fois le
/// nouveau en place ; si la mise en place échoue, l'ancien album est remis tel quel.
pub(super) fn swap_into_place(staging: &Path, dir: &Path) -> Result<()> {
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent)?;
    }
    if !dir.exists() {
        return fs::rename(staging, dir).with_context(|| format!("mise en place de {} impossible", dir.display()));
    }
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let backup = dir.with_file_name(format!("{name}.old"));
    let _ = fs::remove_dir_all(&backup); // reste d'un échange interrompu
    fs::rename(dir, &backup).with_context(|| format!("{} n'a pas pu être mis de côté", dir.display()))?;
    if let Err(e) = fs::rename(staging, dir) {
        let _ = fs::rename(&backup, dir); // on remet l'ancien album
        return Err(e).with_context(|| format!("mise en place de {} impossible (ancien album conservé)", dir.display()));
    }
    let _ = fs::remove_dir_all(&backup);
    Ok(())
}

/// Télécharge un album en mp3 dans `<root>/<Artiste>/<Album>/` et met à jour l'index.
/// Renvoie le dossier créé. Les pistes en échec sont signalées mais n'empêchent pas
/// le téléchargement des autres.
pub fn download_album(album: &Album, root: &Path) -> Result<PathBuf> {
    let dir = album_dir_for(&album.info, root);
    // Tout est écrit dans un dossier temporaire voisin, puis mis en place d'un coup : une interruption
    // (disque plein, coupure) ne laisse jamais un album tronqué, et un album déjà téléchargé n'est
    // jamais touché tant que le nouveau n'est pas complet.
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let staging = dir.with_file_name(format!("{name}.part"));
    let _ = fs::remove_dir_all(&staging); // reste d'un téléchargement interrompu : on repart de zéro
    fs::create_dir_all(&staging).with_context(|| format!("création de {} impossible", staging.display()))?;

    let mut ok = 0usize;
    let mut errors: Vec<String> = vec![];
    let mut tracks: Vec<Track> = vec![];
    for t in &album.tracks {
        let fname = format!("{:02} - {}.mp3", t.number, sanitize(&t.title));
        let dest = staging.join(&fname);
        match bandcamp::download(&t.stream_url) {
            Ok(bytes) if !bytes.is_empty() => {
                if let Err(e) = fs::write(&dest, &bytes) {
                    let _ = fs::remove_dir_all(&staging);
                    return Err(e).with_context(|| format!("écriture de {} impossible", dest.display()));
                }
                let mut t = t.clone();
                t.local_file = Some(PathBuf::from(&fname)); // relatif au dossier de l'album
                t.quality = "local".to_string();
                tracks.push(t);
                ok += 1;
            }
            Ok(_) => errors.push(format!("{} (flux vide)", t.title)),
            Err(e) => errors.push(format!("{} ({e:#})", t.title)),
        }
    }
    let detail = if errors.is_empty() { String::new() } else { format!(": {}", errors.join(" ; ")) };
    if ok == 0 {
        let _ = fs::remove_dir_all(&staging); // seul le dossier temporaire part, jamais un album déjà présent
        bail!("aucune piste téléchargée pour « {} »{detail}", album.info.title);
    }
    // Un album déjà présent et plus complet n'est pas remplacé par une version incomplète.
    let existing = album_from_dir(&dir).map(|a| a.tracks.len()).unwrap_or(0);
    if existing > ok {
        let _ = fs::remove_dir_all(&staging);
        bail!(
            "téléchargement incomplet ({ok}/{} pistes) : l'album déjà présent ({existing} pistes) est conservé{detail}",
            album.tracks.len()
        );
    }

    // Pochette locale (pour l'affichage hors ligne).
    if let Some(art) = &album.info.art_url {
        if art.starts_with("https://") {
            if let Ok(bytes) = bandcamp::download(art) {
                let _ = fs::write(staging.join("cover.jpg"), bytes);
            }
        }
    }

    // album.json : l'album complet (infos + pistes avec leurs fichiers locaux).
    let mut saved = album.clone();
    saved.tracks = tracks;
    if let Err(e) = fs::write(staging.join("album.json"), serde_json::to_vec_pretty(&saved)?) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e).context("écriture de album.json impossible");
    }
    swap_into_place(&staging, &dir)?;

    // Index : page de l'album + page de chaque morceau pointent vers ce dossier.
    // (verrou tenu pendant tout le cycle : un autre téléchargement terminé en même temps ne doit pas écraser cette mise à jour)
    let _guard = crate::fsutil::store_lock();
    let mut idx = load_index(root);
    let entry = IndexEntry { dir: dir.clone(), title: album.info.title.clone(), artist: album.info.artist.clone(), at: now(), tracks: ok };
    idx.albums.insert(album.info.url.clone(), entry.clone());
    if let Some(u) = &album.info.page_album_url {
        idx.albums.insert(u.clone(), entry.clone()); // page de l'album aussi (téléchargé via une page de morceau)
    }
    for t in &saved.tracks {
        if let Some(u) = &t.url {
            idx.albums.insert(u.clone(), entry.clone());
        }
    }
    save_index(root, &idx)?;

    if !errors.is_empty() {
        eprintln!("{} piste(s) en échec : {}", errors.len(), errors.join(" ; "));
    }
    Ok(dir)
}
