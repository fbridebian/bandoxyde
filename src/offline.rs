//! Téléchargement hors ligne : un album est enregistré en mp3 dans un répertoire
//! dédié (`~/.local/share/bandoxyde/music` par défaut, ou un dossier choisi), sous la forme
//! `<root>/<Artiste>/<Album>/NN - Titre.mp3` + `cover.jpg` + `album.json` (infos complètes).
//!
//! Un index `<root>/index.json` associe les URL de page (album **et** chaque morceau)
//! au dossier téléchargé : quand on sélectionne une telle URL, les pistes sont lues
//! depuis le disque (`Track::local_file`), sans réseau.

use crate::bandcamp::{self, Album, Track};
use crate::fsutil::now_secs as now;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::SystemTime;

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
const MAX_NAME_BYTES: usize = 200;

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
fn dir_is_album(dir: &Path, info: &bandcamp::AlbumInfo) -> bool {
    let Ok(raw) = fs::read(dir.join("album.json")) else { return false };
    let Ok(saved) = serde_json::from_slice::<Album>(&raw) else { return false };
    let mine = [Some(info.url.as_str()), info.page_album_url.as_deref()];
    let theirs = [Some(saved.info.url.as_str()), saved.info.page_album_url.as_deref()];
    mine.iter().flatten().any(|m| theirs.iter().flatten().any(|t| t == m))
}

/// Dossier d'un album : `<root>/<Artiste>/<Album>`, suffixé « (2) », « (3) »… si ce nom est déjà pris par un
/// AUTRE album (deux noms différents peuvent devenir identiques une fois nettoyés : « AC/DC » et « AC:DC »,
/// ou deux sorties du même titre). Un album déjà téléchargé retrouve toujours son propre dossier.
pub fn album_dir_for(info: &bandcamp::AlbumInfo, root: &Path) -> PathBuf {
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

/// Remplace `dir` par `staging` (le nouvel album complet). L'ancien contenu n'est supprimé qu'une fois le
/// nouveau en place ; si la mise en place échoue, l'ancien album est remis tel quel.
fn swap_into_place(staging: &Path, dir: &Path) -> Result<()> {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexEntry {
    pub dir: PathBuf,
    pub title: String,
    pub artist: String,
    pub at: u64,
    pub tracks: usize,
}

/// Index des téléchargements : URL de page (album ou morceau) -> dossier.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Index {
    #[serde(default)]
    pub albums: HashMap<String, IndexEntry>,
}

fn index_path(root: &Path) -> PathBuf {
    root.join("index.json")
}

pub fn load_index(root: &Path) -> Index {
    // Absent ou illisible : index vide (un prochain téléchargement le réécrira).
    fs::read(index_path(root)).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
}

fn save_index(root: &Path, idx: &Index) -> Result<()> {
    fs::create_dir_all(root)?;
    // écriture atomique 0600 (tmp unique : téléchargements concurrents possibles)
    crate::fsutil::write_atomic_private(&index_path(root), &serde_json::to_vec_pretty(idx)?)?;
    index_cache().remove(root); // la copie en mémoire est périmée
    Ok(())
}

/// Empreinte du fichier d'index (date de modification + taille) : change dès qu'il est réécrit, par ce processus ou un autre.
type IndexStamp = (SystemTime, u64);
type CachedIndex = (IndexStamp, Arc<Index>);
static INDEX_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedIndex>>> = OnceLock::new();

fn index_cache() -> MutexGuard<'static, HashMap<PathBuf, CachedIndex>> {
    INDEX_CACHE.get_or_init(Default::default).lock().unwrap_or_else(PoisonError::into_inner)
}

fn index_stamp(root: &Path) -> Option<IndexStamp> {
    let m = fs::metadata(index_path(root)).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Index en lecture seule, gardé en mémoire et relu seulement si le fichier a changé. La lecture d'une piste, le
/// préchargement et la boucle des téléchargements par lots le consultent très souvent : sans cela, chaque appel
/// relit et reparse tout `index.json`. Pour modifier l'index, utiliser `load_index` (copie à soi) sous `store_lock`.
pub fn shared_index(root: &Path) -> Arc<Index> {
    let Some(stamp) = index_stamp(root) else {
        index_cache().remove(root); // fichier absent : index vide, rien à garder
        return Arc::new(Index::default());
    };
    if let Some((cached_stamp, idx)) = index_cache().get(root) {
        if *cached_stamp == stamp {
            return idx.clone();
        }
    }
    // Lecture hors verrou. L'empreinte a été prise avant : si le fichier change entre-temps, elle sera
    // différente au prochain appel et l'index sera relu (jamais l'inverse).
    let idx = Arc::new(load_index(root));
    index_cache().insert(root.to_path_buf(), (stamp, idx.clone()));
    idx
}

/// Vrai si cette URL de page a déjà été téléchargée dans `root`.
pub fn is_downloaded(page_url: &str, root: &Path) -> bool {
    shared_index(root).albums.contains_key(page_url)
}

/// Dossier dans lequel cette URL de page a été téléchargée dans `root` (d'après l'index), s'il y en a un.
pub fn downloaded_dir(page_url: &str, root: &Path) -> Option<PathBuf> {
    shared_index(root).albums.get(page_url).map(|e| e.dir.clone())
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

/// Reconstruit un album depuis son dossier téléchargé (`album.json` + fichiers locaux).
/// Chemin relatif qui reste à l'intérieur du dossier de l'album.
fn is_safe_relative(p: &Path) -> bool {
    use std::path::Component;
    p.is_relative() && p.components().all(|c| matches!(c, Component::Normal(_)))
}

pub fn album_from_dir(dir: &Path) -> Result<Album> {
    let raw = fs::read(dir.join("album.json")).with_context(|| format!("{} sans album.json", dir.display()))?;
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
        let u = format!("file://{}", cover.display());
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

/// Un album téléchargé, tel que listé dans l'onglet Local.
#[derive(Debug, Clone)]
pub struct LocalAlbum {
    pub page_url: String,
    pub dir: PathBuf,
    pub title: String,
    pub artist: String,
    pub tracks: usize,
    /// Pochette locale (`file://…/cover.jpg`), si le dossier en contient une.
    pub cover_url: Option<String>,
}

/// Rang d'une page d'index pour choisir celle qui représente un album : la page de l'album d'abord (pas celle d'un
/// morceau), puis l'ordre alphabétique pour que le choix soit stable d'un appel à l'autre.
fn page_rank(url: &str) -> (bool, &str) {
    (crate::local::page_kind(url) != Some(crate::local::EntryKind::Album), url)
}

/// Albums téléchargés dans les `roots` (index de chaque racine), triés par artiste puis par titre.
/// Les entrées dont le dossier a disparu ou n'a plus d'album.json sont ignorées ; un même dossier
/// n'apparaît qu'une fois (album téléchargé via la page de l'album et via celle d'un morceau), avec pour
/// `page_url` la page de l'album si l'index la connaît.
pub fn list_albums(roots: &[PathBuf]) -> Vec<LocalAlbum> {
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
            let cover_url = cover.is_file().then(|| format!("file://{}", cover.display()));
            out.push(LocalAlbum {
                page_url: url.clone(),
                dir: e.dir.clone(),
                title: e.title.clone(),
                artist: e.artist.clone(),
                tracks: e.tracks,
                cover_url,
            });
        }
    }
    out.sort_by_key(|a| (a.artist.to_lowercase(), a.title.to_lowercase(), a.dir.clone()));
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
        let mut idx = load_index(root);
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
            if t.album_url.is_none() && page.starts_with("https://") {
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

/// Vrai si `title`, une fois rogné et passé en minuscules, vaut `want` (déjà rogné et en minuscules). Sans allocation
/// pour les titres ASCII, cas de loin le plus courant : `find_local_track` l'appelle pour chaque entrée de l'index.
fn same_title(title: &str, want: &str) -> bool {
    if title.is_ascii() {
        title.trim().eq_ignore_ascii_case(want)
    } else {
        title.trim().to_lowercase() == want
    }
}

/// Cherche sur disque (index des téléchargements) le fichier mp3 d'une piste chargée depuis le réseau.
///
/// Utilisée à la lecture, avant le réseau : l'album peut avoir été téléchargé
/// alors que la file vient d'un clic en ligne (donc sans `local_file`). Un album est retenu si l'une des
/// pages de la piste figure dans l'index, ou si son titre est celui de l'album de la piste ; la piste est
/// ensuite retrouvée par titre (puis par numéro quand l'album a été identifié par son adresse).
pub fn find_local_track(t: &Track, roots: &[PathBuf]) -> Option<PathBuf> {
    let norm = |s: &str| s.trim().to_lowercase();
    let pages: Vec<&str> = [t.url.as_deref(), t.album_url.as_deref()].into_iter().flatten().collect();
    let (want_album, want_title) = (norm(&t.album), norm(&t.title));
    for root in roots {
        let idx = shared_index(root);
        // L'index a une entrée par page (album + chaque morceau) : un même dossier y figure plusieurs fois.
        // Chaque dossier n'est examiné, et son album.json lu, qu'une seule fois. Il l'est de nouveau seulement si une clé
        // qui est une page de la piste apporte le repli par numéro que les clés « par titre » n'ont pas.
        let mut albums: HashMap<&Path, Option<Album>> = HashMap::new();
        let mut with_number: HashMap<&Path, bool> = HashMap::new();
        for (key, entry) in &idx.albums {
            let by_url = pages.contains(&key.as_str());
            if !by_url && (want_album.is_empty() || !same_title(&entry.title, &want_album)) {
                continue;
            }
            let dir = entry.dir.as_path();
            if with_number.get(dir).is_some_and(|&n| n || !by_url) {
                continue;
            }
            with_number.insert(dir, by_url);
            let Some(album) = albums.entry(dir).or_insert_with(|| album_from_dir(dir).ok()).as_ref() else { continue };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::{AlbumInfo, Release};

    fn temp_root() -> PathBuf {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-offline-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize("AC/DC: Live?"), "AC_DC_ Live_");
        assert_eq!(sanitize("  .."), "sans-nom");
        assert_eq!(sanitize("ok"), "ok");
        assert!(sanitize(&"a".repeat(200)).chars().count() <= 80);
    }

    fn sample_album(page_url: &str) -> Album {
        let mk = |n: u32, title: &str| Track {
            number: n,
            title: title.into(),
            artist: "Noah".into(),
            album: "Lacunae".into(),
            duration_secs: 60.0,
            stream_url: format!("https://t4.bcbits.com/stream/x/{n}"),
            quality: "mp3-128".into(),
            url: Some(format!("https://noah390.bandcamp.com/track/{}", title.to_lowercase())),
            art_url: Some("https://f4.bcbits.com/img/a1_9.jpg".into()),
            album_url: None,
            local_file: None,
        };
        Album {
            info: AlbumInfo {
                url: page_url.into(),
                title: "Lacunae".into(),
                artist: "Noah".into(),
                release: Some(Release { day: 1, month: 2, year: 2023 }),
                tags: vec!["ambient".into()],
                about: Some("Un album calme.".into()),
                credits: None,
                art_url: Some("https://f4.bcbits.com/img/a1_10.jpg".into()),
                page_album_url: Some("https://noah390.bandcamp.com/album/lacunae".into()),
                track_count: 2,
                duration_secs: 120.0,
            },
            tracks: vec![mk(1, "Lacunae"), mk(2, "Drifting")],
        }
    }

    #[test]
    fn index_roundtrip_and_album_from_dir() {
        let root = temp_root();
        let album = sample_album("https://noah390.bandcamp.com/album/lacunae");
        let dir = album_dir_for(&album.info, &root);
        fs::create_dir_all(&dir).unwrap();
        // Simule un téléchargement : fichiers + album.json + pochette.
        let mut saved = album.clone();
        for t in &mut saved.tracks {
            let f = format!("{:02} - {}.mp3", t.number, t.title);
            fs::write(dir.join(&f), b"ID3fake").unwrap();
            t.local_file = Some(PathBuf::from(f));
            t.quality = "local".into();
        }
        fs::write(dir.join("album.json"), serde_json::to_vec_pretty(&saved).unwrap()).unwrap();
        fs::write(dir.join("cover.jpg"), b"jpeg").unwrap();
        let mut idx = Index::default();
        idx.albums.insert(
            album.info.url.clone(),
            IndexEntry { dir: dir.clone(), title: "Lacunae".into(), artist: "Noah".into(), at: 1, tracks: 2 },
        );
        save_index(&root, &idx).unwrap();

        // L'index relu depuis le disque retrouve le dossier.
        assert!(is_downloaded("https://noah390.bandcamp.com/album/lacunae", &root));
        assert!(!is_downloaded("https://x.bandcamp.com/album/autre", &root));
        assert_eq!(downloaded_dir("https://noah390.bandcamp.com/album/lacunae", &root), Some(dir.clone()));
        assert_eq!(downloaded_dir("https://x.bandcamp.com/album/autre", &root), None);
        let loaded = try_load_album("https://noah390.bandcamp.com/album/lacunae", &root).unwrap();
        assert_eq!(loaded.info.title, "Lacunae");
        assert_eq!(loaded.info.release, Some(Release { day: 1, month: 2, year: 2023 }));
        assert_eq!(loaded.tracks.len(), 2);
        assert!(loaded.tracks[0].local_file.as_ref().unwrap().is_absolute());
        assert!(loaded.tracks[0].local_file.as_ref().unwrap().exists());
        assert!(loaded.tracks[0].stream_url.starts_with("https://")); // conservée mais inutilisée
        assert_eq!(loaded.tracks[0].quality, "local");
        // Pochette locale en file://.
        assert!(loaded.info.art_url.as_deref().unwrap().starts_with("file://"));
        assert!(loaded.tracks[0].art_url.as_deref().unwrap().starts_with("file://"));
        // Repli à la lecture : une piste « réseau » (sans local_file) retrouve son fichier sur disque.
        let roots = vec![root.clone()];
        let mut net = album.tracks[1].clone(); // pas de local_file, album_url None, url = page du morceau
        assert!(net.local_file.is_none());
        let p = find_local_track(&net, &roots).expect("repli par titre d'album");
        assert!(p.exists() && p.to_string_lossy().contains("02 - "));
        net.title = "Autre titre".into();
        assert!(find_local_track(&net, &roots).is_none()); // titre inconnu, album identifié par son titre seulement
        net.album_url = Some("https://noah390.bandcamp.com/album/lacunae".into());
        assert!(find_local_track(&net, &roots).is_some()); // par adresse d'album : repli par numéro
        net.album = "Ailleurs".into();
        net.album_url = None;
        assert!(find_local_track(&net, &roots).is_none());
        // Plusieurs albums réunis en une file.
        let both = combine_albums("Noah", vec![loaded.clone(), loaded.clone()]).unwrap();
        assert_eq!(both.tracks.len(), 4);
        assert_eq!(both.tracks.iter().map(|t| t.number).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        assert!(both.info.url.is_empty() && both.info.title == "Noah" && both.info.track_count == 4);
        // Chaque piste garde la page de son album : l'en-tête peut suivre l'album en cours de lecture.
        assert!(both.tracks.iter().all(|t| t.album_url.as_deref() == Some(loaded.info.url.as_str())));
        assert!(combine_albums("x", vec![]).is_none());
        // Liste des albums téléchargés (onglet Local).
        let listed = list_albums(&roots);
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].artist.as_str(), listed[0].title.as_str(), listed[0].tracks), ("Noah", "Lacunae", 2));
        assert!(listed[0].cover_url.as_deref().unwrap().ends_with("/cover.jpg"));
        // Dossier sans album.json = None, pas de panic.
        assert!(try_load_album("https://noah390.bandcamp.com/album/lacunae", &root).is_some());
        let empty = temp_root().join("x");
        fs::create_dir_all(&empty).unwrap();
        assert!(album_from_dir(&empty).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn live_download_and_offline_play() {
        // Réseau requis (ignoré par défaut) : télécharge un single (~3 Mo) puis relit depuis le disque.
        let root = temp_root();
        let url = "https://noah390.bandcamp.com/track/lacunae";
        let album = bandcamp::fetch_album_auth(url, None).unwrap();
        let dir = download_album(&album, &root).unwrap();
        assert!(dir.join("album.json").exists());
        assert!(is_downloaded(url, &root));
        assert!(is_downloaded("https://noah390.bandcamp.com/album/lacunae", &root)); // page de l'album aussi indexée
        let loaded = try_load_album(url, &root).unwrap();
        assert_eq!(loaded.tracks.len(), 1);
        let p = loaded.tracks[0].local_file.clone().unwrap();
        assert!(p.exists());
        assert!(fs::metadata(&p).unwrap().len() > 100_000); // vrai mp3
        let _ = fs::remove_dir_all(&root);
    }

    /// Dossier temporaire propre à chaque test (les tests s'exécutent en parallèle).
    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bandoxyde-offline-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn info(url: &str, artist: &str, title: &str) -> AlbumInfo {
        AlbumInfo { url: url.into(), artist: artist.into(), title: title.into(), ..Default::default() }
    }

    /// Simule un album déjà téléchargé dans `dir` (album.json + une piste).
    fn fake_downloaded(dir: &Path, url: &str, artist: &str, title: &str) {
        fs::create_dir_all(dir).unwrap();
        let mut a = sample_album(url);
        a.info = info(url, artist, title);
        a.info.page_album_url = None;
        a.tracks.truncate(1);
        a.tracks[0].local_file = Some(PathBuf::from("01 - x.mp3"));
        fs::write(dir.join("01 - x.mp3"), b"ID3").unwrap();
        fs::write(dir.join("album.json"), serde_json::to_vec_pretty(&a).unwrap()).unwrap();
    }

    #[test]
    fn shared_index_follows_the_file() {
        let root = tmp("shared-index");
        assert!(shared_index(&root).albums.is_empty()); // pas de fichier : index vide
        let entry = IndexEntry { dir: root.join("a"), title: "T".into(), artist: "A".into(), at: 1, tracks: 1 };
        let mut idx = Index::default();
        idx.albums.insert("u1".into(), entry.clone());
        save_index(&root, &idx).unwrap();
        assert!(shared_index(&root).albums.contains_key("u1")); // écriture vue tout de suite
        assert!(Arc::ptr_eq(&shared_index(&root), &shared_index(&root)), "pas de relecture tant que le fichier ne change pas");
        idx.albums.insert("u2".into(), entry);
        save_index(&root, &idx).unwrap();
        assert!(shared_index(&root).albums.contains_key("u2"));
        fs::remove_file(root.join("index.json")).unwrap();
        assert!(shared_index(&root).albums.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn find_local_track_with_several_index_keys_per_album() {
        let root = tmp("several-keys");
        let dir = root.join("Noah").join("Lacunae");
        fake_downloaded(&dir, "https://noah390.bandcamp.com/album/lacunae", "Noah", "Lacunae");
        let entry = IndexEntry { dir: dir.clone(), title: "Lacunae".into(), artist: "Noah".into(), at: 1, tracks: 1 };
        let mut idx = Index::default();
        // Le même dossier sous plusieurs clés : page de l'album et pages de morceaux.
        for key in [
            "https://noah390.bandcamp.com/album/lacunae",
            "https://noah390.bandcamp.com/track/lacunae",
            "https://noah390.bandcamp.com/track/autre",
        ] {
            idx.albums.insert(key.into(), entry.clone());
        }
        let roots = vec![root.clone()];
        // Titre inconnu : la piste est retrouvée par son numéro grâce à l'adresse de SA page, quel que soit l'ordre
        // dans lequel la table d'index est parcourue (clé « par titre » vue avant ou après la clé « par adresse »).
        let mut net = sample_album("https://noah390.bandcamp.com/album/lacunae").tracks[0].clone();
        net.title = "Titre inconnu".into();
        net.url = Some("https://noah390.bandcamp.com/track/lacunae".into());
        for _ in 0..20 {
            // Chaque relecture de l'index construit une table à l'ordre d'itération différent.
            save_index(&root, &idx).unwrap();
            assert!(find_local_track(&net, &roots).is_some());
        }
        // Ni titre, ni page, ni album connus : rien.
        net.url = None;
        net.album = "Ailleurs".into();
        assert!(find_local_track(&net, &roots).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn list_albums_prefers_the_album_page() {
        let root = tmp("list-page-url");
        let dir = root.join("Noah").join("Lacunae");
        fake_downloaded(&dir, "https://noah390.bandcamp.com/album/lacunae", "Noah", "Lacunae");
        let entry = IndexEntry { dir: dir.clone(), title: "Lacunae".into(), artist: "Noah".into(), at: 1, tracks: 1 };
        let mut idx = Index::default();
        for key in [
            "https://noah390.bandcamp.com/track/zzz",
            "https://noah390.bandcamp.com/album/lacunae",
            "https://noah390.bandcamp.com/track/aaa",
        ] {
            idx.albums.insert(key.into(), entry.clone());
        }
        for _ in 0..20 {
            // Chaque relecture construit une table à l'ordre d'itération différent.
            save_index(&root, &idx).unwrap();
            let listed = list_albums(std::slice::from_ref(&root));
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].page_url, "https://noah390.bandcamp.com/album/lacunae");
        }
        // Sans page d'album connue : la première par ordre alphabétique, toujours la même.
        idx.albums.remove("https://noah390.bandcamp.com/album/lacunae");
        for _ in 0..20 {
            save_index(&root, &idx).unwrap();
            assert_eq!(list_albums(std::slice::from_ref(&root))[0].page_url, "https://noah390.bandcamp.com/track/aaa");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn names_are_capped_in_bytes_not_characters() {
        // 80 émojis = 320 octets : dépasserait les 255 octets d'un nom de fichier.
        let long = "🎵".repeat(80);
        let s = sanitize(&long);
        assert!(s.len() <= MAX_NAME_BYTES, "{} octets", s.len());
        assert!(!s.is_empty() && s.chars().all(|c| c == '🎵'), "aucun caractère coupé en deux");
        // Même chose avec des caractères sur 3 octets.
        assert!(sanitize(&"酒".repeat(80)).len() <= MAX_NAME_BYTES);
        // Le nom de fichier complet, avec son préfixe, son extension et le suffixe du fichier temporaire, tient.
        let file = format!("{:02} - {}.mp3", 12, s);
        assert!(file.len() + 8 <= 255, "{} octets", file.len());
        // Les noms ordinaires ne changent pas.
        assert_eq!(sanitize("Resurrection Song"), "Resurrection Song");
    }

    #[test]
    fn different_albums_never_share_a_directory() {
        let root = tmp("collision");
        let a = info("https://x.bandcamp.com/album/a", "AC/DC", "Live");
        let b = info("https://y.bandcamp.com/album/b", "AC:DC", "Live"); // même nom une fois nettoyé
        let dir_a = album_dir_for(&a, &root);
        assert_eq!(dir_a, album_dir_for(&b, &root), "libre : même chemin");
        fake_downloaded(&dir_a, &a.url, "AC/DC", "Live");
        // L'album A retrouve SON dossier ; l'album B reçoit un autre dossier.
        assert_eq!(album_dir_for(&a, &root), dir_a);
        let dir_b = album_dir_for(&b, &root);
        assert_ne!(dir_b, dir_a);
        assert!(dir_b.file_name().unwrap().to_string_lossy().ends_with("(2)"));
        fake_downloaded(&dir_b, &b.url, "AC:DC", "Live");
        assert_eq!(album_dir_for(&b, &root), dir_b, "B retrouve aussi son dossier");
        // Un dossier existant sans album.json (étranger) n'est jamais réutilisé.
        let foreign = root.join("Inconnu").join("Disque");
        fs::create_dir_all(&foreign).unwrap();
        fs::write(foreign.join("note.txt"), b"mine").unwrap();
        let c = info("https://z.bandcamp.com/album/c", "Inconnu", "Disque");
        assert_ne!(album_dir_for(&c, &root), foreign);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn swap_replaces_old_album_only_when_new_one_is_in_place() {
        let root = tmp("swap");
        let dir = root.join("Artiste").join("Album");
        let staging = root.join("Artiste").join("Album.part");
        fake_downloaded(&dir, "https://x.bandcamp.com/album/a", "Artiste", "Album");
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("nouveau.txt"), b"neuf").unwrap();
        swap_into_place(&staging, &dir).unwrap();
        assert!(dir.join("nouveau.txt").exists(), "le nouvel album est en place");
        assert!(!dir.join("album.json").exists(), "l'ancien contenu a été remplacé");
        assert!(!staging.exists() && !root.join("Artiste").join("Album.old").exists(), "pas de reste");

        // Échec de la mise en place (le dossier temporaire n'existe pas) : l'ancien album est intact.
        fake_downloaded(&root.join("B").join("Album"), "https://y.bandcamp.com/album/b", "B", "Album");
        let missing = root.join("B").join("Album.part");
        assert!(swap_into_place(&missing, &root.join("B").join("Album")).is_err());
        assert!(root.join("B").join("Album").join("album.json").exists(), "l'ancien album est conservé");
        assert!(root.join("B").join("Album").join("01 - x.mp3").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn album_json_cannot_point_outside_its_folder() {
        let root = tmp("paths");
        let dir = root.join("A").join("B");
        fake_downloaded(&dir, "https://x.bandcamp.com/album/a", "A", "B");
        // album.json modifié à la main : un chemin absolu et un chemin avec `..`.
        let secret = root.join("secret.mp3");
        fs::write(&secret, b"ID3").unwrap();
        let mut a: Album = serde_json::from_slice(&fs::read(dir.join("album.json")).unwrap()).unwrap();
        let mut abs = a.tracks[0].clone();
        abs.local_file = Some(secret.clone());
        let mut up = a.tracks[0].clone();
        up.local_file = Some(PathBuf::from("../../secret.mp3"));
        a.tracks.push(abs);
        a.tracks.push(up);
        fs::write(dir.join("album.json"), serde_json::to_vec(&a).unwrap()).unwrap();
        let loaded = album_from_dir(&dir).unwrap();
        assert_eq!(loaded.tracks.len(), 1, "seule la piste légitime est gardée");
        assert!(loaded.tracks[0].local_file.as_ref().unwrap().starts_with(&dir));
        assert!(is_safe_relative(Path::new("01 - Titre.mp3")));
        assert!(!is_safe_relative(Path::new("/etc/passwd")));
        assert!(!is_safe_relative(Path::new("../x")));
        assert!(!is_safe_relative(Path::new("a/../../x")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_album_removes_dir_and_index_entries() {
        let root = std::env::temp_dir().join(format!("bandoxyde-test-del-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("Artiste").join("Album");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("album.json"), "{}").unwrap();
        fs::write(dir.join("01 - A.mp3"), "x").unwrap();
        let mut idx = Index::default();
        let entry = || IndexEntry { dir: dir.clone(), title: "Album".into(), artist: "Artiste".into(), at: 0, tracks: 1 };
        idx.albums.insert("https://a.bandcamp.com/album/x".into(), entry());
        idx.albums.insert("https://a.bandcamp.com/track/y".into(), entry());
        save_index(&root, &idx).unwrap();
        delete_album(&dir, std::slice::from_ref(&root)).unwrap();
        assert!(!dir.exists());
        assert!(load_index(&root).albums.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_album_refuses_outside_roots_and_non_albums() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-refuse-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("root");
        let outside = base.join("ailleurs");
        let plain = root.join("pas-un-album");
        for d in [&outside, &plain] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(outside.join("album.json"), "{}").unwrap();
        assert!(delete_album(&outside, std::slice::from_ref(&root)).is_err());
        assert!(outside.exists());
        assert!(delete_album(&plain, std::slice::from_ref(&root)).is_err());
        assert!(delete_album(&root, std::slice::from_ref(&root)).is_err()); // la racine elle-même
        assert!(plain.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn delete_albums_removes_all_and_empty_artist_dir() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-delmany-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("root");
        let dirs: Vec<PathBuf> = ["A1", "A2"].iter().map(|n| root.join("Artiste").join(n)).collect();
        for d in &dirs {
            fs::create_dir_all(d).unwrap();
            fs::write(d.join("album.json"), "{}").unwrap();
        }
        let bad = root.join("Artiste").join("pas-un-album");
        fs::create_dir_all(&bad).unwrap();
        let mut all = dirs.clone();
        all.push(bad.clone());
        let (n, errors) = delete_albums(&all, std::slice::from_ref(&root));
        assert_eq!((n, errors.len()), (2, 1));
        assert!(dirs.iter().all(|d| !d.exists()));
        assert!(bad.exists() && root.join("Artiste").exists(), "le dossier non vide est conservé");
        fs::remove_dir(&bad).unwrap();
        let (n, errors) = delete_albums(&[], std::slice::from_ref(&root));
        assert_eq!((n, errors.len()), (0, 0));
        let _ = fs::remove_dir_all(&base);
    }
}
