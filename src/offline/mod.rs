//! Téléchargement hors ligne : un album est enregistré en mp3 dans un répertoire
//! dédié (`~/.local/share/bandoxyde/music` par défaut, ou un dossier choisi), sous la forme
//! `<root>/<Artiste>/<Album>/NN - Titre.mp3` + `cover.jpg` + `album.json` (infos complètes).
//!
//! Un index `<root>/index.json` associe les URL de page (album **et** chaque morceau)
//! au dossier téléchargé : quand on sélectionne une telle URL, les pistes sont lues
//! depuis le disque (`Track::local_file`), sans réseau.

mod albums;
mod download;
mod index;
mod paths;
#[cfg(test)]
mod tests;

pub use albums::*;
pub use download::*;
pub use index::*;
pub use paths::*;
