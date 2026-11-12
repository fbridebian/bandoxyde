//! Playlists locales : listes d'albums ou de morceaux choisies par l'utilisateur.
//!
//! Contrairement à la collection, ce sont des données personnelles non refaisables :
//! elles sont conservées dans `~/.config/bcplayer/playlists.json` (droits 0600), pas
//! dans le cache. Chaque élément référence une page Bandcamp ; à la lecture, la page
//! est retéléchargée pour obtenir des flux valides (les URL de flux expirent).

use crate::account::Item;
use crate::bandcamp::{self, Album, Track};
use crate::library;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;

/// Un élément de playlist : une page Bandcamp (album ou morceau) + des métadonnées
/// d'affichage. Les métadonnées servent à l'affichage instantané ; seule l'URL sert
/// à la lecture.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub url: String,
    pub title: String,
    pub artist: String,
    /// Numéro de piste pour un morceau précis (None = album entier).
    #[serde(default)]
    pub track_number: Option<u32>,
    #[serde(default)]
    pub art_url: Option<String>,
    pub added_at: u64,
}

impl Entry {
    /// À partir d'un élément de la collection ou des souhaits (album ou morceau).
    /// None si l'élément n'a pas de lien de page.
    pub fn from_item(item: &Item, now: u64) -> Option<Self> {
        let url = item
            .url
            .as_deref()
            .filter(|u| u.starts_with("https://"))?
            .to_string();
        Some(Self {
            url,
            title: item.title.clone(),
            artist: item.artist.clone(),
            track_number: None,
            art_url: item.art_url.clone(),
            added_at: now,
        })
    }

    /// À partir d'une piste chargée dans le lecteur (`page_url` = page de l'album).
    pub fn from_track(page_url: &str, track: &Track, now: u64) -> Self {
        Self {
            url: page_url.to_string(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            track_number: Some(track.number),
            art_url: None,
            added_at: now,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub created_at: u64,
    pub entries: Vec<Entry>,
}

fn dir() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".config"),
    };
    Some(base.join("bcplayer"))
}

fn file_path() -> Option<PathBuf> {
    Some(dir()?.join("playlists.json"))
}

/// Ancien emplacement (bug corrigé) : `<XDG_CONFIG_HOME>/.config/bcplayer/` au lieu
/// de `<XDG_CONFIG_HOME>/bcplayer/`. Le fichier y est déplacé s'il s'y trouve encore.
fn migrate_legacy(p: &PathBuf) {
    let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) else { return };
    let legacy = PathBuf::from(x).join(".config").join("bcplayer").join("playlists.json");
    if legacy == *p || !legacy.exists() {
        return;
    }
    if let Some(parent) = p.parent() {
        let _ = fs::DirBuilder::new().recursive(true).mode(0o700).create(parent);
    }
    let _ = fs::rename(&legacy, p);
}

/// Charge toutes les playlists (fichier absent, illisible ou ancien format : liste vide).
pub fn load_all() -> Vec<Playlist> {
    let Some(p) = file_path() else { return vec![] };
    if !p.exists() {
        migrate_legacy(&p);
    }
    fs::read(p)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

pub fn save_all(playlists: &[Playlist]) -> Result<()> {
    let p = file_path().context("dossier de configuration introuvable")?;
    let parent = p.parent().unwrap();
    // Données personnelles : dossier et fichier réservés à l'utilisateur.
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let tmp = p.with_extension("json.tmp");
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(playlists)?)?;
    drop(f);
    fs::rename(&tmp, &p)?; // écriture atomique
    Ok(())
}

/// Identifiant local suffisant (pas de secret, pas de serveur).
fn new_id(now: u64) -> String {
    let mut h = DefaultHasher::new();
    now.hash(&mut h);
    std::process::id().hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Crée une playlist vide, en tête de liste, et renvoie son identifiant.
pub fn create(playlists: &mut Vec<Playlist>, name: &str, now: u64) -> String {
    let id = new_id(now);
    playlists.insert(
        0,
        Playlist {
            id: id.clone(),
            name: name.trim().to_string(),
            created_at: now,
            entries: vec![],
        },
    );
    id
}

pub fn delete(playlists: &mut Vec<Playlist>, id: &str) -> bool {
    let before = playlists.len();
    playlists.retain(|p| p.id != id);
    playlists.len() != before
}

/// Ajoute un élément à la fin d'une playlist. Renvoie false s'il y était déjà
/// (même page et même piste) ou si la playlist n'existe pas.
pub fn add_entry(playlists: &mut Vec<Playlist>, id: &str, entry: Entry) -> bool {
    let Some(pl) = playlists.iter_mut().find(|p| p.id == id) else {
        return false;
    };
    if pl
        .entries
        .iter()
        .any(|e| e.url == entry.url && e.track_number == entry.track_number)
    {
        return false;
    }
    pl.entries.push(entry);
    true
}

pub fn remove_entry(playlists: &mut Vec<Playlist>, id: &str, index: usize) -> bool {
    let Some(pl) = playlists.iter_mut().find(|p| p.id == id) else {
        return false;
    };
    if index >= pl.entries.len() {
        return false;
    }
    pl.entries.remove(index);
    true
}

/// Pistes à jouer pour un élément : l'album entier, ou la piste demandée
/// (par numéro, sinon par position, sinon la première écoutable).
fn tracks_of_entry<'a>(album: &'a Album, entry: &Entry) -> Vec<&'a Track> {
    match entry.track_number {
        None => album.tracks.iter().collect(),
        Some(n) => {
            let best = album
                .tracks
                .iter()
                .find(|t| t.number == n)
                .or_else(|| album.tracks.get(n.saturating_sub(1) as usize))
                .or_else(|| album.tracks.first());
            best.into_iter().collect()
        }
    }
}

/// Construit la file d'attente d'une playlist : chaque page est retéléchargée pour
/// obtenir des flux valides. Renvoie les pistes avec leur page source et leur pochette,
/// et la liste des éléments en échec (page introuvable, plus aucune piste écoutable…).
pub fn resolve_tracks(
    entries: &[Entry],
    identity: Option<&str>,
) -> (Vec<(Track, String, Option<String>)>, Vec<String>) {
    let mut out = vec![];
    let mut failed = vec![];
    for e in entries {
        match bandcamp::fetch_album_auth(&e.url, identity) {
            Ok(album) => out.extend(
                tracks_of_entry(&album, e)
                    .into_iter()
                    .map(|t| (t.clone(), e.url.clone(), e.art_url.clone())),
            ),
            Err(err) => failed.push(format!("« {} » : {err:#}", e.title)),
        }
    }
    (out, failed)
}

/// Résout les pistes d'une playlist Bandcamp : chaque page d'album est retéléchargée
/// (les flux expirent) et la piste correspondante est choisie par titre (repli : la
/// première écoutable).
pub fn resolve_fan_tracks(
    refs: &[bandcamp::PlaylistTrackRef],
    identity: Option<&str>,
) -> (Vec<(Track, String, Option<String>)>, Vec<String>) {
    let mut out = vec![];
    let mut failed = vec![];
    for r in refs {
        let Some(url) = r.album_url.as_deref() else {
            failed.push(format!("« {} » : page Bandcamp introuvable", r.title));
            continue;
        };
        match bandcamp::fetch_album_auth(url, identity) {
            Ok(album) => {
                let fold = library::fold(&r.title);
                let picked = album
                    .tracks
                    .iter()
                    .find(|t| library::fold(&t.title) == fold)
                    .or_else(|| album.tracks.first());
                match picked {
                    Some(t) => out.push((t.clone(), url.to_string(), r.art_url.clone())),
                    None => failed.push(format!("« {} » : aucune piste écoutable", r.title)),
                }
            }
            Err(err) => failed.push(format!("« {} » : {err:#}", r.title)),
        }
    }
    (out, failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::AlbumInfo;

    fn track(n: u32, title: &str) -> Track {
        Track {
            number: n,
            title: title.into(),
            artist: "A".into(),
            album: "Album".into(),
            duration_secs: 60.0,
            stream_url: format!("https://t/{n}"),
            quality: "mp3-128".into(),
        }
    }

    fn album(tracks: Vec<Track>) -> Album {
        Album {
            info: AlbumInfo::default(),
            tracks,
        }
    }

    fn entry(url: &str, track_number: Option<u32>) -> Entry {
        Entry {
            url: url.into(),
            title: "T".into(),
            artist: "A".into(),
            track_number,
            art_url: None,
            added_at: 0,
        }
    }

    #[test]
    fn entry_from_item() {
        let it = Item {
            title: "Lacunae".into(),
            artist: "Noah".into(),
            url: Some("https://noah390.bandcamp.com/album/lacunae".into()),
            kind: "a".into(),
            art_url: Some("https://f4.bcbits.com/img/a123_9.jpg".into()),
        };
        let e = Entry::from_item(&it, 5).unwrap();
        assert_eq!(
            (e.url.as_str(), e.track_number, e.added_at),
            ("https://noah390.bandcamp.com/album/lacunae", None, 5)
        );
        assert_eq!(
            e.art_url.as_deref(),
            Some("https://f4.bcbits.com/img/a123_9.jpg")
        );

        let mut no_link = it.clone();
        no_link.url = None;
        assert!(Entry::from_item(&no_link, 5).is_none());

        let mut unsafe_url = it;
        unsafe_url.url = Some("http://example.com/x".into());
        assert!(Entry::from_item(&unsafe_url, 5).is_none());
    }

    #[test]
    fn entry_from_track() {
        let e = Entry::from_track("https://a.bandcamp.com/album/x", &track(3, "Trois"), 7);
        assert_eq!(
            (e.url.as_str(), e.track_number, e.added_at),
            ("https://a.bandcamp.com/album/x", Some(3), 7)
        );
    }

    #[test]
    fn pick_tracks() {
        let a = album(vec![track(1, "Un"), track(2, "Deux"), track(3, "Trois")]);
        assert_eq!(tracks_of_entry(&a, &entry("u", None)).len(), 3); // album entier
        let one = |n| {
            tracks_of_entry(&a, &entry("u", Some(n)))
                .iter()
                .map(|t| t.title.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(one(2), vec!["Deux"]); // par numéro
        assert_eq!(one(1), vec!["Un"]);
        assert_eq!(one(9), vec!["Un"]); // numéro absent : première écoutable

        // Trous dans la numérotation : repli sur la position.
        let holes = album(vec![track(4, "Quatre"), track(9, "Neuf")]);
        let pick = |n| {
            tracks_of_entry(&holes, &entry("u", Some(n)))
                .iter()
                .map(|t| t.title.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(pick(9), vec!["Neuf"]); // par numéro
        assert_eq!(pick(2), vec!["Neuf"]); // numéro absent : repli sur la position (index 1)
        assert_eq!(pick(1), vec!["Quatre"]);
        assert_eq!(pick(5), vec!["Quatre"]); // position hors liste : première écoutable

        // Aucune piste écoutable : rien à jouer, sans panique.
        assert!(tracks_of_entry(&album(vec![]), &entry("u", None)).is_empty());
        assert!(tracks_of_entry(&album(vec![]), &entry("u", Some(2))).is_empty());
    }

    // Un seul test : XDG_CONFIG_HOME est global au processus (comme dans library.rs).
    #[test]
    fn persistence_and_edits() {
        let d =
            std::env::temp_dir().join(format!("bcplayer-test-playlists-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        std::env::set_var("XDG_CONFIG_HOME", &d);

        assert!(load_all().is_empty()); // pas encore de fichier

        let mut pls = vec![];
        let id1 = create(&mut pls, "  Nocturne  ", 100);
        let id2 = create(&mut pls, "Ambient", 200);
        assert_eq!(pls.len(), 2);
        assert_eq!(pls[0].name, "Ambient"); // la plus récente en tête
        assert_ne!(id1, id2);

        let e = entry("https://a.bandcamp.com/album/x", None);
        assert!(add_entry(&mut pls, &id1, e.clone()));
        assert!(!add_entry(&mut pls, &id1, e.clone())); // doublon refusé
        let t = entry("https://a.bandcamp.com/album/x", Some(2));
        assert!(add_entry(&mut pls, &id1, t)); // même page, piste différente : accepté
        assert!(!add_entry(&mut pls, "inconnu", e)); // playlist absente

        save_all(&pls).unwrap();

        // Droits restreints (données personnelles).
        use std::os::unix::fs::PermissionsExt;
        let p = file_path().unwrap();
        let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(p.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);

        let loaded = load_all();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[1].name, "Nocturne");
        assert_eq!(loaded[1].entries.len(), 2);
        assert_eq!(loaded[1].entries[1].track_number, Some(2));

        // Fichier laissé à l'ancien emplacement (chemin doublé) : il est récupéré.
        let legacy = PathBuf::from(d.clone()).join(".config").join("bcplayer").join("playlists.json");
        fs::DirBuilder::new().recursive(true).create(legacy.parent().unwrap()).unwrap();
        fs::rename(&p, &legacy).unwrap();
        let migrated = load_all();
        assert_eq!(migrated.len(), 2);
        assert_eq!(migrated[1].name, "Nocturne");
        assert!(file_path().unwrap().exists());
        assert!(!legacy.exists());

        assert!(remove_entry(&mut pls, &id1, 0));
        assert!(!remove_entry(&mut pls, &id1, 9));
        assert_eq!(pls.iter().find(|p| p.id == id1).unwrap().entries.len(), 1);

        assert!(delete(&mut pls, &id2));
        assert!(!delete(&mut pls, &id2));
        assert_eq!(pls.len(), 1);

        // Fichier illisible : on repart de zéro sans planter.
        fs::write(&p, b"pas du json").unwrap();
        assert!(load_all().is_empty());

        let _ = fs::remove_dir_all(&d);
        std::env::remove_var("XDG_CONFIG_HOME");
    }
}
