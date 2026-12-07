//! Albums déjà téléchargés : relecture depuis le disque, liste de l'onglet Téléchargés, suppression, file réunie
//! de plusieurs albums et recherche du fichier local d'une piste.

use super::index::{load_index_for_update, save_index, shared_index, title_key, IndexEntry};
use super::paths::MAX_ALBUM_JSON_BYTES;
use crate::bandcamp::{is_https, Album, Track};
use crate::fsutil::{file_url, read_file_capped};
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Chemin relatif qui reste à l'intérieur du dossier de l'album.
pub(super) fn is_safe_relative(p: &Path) -> bool {
    use std::path::Component;
    p.is_relative() && p.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Reconstruit un album depuis son dossier téléchargé (`album.json` + fichiers locaux).
pub fn album_from_dir(dir: &Path) -> Result<Album> {
    let raw = read_file_capped(&dir.join("album.json"), MAX_ALBUM_JSON_BYTES, "album.json")
        .with_context(|| format!("{} : album.json inutilisable", dir.display()))?;
    let mut album: Album = serde_json::from_slice(&raw).context("album.json illisible")?;
    let mut tracks = vec![];
    for mut t in album.tracks {
        if let Some(f) = &t.local_file {
            // album.json est un fichier ordinaire (modifiable) : jamais de chemin absolu ni de `..`.
            if !is_safe_relative(f) {
                continue;
            }
            let p = dir.join(f);
            if p.exists() {
                t.local_file = Some(p);
                tracks.push(t);
            }
        }
    }
    if tracks.is_empty() {
        bail!("aucune piste sur disque dans {}", dir.display());
    }
    album.tracks = tracks;
    // Pochette locale prioritaire pour l'affichage hors ligne.
    let cover = dir.join("cover.jpg");
    if cover.exists() {
        let u = file_url(&cover);
        album.info.art_url = Some(u.clone());
        for t in &mut album.tracks {
            t.art_url = Some(u.clone());
        }
    }
    Ok(album)
}

/// Si `page_url` a déjà été téléchargé dans `root`, renvoie l'album relu depuis le disque.
pub fn try_load_album(page_url: &str, root: &Path) -> Option<Album> {
    let entry = shared_index(root).albums.get(page_url)?.clone();
    album_from_dir(&entry.dir).ok()
}

/// Comme `try_load_album`, dans la première des `roots` (en général `offline_roots()`) qui contient `page_url` : l'album relu depuis le
/// disque, avec la racine qui l'a fourni. Un album resté dans l'ancien dossier de téléchargement est donc retrouvé ; si deux racines
/// le contiennent, celle passée en premier l'emporte.
pub fn try_load_album_in_roots<'a>(page_url: &str, roots: &'a [PathBuf]) -> Option<(Album, &'a Path)> {
    roots.iter().find_map(|root| try_load_album(page_url, root).map(|album| (album, root.as_path())))
}

/// Un album téléchargé, tel que listé dans l'onglet Téléchargés.
#[derive(Debug, Clone)]
pub struct OfflineAlbum {
    pub page_url: String,
    pub dir: PathBuf,
    pub title: String,
    pub artist: String,
    /// Pistes obtenues (écrites sur le disque).
    pub tracks: usize,
    /// Pistes annoncées par la page au téléchargement ; 0 si on ne le sait pas (voir `IndexEntry::expected`).
    pub expected: usize,
    /// Place prise sur le disque par les fichiers du dossier de l'album (octets).
    pub bytes: u64,
    /// Date du téléchargement (secondes Unix, d'après l'index).
    pub at: u64,
    /// Pochette locale (`file://…/cover.jpg`), si le dossier en contient une.
    pub cover_url: Option<String>,
}

impl OfflineAlbum {
    /// Téléchargé en partie : la page annonçait plus de pistes qu'il n'en a été obtenu. Faux quand on ne sait pas
    /// combien en attendre (album téléchargé avant l'enregistrement de ce nombre).
    pub fn is_partial(&self) -> bool {
        self.expected > self.tracks
    }
}

/// Place prise par les fichiers du dossier `dir` (un album est à plat : pistes, pochette, `album.json`). Illisible : 0.
fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    entries.filter_map(|e| e.ok()?.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

/// Range les albums pour l'affichage, par artiste (nom plié par `text::fold`, comme le regroupement de l'interface : les albums
/// d'un artiste se suivent). `recent_first` faux : artistes de A à Z, albums par titre. Vrai : l'artiste dont un album a été
/// téléchargé le plus récemment d'abord, et ses albums du plus récent au plus ancien.
pub fn sort_albums(albums: &mut [OfflineAlbum], recent_first: bool) {
    if !recent_first {
        albums.sort_by_cached_key(|a| (crate::text::fold(&a.artist), a.title.to_lowercase(), a.dir.clone()));
        return;
    }
    let mut newest: HashMap<String, u64> = HashMap::new();
    for a in albums.iter() {
        let at = newest.entry(crate::text::fold(&a.artist)).or_insert(0);
        *at = (*at).max(a.at);
    }
    albums.sort_by_cached_key(|a| {
        let artist = crate::text::fold(&a.artist);
        let latest = newest.get(&artist).copied().unwrap_or(0);
        (std::cmp::Reverse(latest), artist, std::cmp::Reverse(a.at), a.title.to_lowercase(), a.dir.clone())
    });
}

/// Rang d'une page d'index pour choisir celle qui représente un album : la page de l'album d'abord (pas celle d'un
/// morceau), puis l'ordre alphabétique pour que le choix soit stable d'un appel à l'autre.
fn page_rank(url: &str) -> (bool, &str) {
    (crate::bandcamp::page_kind(url) != Some(crate::bandcamp::ItemKind::Album), url)
}

/// Albums téléchargés dans les `roots` (index de chaque racine), triés par artiste puis par titre (`sort_albums`).
/// Les entrées dont le dossier a disparu ou n'a plus d'album.json sont ignorées ; un même dossier
/// n'apparaît qu'une fois (album téléchargé via la page de l'album et via celle d'un morceau), avec pour
/// `page_url` la page de l'album si l'index la connaît.
pub fn list_albums(roots: &[PathBuf]) -> Vec<OfflineAlbum> {
    let mut seen = HashSet::new();
    let mut out = vec![];
    for root in roots {
        let idx = shared_index(root);
        // L'index a une entrée par page (album + chaque morceau) : on les regroupe par dossier. Garder « la première
        // vue » dépendrait de l'ordre de la table, qui change d'une lecture à l'autre.
        let mut by_dir: HashMap<&Path, (&String, &IndexEntry)> = HashMap::new();
        for (url, e) in &idx.albums {
            by_dir
                .entry(e.dir.as_path())
                .and_modify(|cur| {
                    if page_rank(url) < page_rank(cur.0) {
                        *cur = (url, e);
                    }
                })
                .or_insert((url, e));
        }
        for (url, e) in by_dir.into_values() {
            if !seen.insert(e.dir.clone()) || !e.dir.join("album.json").is_file() {
                continue;
            }
            let cover = e.dir.join("cover.jpg");
            let cover_url = cover.is_file().then(|| file_url(&cover));
            out.push(OfflineAlbum {
                page_url: url.clone(),
                dir: e.dir.clone(),
                title: e.title.clone(),
                artist: e.artist.clone(),
                tracks: e.tracks,
                expected: e.expected,
                bytes: dir_bytes(&e.dir),
                at: e.at,
                cover_url,
            });
        }
    }
    sort_albums(&mut out, false);
    out
}

/// Supprime du disque l'album téléchargé dans `dir` (dossier, pistes, pochette) et ses entrées dans l'index de chaque racine.
/// Garde-fous : `dir` doit être **strictement à l'intérieur** d'une des `roots` et contenir un `album.json`
/// (un index corrompu ne doit jamais pouvoir faire effacer un autre dossier).
pub fn delete_album(dir: &Path, roots: &[PathBuf]) -> Result<()> {
    if dir.exists() {
        let canon = dir.canonicalize().with_context(|| format!("{} illisible", dir.display()))?;
        let inside = roots.iter().filter_map(|r| r.canonicalize().ok()).any(|r| canon != r && canon.starts_with(&r));
        if !inside {
            bail!("{} n'est pas dans un dossier de téléchargement : suppression refusée", dir.display());
        }
        if !canon.join("album.json").is_file() {
            bail!("{} ne ressemble pas à un album téléchargé (album.json absent) : suppression refusée", dir.display());
        }
        fs::remove_dir_all(&canon).with_context(|| format!("suppression de {} impossible", dir.display()))?;
    }
    let _guard = crate::fsutil::store_lock();
    for root in roots {
        let mut idx = load_index_for_update(root)?;
        let before = idx.albums.len();
        idx.albums.retain(|_, e| e.dir != dir);
        if idx.albums.len() != before {
            save_index(root, &idx)?;
        }
    }
    Ok(())
}

/// Supprime plusieurs albums (tous ceux d'un artiste) : chaque dossier passe par les garde-fous de `delete_album`, et un
/// échec n'interrompt pas les suivants. Renvoie le nombre d'albums supprimés et les erreurs rencontrées. Le dossier de
/// l'artiste est retiré à son tour s'il est alors vide et strictement à l'intérieur d'une racine.
pub fn delete_albums(dirs: &[PathBuf], roots: &[PathBuf]) -> (usize, Vec<String>) {
    let (mut deleted, mut errors) = (0, vec![]);
    for dir in dirs {
        match delete_album(dir, roots) {
            Ok(()) => deleted += 1,
            Err(e) => errors.push(format!("{e:#}")),
        }
    }
    let canon_roots: Vec<PathBuf> = roots.iter().filter_map(|r| r.canonicalize().ok()).collect();
    let mut parents: Vec<&Path> = dirs.iter().filter_map(|d| d.parent()).collect();
    parents.sort();
    parents.dedup();
    for parent in parents {
        let Ok(p) = parent.canonicalize() else { continue };
        if canon_roots.iter().any(|r| p != *r && p.starts_with(r)) {
            let _ = fs::remove_dir(&p); // échoue s'il reste des fichiers : le dossier est alors laissé tel quel
        }
    }
    (deleted, errors)
}

/// Réunit plusieurs albums en une seule file (lecture de « tous les albums d'un artiste ») :
/// en-tête au nom de `title`, pistes renumérotées à la suite. L'en-tête réuni n'a pas de page d'origine
/// (`info.url` est vide, comme pour une playlist), mais chaque piste garde l'adresse de son propre album
/// (`album_url`) : l'interface s'en sert pour que l'en-tête (♥, « + », téléchargement) suive l'album
/// de la piste en cours de lecture.
pub fn combine_albums(title: &str, albums: Vec<Album>) -> Option<Album> {
    let mut it = albums.into_iter();
    let first = it.next()?;
    let mut info = first.info.clone();
    let mut tracks = Vec::new();
    for mut a in std::iter::once(first).chain(it) {
        let page = a.info.url.clone();
        for t in &mut a.tracks {
            if t.album_url.is_none() && is_https(&page) {
                t.album_url = Some(page.clone());
            }
        }
        tracks.extend(a.tracks);
    }
    for (i, t) in tracks.iter_mut().enumerate() {
        t.number = i as u32 + 1;
    }
    info.url = String::new();
    info.page_album_url = None;
    info.title = title.to_string();
    info.release = None;
    info.tags = vec![];
    info.about = None;
    info.credits = None;
    info.track_count = tracks.len();
    info.duration_secs = tracks.iter().map(|t| t.duration_secs).sum();
    Some(Album { info, tracks })
}

/// Cherche sur disque (index des téléchargements) le fichier mp3 d'une piste chargée depuis le réseau.
///
/// Utilisée à la lecture, avant le réseau : l'album peut avoir été téléchargé
/// alors que la file vient d'un clic en ligne (donc sans `local_file`). Un album est retenu si l'une des
/// pages de la piste figure dans l'index, ou si son titre est celui de l'album de la piste ; la piste est
/// ensuite retrouvée par titre (puis par numéro quand l'album a été identifié par son adresse).
pub fn find_local_track(t: &Track, roots: &[PathBuf]) -> Option<PathBuf> {
    let norm = |s: &str| s.trim().to_lowercase();
    let (want_album, want_title) = (title_key(&t.album), norm(&t.title));
    for root in roots {
        let idx = shared_index(root);
        // Dossiers candidats, chacun examiné une seule fois (l'index a une entrée par page : un même dossier y figure plusieurs fois).
        // D'abord ceux des pages de la piste (recherche directe : la piste est alors aussi retrouvée par son numéro), puis ceux dont le
        // titre d'album est celui de la piste (table inverse `Index::by_title` : par titre seulement). Pas de parcours de l'index.
        let mut candidates: Vec<(&Path, bool)> = Vec::new();
        for page in [t.url.as_deref(), t.album_url.as_deref()].into_iter().flatten() {
            if let Some(entry) = idx.albums.get(page) {
                let dir = entry.dir.as_path();
                if !candidates.iter().any(|(d, _)| *d == dir) {
                    candidates.push((dir, true));
                }
            }
        }
        if !want_album.is_empty() {
            for dir in idx.by_title.get(&want_album).into_iter().flatten() {
                if !candidates.iter().any(|(d, _)| *d == dir.as_path()) {
                    candidates.push((dir.as_path(), false));
                }
            }
        }
        for (dir, by_url) in candidates {
            let Ok(album) = album_from_dir(dir) else { continue };
            let found = album.tracks.iter().find(|x| norm(&x.title) == want_title).or_else(|| {
                if by_url {
                    album.tracks.iter().find(|x| x.number == t.number)
                } else {
                    None
                }
            });
            if let Some(f) = found.and_then(|x| x.local_file.clone()) {
                return Some(f);
            }
        }
    }
    None
}
