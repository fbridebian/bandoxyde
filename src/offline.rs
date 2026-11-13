//! Téléchargement hors ligne : un album est enregistré en mp3 dans un répertoire
//! dédié (`~/.local/share/bcplayer/music` par défaut, ou un dossier choisi), sous la forme
//! `<root>/<Artiste>/<Album>/NN - Titre.mp3` + `cover.jpg` + `album.json` (infos complètes).
//!
//! Un index `<root>/index.json` associe les URL de page (album **et** chaque morceau)
//! au dossier téléchargé : quand on sélectionne une telle URL, les pistes sont lues
//! depuis le disque (`Track::local_file`), sans réseau.

use crate::bandcamp::{self, Album, Track};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Répertoire de téléchargement par défaut dédié à l'application.
pub fn data_root() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".local/share"))
            .context("HOME non défini")?,
    };
    Ok(base.join("bcplayer").join("music"))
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

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Nom de fichier/dossier sûr (pas de séparateurs, ni de points finales, longueur bornée).
pub fn sanitize(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if "/\\:*?\"<>|".contains(c) || c.is_control() { '_' } else { c })
        .collect();
    s = s.trim().trim_matches('.').trim().to_string();
    if s.is_empty() {
        s = "sans-nom".to_string();
    }
    s.chars().take(80).collect()
}

/// Dossier d'un album : `<root>/<Artiste>/<Album>`.
pub fn album_dir_for(info: &bandcamp::AlbumInfo, root: &Path) -> PathBuf {
    root.join(sanitize(&info.artist)).join(sanitize(&info.title))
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
    fs::read(index_path(root))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

fn save_index(root: &Path, idx: &Index) -> Result<()> {
    fs::create_dir_all(root)?;
    let p = index_path(root);
    let tmp = p.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(idx)?)?;
    fs::rename(&tmp, &p)?;
    Ok(())
}

/// Vrai si cette URL de page a déjà été téléchargée dans `root`.
pub fn is_downloaded(page_url: &str, root: &Path) -> bool {
    load_index(root).albums.contains_key(page_url)
}

/// Télécharge un album en mp3 dans `<root>/<Artiste>/<Album>/` et met à jour l'index.
/// Renvoie le dossier créé. Les pistes en échec sont signalées mais n'empêchent pas
/// le téléchargement des autres.
pub fn download_album(album: &Album, root: &Path, identity: Option<&str>) -> Result<PathBuf> {
    let _ = identity; // les URL de flux de l'album sont déjà signées
    let dir = album_dir_for(&album.info, root);
    fs::create_dir_all(&dir).with_context(|| format!("création de {} impossible", dir.display()))?;

    let mut ok = 0usize;
    let mut errors: Vec<String> = vec![];
    let mut tracks: Vec<Track> = vec![];
    for t in &album.tracks {
        let fname = format!("{:02} - {}.mp3", t.number, sanitize(&t.title));
        let dest = dir.join(&fname);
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
    if ok == 0 {
        let _ = fs::remove_dir_all(&dir);
        let detail = if errors.is_empty() { String::new() } else { format!(": {}", errors.join(" ; ")) };
        bail!("aucune piste téléchargée pour « {} »{detail}", album.info.title);
    }

    // Pochette locale (pour l'affichage hors ligne).
    if let Some(art) = &album.info.art_url {
        if art.starts_with("https://") {
            if let Ok(bytes) = bandcamp::download(art) {
                let _ = fs::write(dir.join("cover.jpg"), bytes);
            }
        }
    }

    // album.json : l'album complet (infos + pistes avec leurs fichiers locaux).
    let mut saved = album.clone();
    saved.tracks = tracks;
    fs::write(dir.join("album.json"), serde_json::to_vec_pretty(&saved)?)?;

    // Index : page de l'album + page de chaque morceau pointent vers ce dossier.
    let mut idx = load_index(root);
    let entry = IndexEntry {
        dir: dir.clone(),
        title: album.info.title.clone(),
        artist: album.info.artist.clone(),
        at: now(),
        tracks: ok,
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
        eprintln!("{} piste(s) en échec : {}", errors.len(), errors.join(" ; "));
    }
    Ok(dir)
}

/// Reconstruit un album depuis son dossier téléchargé (`album.json` + fichiers locaux).
pub fn album_from_dir(dir: &Path) -> Result<Album> {
    let raw = fs::read(dir.join("album.json")).with_context(|| format!("{} sans album.json", dir.display()))?;
    let mut album: Album = serde_json::from_slice(&raw).context("album.json illisible")?;
    let mut tracks = vec![];
    for mut t in album.tracks {
        if let Some(f) = &t.local_file {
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
    let entry = load_index(root).albums.get(page_url)?.clone();
    album_from_dir(&entry.dir).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::{AlbumInfo, Release};

    fn temp_root() -> PathBuf {
        let d = std::env::temp_dir().join(format!("bcplayer-test-offline-{}", std::process::id()));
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
                collect: None,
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
        // Dossier sans album.json = None, pas de panic.
        assert!(try_load_album("https://noah390.bandcamp.com/album/lacunae", &root).is_some());
        let empty = temp_root().join("x");
        fs::create_dir_all(&empty).unwrap();
        assert!(album_from_dir(&empty).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn live_download_and_offline_play() {
        // Lancé seulement avec BCPLAYER_LIVE=1 : télécharge un single (~3 Mo) puis relit depuis le disque.
        if std::env::var_os("BCPLAYER_LIVE").is_none() {
            return;
        }
        let root = temp_root();
        let url = "https://noah390.bandcamp.com/track/lacunae";
        let album = bandcamp::fetch_album_auth(url, None).unwrap();
        let dir = download_album(&album, &root, None).unwrap();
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
}
