//! mp3 download: `bandoxyde download <url> [dir]` and `bandoxyde download-dir [dir]`.

use anyhow::Result;
use bandoxyde::{bandcamp, config, offline, secrets};
use std::path::Path;

/// Downloads an album as mp3: `bandoxyde download <url> [dir]`
/// (default folder: `config::download_dir()`, which `download-dir` shows: the configured directory, otherwise the app's).
pub(crate) fn download_cmd(url: &str, dest: Option<&str>) -> Result<()> {
    let identity = secrets::load();
    println!("Loading {url} …");
    let album = bandcamp::fetch_album_auth(url, identity.as_deref())?;
    // A folder given as an argument is made absolute and tried for writing before any download
    // (`index.json` records absolute paths).
    let root = match dest {
        Some(d) => offline::prepare_download_dir(Path::new(d))?,
        None => config::download_dir(),
    };
    println!("Downloading “{}” ({} track(s)) into {} …", album.info.title, album.tracks.len(), root.display());
    let dl = offline::download_album(&album, &root)?;
    if dl.failed.is_empty() {
        println!("OK: {} ({} mp3 track(s))", dl.dir.display(), dl.saved);
    } else {
        // The causes have already been displayed above (`track(s) failed`).
        println!("Partial: {} ({} of {} track(s), {} failed)", dl.dir.display(), dl.saved, album.tracks.len(), dl.failed.len());
    }
    match &dl.index_error {
        // The album is on disk but unknown to the index: it would not be played offline nor listed.
        Some(cause) => println!("Warning: not added to the download index ({cause}). Download it again to repair the index."),
        None => println!("The next playback of this URL will be offline, from this folder."),
    }
    Ok(())
}

/// Shows or sets the default mp3 download folder: `bandoxyde download-dir [dir]`
/// (the folder is created if missing).
pub(crate) fn download_dir_cmd(dir: Option<&str>) -> Result<()> {
    if let Some(d) = dir {
        // The saved path is absolute: a relative path would depend on the app's current folder at the next launch.
        let p = offline::prepare_download_dir(Path::new(d))?;
        config::set_download_dir(&p)?;
        println!("Default download folder saved: {}", p.display());
    } else {
        match config::load().download_dir {
            Some(d) => println!("Default download folder (saved override): {}", d.display()),
            None => println!("Default download folder (factory value): {}", config::download_dir().display()),
        }
    }
    Ok(())
}
