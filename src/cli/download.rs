//! Téléchargement mp3 : `bandoxyde download <url> [dossier]` et `bandoxyde download-dir [dossier]`.

use anyhow::Result;
use bandoxyde::{bandcamp, config, offline, secrets};
use std::path::Path;

/// Télécharge un album en mp3 : `bandoxyde download <url> [dossier]`
/// (dossier par défaut : `config::download_dir()`, que `download-dir` affiche : le répertoire configuré, sinon celui de l'appli).
pub(crate) fn download_cmd(url: &str, dest: Option<&str>) -> Result<()> {
    let identity = secrets::load();
    println!("Chargement de {url} …");
    let album = bandcamp::fetch_album_auth(url, identity.as_deref())?;
    // Un dossier donné en argument est rendu absolu et essayé en écriture avant tout téléchargement
    // (`index.json` enregistre des chemins absolus).
    let root = match dest {
        Some(d) => offline::prepare_download_dir(Path::new(d))?,
        None => config::download_dir(),
    };
    println!("Téléchargement de « {} » ({} piste(s)) dans {} …", album.info.title, album.tracks.len(), root.display());
    let dl = offline::download_album(&album, &root)?;
    if dl.failed.is_empty() {
        println!("OK : {} ({} piste(s) mp3)", dl.dir.display(), dl.saved);
    } else {
        // Les causes ont déjà été affichées ci-dessus (`piste(s) en échec`).
        println!("Partiel : {} ({} piste(s) sur {}, {} en échec)", dl.dir.display(), dl.saved, album.tracks.len(), dl.failed.len());
    }
    println!("La prochaine lecture de cette URL se fera hors ligne depuis ce dossier.");
    Ok(())
}

/// Voit ou définit le dossier de téléchargement mp3 par défaut : `bandoxyde download-dir [dossier]`
/// (le dossier est créé s'il manque).
pub(crate) fn download_dir_cmd(dir: Option<&str>) -> Result<()> {
    if let Some(d) = dir {
        // Le chemin enregistré est absolu : un chemin relatif dépendrait du dossier courant de l'appli au lancement suivant.
        let p = offline::prepare_download_dir(Path::new(d))?;
        config::set_download_dir(&p)?;
        println!("Dossier de téléchargement par défaut enregistré : {}", p.display());
    } else {
        match config::load().download_dir {
            Some(d) => println!("Dossier de téléchargement par défaut (surcharge enregistrée) : {}", d.display()),
            None => println!("Dossier de téléchargement par défaut (valeur d'usine) : {}", config::download_dir().display()),
        }
    }
    Ok(())
}
