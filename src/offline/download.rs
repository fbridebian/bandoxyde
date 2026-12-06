//! Écriture d'un album sur disque : pistes mp3, pochette, `album.json`, mise en place atomique et mise à jour de l'index.

use super::albums::album_from_dir;
use super::index::{load_index_for_update, save_index, IndexEntry};
use super::paths::{album_dir_for, sanitize};
use crate::bandcamp::{self, Album, Track};
use crate::diag;
use crate::fsutil::now_secs as now;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// Résultat de l'écriture d'un album : son dossier, les pistes obtenues et celles en échec.
#[derive(Debug, Clone)]
pub struct DownloadedAlbum {
    pub dir: PathBuf,
    /// Pistes mp3 écrites sur le disque.
    pub saved: usize,
    /// Pistes en échec (flux vide ou illisible), « titre (cause) ». Vide : toutes les pistes ont été obtenues.
    pub failed: Vec<String>,
}

/// Téléchargement d'album interrompu à la demande de l'appelant (voir `download_album_with`) : rien n'a été écrit ni modifié.
/// À reconnaître par `error.downcast_ref::<DownloadCancelled>()`.
#[derive(Debug)]
pub struct DownloadCancelled;

impl std::fmt::Display for DownloadCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("téléchargement annulé")
    }
}

impl std::error::Error for DownloadCancelled {}

/// Dossier voisin de `dir` réservé à l'écriture ou à la sauvegarde (`.{nom}.part`, `.{nom}.old`). Le point de tête est ce qui le met à
/// l'abri des collisions : `sanitize` retire les points de tête, aucun album ne peut donc porter ce nom (un album « Foo.part » a pour
/// dossier `Foo.part`, jamais `.Foo.part`), alors que `Foo.part` collisionnerait avec le dossier temporaire de l'album « Foo ».
pub(super) fn sibling_for(dir: &Path, suffix: &str) -> PathBuf {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dir.with_file_name(format!(".{name}.{suffix}"))
}

/// Remplace `dir` par `staging` (le nouvel album complet). L'ancien contenu n'est supprimé qu'une fois le
/// nouveau en place ; si la mise en place échoue, l'ancien album est remis tel quel.
pub(super) fn swap_into_place(staging: &Path, dir: &Path) -> Result<()> {
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent)?;
    }
    if !dir.exists() {
        return fs::rename(staging, dir).with_context(|| format!("mise en place de {} impossible", dir.display()));
    }
    let backup = sibling_for(dir, "old");
    let _ = fs::remove_dir_all(&backup); // reste d'un échange interrompu
    fs::rename(dir, &backup).with_context(|| format!("{} n'a pas pu être mis de côté", dir.display()))?;
    if let Err(e) = fs::rename(staging, dir) {
        let _ = fs::rename(&backup, dir); // on remet l'ancien album
        return Err(e).with_context(|| format!("mise en place de {} impossible (ancien album conservé)", dir.display()));
    }
    let _ = fs::remove_dir_all(&backup);
    Ok(())
}

/// Dossier temporaire d'écriture d'un album (voir `sibling_for`) : supprimé à la destruction de la garde, que le téléchargement échoue,
/// soit annulé ou fait paniquer le fil, sauf après `disarm` (le dossier est alors en place). Seul ce dossier part : jamais un album
/// déjà présent.
struct Staging {
    path: PathBuf,
    armed: bool,
}

impl Staging {
    /// Crée le dossier vide `path` ; un reste d'un téléchargement interrompu est supprimé d'abord (on repart de zéro).
    fn create(path: PathBuf) -> Result<Self> {
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).with_context(|| format!("création de {} impossible", path.display()))?;
        Ok(Self { path, armed: true })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    /// Le dossier est en place (`swap_into_place` a réussi) : la destruction ne le supprime plus.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Télécharge un album en mp3 dans `<root>/<Artiste>/<Album>/` et met à jour l'index.
/// Renvoie le dossier créé. Les pistes en échec sont signalées mais n'empêchent pas
/// le téléchargement des autres.
pub fn download_album(album: &Album, root: &Path) -> Result<DownloadedAlbum> {
    download_album_with(album, root, &mut |_, _| true)
}

/// Comme `download_album`, avec un suivi : `progress(n, total)` est appelé avant chaque piste (`n` à partir de 1) et renvoie
/// `false` pour annuler. L'annulation supprime le dossier temporaire et renvoie `DownloadCancelled` : un album déjà présent et
/// l'index ne sont pas touchés. Une annulation demandée pendant la dernière piste n'est pas vue : l'album est alors terminé.
pub fn download_album_with(album: &Album, root: &Path, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<DownloadedAlbum> {
    let dir = album_dir_for(&album.info, root);
    // Tout est écrit dans un dossier temporaire voisin, puis mis en place d'un coup : une interruption
    // (disque plein, coupure) ne laisse jamais un album tronqué, et un album déjà téléchargé n'est
    // jamais touché tant que le nouveau n'est pas complet.
    let mut staging = Staging::create(sibling_for(&dir, "part"))?; // supprimé à la sortie, sauf mise en place réussie

    let mut ok = 0usize;
    let mut errors: Vec<String> = vec![];
    let mut tracks: Vec<Track> = vec![];
    for (i, t) in album.tracks.iter().enumerate() {
        if !progress(i + 1, album.tracks.len()) {
            return Err(anyhow::Error::new(DownloadCancelled));
        }
        let fname = format!("{:02} - {}.mp3", t.number, sanitize(&t.title));
        let dest = staging.path().join(&fname);
        match bandcamp::download(&t.stream_url) {
            Ok(bytes) if !bytes.is_empty() => {
                fs::write(&dest, &bytes).with_context(|| format!("écriture de {} impossible", dest.display()))?;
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
        bail!("aucune piste téléchargée pour « {} »{detail}", album.info.title);
    }
    // Un album déjà présent et plus complet n'est pas remplacé par une version incomplète.
    let existing = album_from_dir(&dir).map(|a| a.tracks.len()).unwrap_or(0);
    if existing > ok {
        bail!(
            "téléchargement incomplet ({ok}/{} pistes) : l'album déjà présent ({existing} pistes) est conservé{detail}",
            album.tracks.len()
        );
    }

    // Pochette locale (pour l'affichage hors ligne).
    if let Some(art) = &album.info.art_url {
        if art.starts_with("https://") {
            if let Ok(bytes) = bandcamp::download(art) {
                let _ = fs::write(staging.path().join("cover.jpg"), bytes);
            }
        }
    }

    // album.json : l'album complet (infos + pistes avec leurs fichiers locaux).
    let mut saved = album.clone();
    saved.tracks = tracks;
    fs::write(staging.path().join("album.json"), serde_json::to_vec_pretty(&saved)?).context("écriture de album.json impossible")?;
    swap_into_place(staging.path(), &dir)?;
    staging.disarm();

    // Index : page de l'album + page de chaque morceau pointent vers ce dossier.
    // (verrou tenu pendant tout le cycle : un autre téléchargement terminé en même temps ne doit pas écraser cette mise à jour)
    let _guard = crate::fsutil::store_lock();
    let mut idx = load_index_for_update(root)?;
    let entry = IndexEntry {
        dir: dir.clone(),
        title: album.info.title.clone(),
        artist: album.info.artist.clone(),
        at: now(),
        tracks: ok,
        expected: album.tracks.len(),
    };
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
        diag::report("téléchargement", format_args!("{} piste(s) en échec : {}", errors.len(), errors.join(" ; ")));
    }
    Ok(DownloadedAlbum { dir, saved: ok, failed: errors })
}
