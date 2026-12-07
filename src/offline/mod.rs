//! Téléchargement hors ligne : un album est enregistré en mp3 dans un répertoire
//! dédié (`~/.local/share/bandoxyde/music` par défaut, ou un dossier choisi), sous la forme
//! `<root>/<Artiste>/<Album>/NN - Titre.mp3` + `cover.jpg` + `album.json` (infos complètes).
//!
//! Un index `<root>/index.json` associe les URL de page (album **et** chaque morceau)
//! au dossier téléchargé : quand on sélectionne une telle URL, les pistes sont lues
//! depuis le disque (`Track::local_file`), sans réseau.
//!
//! Contenu (les noms publics sont ré-exportés explicitement ci-dessous : une nouvelle fonction ou un nouveau type public doit
//! être ajouté à la liste `pub use` de son module ; les éléments `pub(super)` s'importent par leur chemin :
//! `super::index::save_index`) :
//! - `paths.rs` : dossiers (`offline_roots`, `prepare_download_dir` : chemin absolu, créé, accessible en écriture), noms sûrs
//!   (`sanitize`), dossier d'un album (`album_dir_for`) ;
//! - `index.rs` : `index.json` (`Index`, `IndexEntry` : dossier, pistes obtenues et attendues, `load_index`, `shared_index`, `is_downloaded`, `downloaded_dir`, `DownloadedPage`, `downloaded_pages`) ;
//! - `download.rs` : écriture d'un album (`download_album`, qui rend un `DownloadedAlbum` : dossier, pistes obtenues, pistes en échec ; `download_album_with` ajoute un suivi piste par piste et l'annulation) ;
//! - `albums.rs` : relecture (`album_from_dir`, `try_load_album`, `try_load_album_in_roots` : première racine qui contient l'album), liste de l'onglet Téléchargés (`OfflineAlbum` : taille, pistes attendues ;
//!   `list_albums`, `sort_albums`), suppression (`delete_album`, `delete_albums`), file réunie (`combine_albums`), fichier local d'une piste (`find_local_track`).

mod albums;
mod download;
mod index;
mod paths;
#[cfg(test)]
mod tests;

pub use albums::{
    album_from_dir, combine_albums, delete_album, delete_albums, find_local_track, list_albums, sort_albums, try_load_album,
    try_load_album_in_roots, OfflineAlbum,
};
pub use download::{download_album, download_album_with, DownloadCancelled, DownloadedAlbum};
pub use index::{downloaded_dir, downloaded_pages, is_downloaded, load_index, shared_index, DownloadedPage, Index, IndexEntry};
pub use paths::{album_dir_for, offline_roots, prepare_download_dir, sanitize};
