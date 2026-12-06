//! Index des téléchargements (`<root>/index.json`) : URL de page → dossier, avec une copie en mémoire
//! relue seulement quand le fichier change.

use crate::lock::lock_or_recover;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

/// Entrée de l'index des téléchargements (`index.json`) : dossier de l'album sur disque, titre, artiste, date et nombre de pistes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexEntry {
    pub dir: PathBuf,
    pub title: String,
    pub artist: String,
    pub at: u64,
    /// Pistes obtenues et écrites sur le disque.
    pub tracks: usize,
    /// Pistes que la page annonçait au téléchargement. 0 : inconnu (album téléchargé avant l'ajout de ce champ), donc jamais
    /// signalé comme incomplet. Supérieur à `tracks` : téléchargé en partie (voir `OfflineAlbum::is_partial`).
    #[serde(default)]
    pub expected: usize,
}

/// Index des téléchargements : URL de page (album ou morceau) -> dossier.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Index {
    #[serde(default)]
    pub albums: HashMap<String, IndexEntry>,
    /// Table inverse « titre d'album (rogné, en minuscules : `title_key`) → dossiers », pour `find_local_track` (pas de parcours de
    /// tout l'index à chaque piste). Dérivée de `albums`, jamais écrite dans `index.json` ; remplie seulement par `shared_index` :
    /// un `Index` lu pour être modifié (`load_index_for_update`) ne la porte pas.
    #[serde(skip)]
    pub(super) by_title: HashMap<String, Vec<PathBuf>>,
}

/// Clé de la table inverse `Index::by_title` : titre rogné et en minuscules.
pub(super) fn title_key(title: &str) -> String {
    title.trim().to_lowercase()
}

/// Table inverse titre d'album → dossiers (triés, sans doublon : l'index a une entrée par page, album et morceaux).
fn build_by_title(albums: &HashMap<String, IndexEntry>) -> HashMap<String, Vec<PathBuf>> {
    let mut by_title: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for entry in albums.values() {
        let dirs = by_title.entry(title_key(&entry.title)).or_default();
        if !dirs.contains(&entry.dir) {
            dirs.push(entry.dir.clone());
        }
    }
    for dirs in by_title.values_mut() {
        dirs.sort();
    }
    by_title
}

fn index_path(root: &Path) -> PathBuf {
    root.join("index.json")
}

/// Lit `<root>/index.json` pour le CONSULTER ; absent ou illisible : index vide. Pour le modifier puis le réécrire, utiliser
/// `load_index_for_update` : un index illisible ne doit jamais être écrasé sans trace.
pub fn load_index(root: &Path) -> Index {
    crate::fsutil::load_json(&index_path(root)).unwrap_or_default()
}

/// Lit `<root>/index.json` pour le modifier (cycle lire → modifier → réécrire, sous `store_lock`). Absent : index vide. Illisible :
/// mis de côté sous `index.json.corrupt-<date>` puis index vide (les albums restent sur le disque ; la liste de l'onglet Téléchargés les
/// relit). Voir `fsutil::load_json_for_update`.
pub(super) fn load_index_for_update(root: &Path) -> Result<Index> {
    crate::fsutil::load_json_for_update(&index_path(root))
}

pub(super) fn save_index(root: &Path, idx: &Index) -> Result<()> {
    fs::create_dir_all(root)?;
    // écriture atomique 0600 (tmp unique : téléchargements concurrents possibles)
    crate::fsutil::write_atomic_durable(&index_path(root), &serde_json::to_vec_pretty(idx)?)?;
    index_cache().remove(root); // la copie en mémoire est périmée
    Ok(())
}

/// Empreinte du fichier d'index (date de modification + taille) : change dès qu'il est réécrit, par ce processus ou un autre.
type IndexStamp = (SystemTime, u64);
type CachedIndex = (IndexStamp, Arc<Index>);
static INDEX_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedIndex>>> = OnceLock::new();

fn index_cache() -> MutexGuard<'static, HashMap<PathBuf, CachedIndex>> {
    lock_or_recover(INDEX_CACHE.get_or_init(Default::default))
}

fn index_stamp(root: &Path) -> Option<IndexStamp> {
    let m = fs::metadata(index_path(root)).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Index en lecture seule (avec sa table inverse par titre d'album), gardé en mémoire et relu seulement si le fichier a changé. La lecture d'une piste, le
/// préchargement et la boucle des téléchargements par lots le consultent très souvent : sans cela, chaque appel
/// relit et reparse tout `index.json`. Pour modifier l'index, utiliser `load_index_for_update` (copie à soi) sous `store_lock`.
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
    let mut idx = load_index(root);
    idx.by_title = build_by_title(&idx.albums);
    let idx = Arc::new(idx);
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

/// Une page téléchargée : la racine (dossier de téléchargement) dont l'index la liste, et le dossier de l'album.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedPage {
    pub root: PathBuf,
    pub dir: PathBuf,
}

/// Toutes les pages téléchargées dans l'une des `roots` (en général `offline_roots()` : dossier configuré, puis dossier par défaut) :
/// URL de page → racine et dossier de l'album (d'après les index). Une page présente dans plusieurs racines garde la première
/// de la liste. Pour un appelant qui doit tester « déjà téléchargé ? » à répétition sans toucher au disque (l'interface en garde une
/// copie, voir `Event::OfflineAlbums`) : à lire dans un thread de fond, puis à consulter en mémoire.
pub fn downloaded_pages(roots: &[PathBuf]) -> HashMap<String, DownloadedPage> {
    let mut pages = HashMap::new();
    for root in roots {
        for (url, e) in &shared_index(root).albums {
            pages.entry(url.clone()).or_insert_with(|| DownloadedPage { root: root.clone(), dir: e.dir.clone() });
        }
    }
    pages
}
