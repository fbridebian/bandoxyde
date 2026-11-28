//! Playlists **locales** : l'utilisateur nomme une playlist et y ajoute un morceau
//! (URL de page `/track/…`) ou un album entier (URL de page `/album/…`).
//!
//! Stockage JSON dans `~/.config/bandoxyde/local_playlists.json` (droits 0600,
//! écriture atomique). Les entrées sont des URL de *pages*, pas des URL de flux :
//! les URL de streaming signées expirent, les pages non. À la lecture, chaque
//! entrée est résolue en pistes en rechargeant sa page, comme un album direct.

use crate::bandcamp::{self, Album, AlbumInfo, Track};
use crate::fsutil::now_secs as now;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Threads qui rechargent en parallèle les pages d'une playlist locale.
const LOAD_THREADS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Track,
    Album,
}

impl EntryKind {
    /// Libellé français du type d'entrée (« morceau » ou « album »).
    pub fn label(&self) -> &'static str {
        match self {
            EntryKind::Track => "morceau",
            EntryKind::Album => "album",
        }
    }
}

/// Type de page Bandcamp pointé par une URL (`/track/…` → morceau, `/album/…` → album).
pub fn page_kind(url: &str) -> Option<EntryKind> {
    if !url.starts_with("https://") || !bandcamp::is_bandcamp_host(url) {
        return None;
    }
    let rest = url.split_once("://")?.1;
    let path = rest.split_once('/')?.1.split(['?', '#']).next()?;
    let p = format!("/{path}");
    if p.contains("/track/") {
        Some(EntryKind::Track)
    } else if p.contains("/album/") {
        Some(EntryKind::Album)
    } else {
        None
    }
}

/// Pages d'albums à télécharger pour les `entries` d'une playlist locale : l'album d'une entrée « album », l'album d'origine d'un
/// morceau (`album_url`, ou la page du morceau quand elle n'en donne pas), sans doublon.
pub fn album_urls(entries: &[LocalEntry]) -> Vec<String> {
    bandcamp::unique_page_urls(entries.iter().map(|e| match (e.kind, &e.album_url) {
        (EntryKind::Track, Some(album)) => album.clone(),
        _ => e.url.clone(),
    }))
}

/// Un élément ajouté : une page Bandcamp + un aperçu (titre/artiste/pochette) pour l'affichage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalEntry {
    pub kind: EntryKind,
    pub url: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub art_url: Option<String>,
    /// Album d'origine quand l'entrée est un morceau (lu à la racine de `data-tralbum`).
    #[serde(default)]
    pub album_url: Option<String>,
    #[serde(default)]
    pub added_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlaylist {
    pub name: String,
    #[serde(default)]
    pub entries: Vec<LocalEntry>,
    #[serde(default)]
    pub created_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct LocalDb {
    #[serde(default)]
    pub playlists: Vec<LocalPlaylist>,
}

fn config_base() -> Result<PathBuf> {
    crate::fsutil::config_base().context("dossier de configuration introuvable (HOME non défini ?)")
}

fn db_path_in(base: &Path) -> PathBuf {
    base.join("bandoxyde").join("local_playlists.json")
}

fn load_in(base: &Path) -> Result<LocalDb> {
    let p = db_path_in(base);
    match fs::read(&p) {
        // Fichier absent = base vide ; illisible = erreur (jamais écrasé silencieusement).
        Ok(raw) => serde_json::from_slice(&raw).with_context(|| format!("{} illisible (format changé ?)", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LocalDb::default()),
        Err(e) => Err(e).with_context(|| format!("lecture de {} impossible", p.display())),
    }
}

/// Charge la base des playlists locales.
pub fn load() -> Result<LocalDb> {
    load_in(&config_base()?)
}

fn save_in(base: &Path, db: &LocalDb) -> Result<()> {
    // Écriture atomique, fichier créé directement en 0600 (plus de fenêtre où il serait lisible par tous).
    crate::fsutil::save_private(&db_path_in(base), &serde_json::to_vec_pretty(db)?)?;
    Ok(())
}

/// Enregistre la base des playlists locales (écriture atomique, droits 0600).
pub fn save(db: &LocalDb) -> Result<()> {
    save_in(&config_base()?, db)
}

fn clean_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        bail!("nom de playlist vide");
    }
    Ok(n.to_string())
}

fn create_in(base: &Path, name: &str) -> Result<()> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    if db.playlists.iter().any(|p| p.name == name) {
        bail!("la playlist « {name} » existe déjà");
    }
    db.playlists.push(LocalPlaylist { name, entries: vec![], created_at: now() });
    save_in(base, &db)
}

/// Crée une playlist locale vide.
pub fn create(name: &str) -> Result<()> {
    create_in(&config_base()?, name)
}

fn add_entry_in(base: &Path, name: &str, entry: LocalEntry, create_if_missing: bool) -> Result<bool> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    if !db.playlists.iter().any(|p| p.name == name) {
        if !create_if_missing {
            bail!("playlist « {name} » introuvable (crée-la d'abord)");
        }
        db.playlists.push(LocalPlaylist { name: name.clone(), entries: vec![], created_at: now() });
    }
    let Some(pl) = db.playlists.iter_mut().find(|p| p.name == name) else {
        bail!("playlist « {name} » introuvable"); // créée juste au-dessus si absente
    };
    if pl.entries.iter().any(|e| e.url == entry.url) {
        return Ok(false); // pas de doublon
    }
    pl.entries.push(entry);
    save_in(base, &db)?;
    Ok(true)
}

/// Ajoute une entrée à une playlist. `Ok(false)` = l'URL y était déjà.
/// Avec `create_if_missing`, la playlist est créée si elle n'existe pas.
pub fn add_entry(name: &str, entry: LocalEntry, create_if_missing: bool) -> Result<bool> {
    add_entry_in(&config_base()?, name, entry, create_if_missing)
}

fn remove_entry_in(base: &Path, name: &str, selector: &str) -> Result<bool> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    let Some(pl) = db.playlists.iter_mut().find(|p| p.name == name) else {
        bail!("playlist « {name} » introuvable");
    };
    let sel = selector.trim().trim_start_matches('#');
    let idx = if let Ok(n) = sel.parse::<usize>() {
        n.checked_sub(1).filter(|i| *i < pl.entries.len()) // numéro 1-based
    } else {
        pl.entries.iter().position(|e| e.url == sel) // ou URL exacte
    };
    let Some(i) = idx else { return Ok(false) };
    pl.entries.remove(i);
    save_in(base, &db)?;
    Ok(true)
}

/// Retire une entrée : par URL exacte, ou par numéro 1-based (`"3"` ou `"#3"`).
pub fn remove_entry(name: &str, selector: &str) -> Result<bool> {
    remove_entry_in(&config_base()?, name, selector)
}

/// Direction de déplacement pour `move_entry` / `move_playlist`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveDir {
    Up,
    Down,
}

/// Index d'une entrée à partir du sélecteur (URL exacte ou n° 1-based, `#` facultatif).
fn resolve_entry_index(entries: &[LocalEntry], selector: &str) -> Option<usize> {
    let sel = selector.trim().trim_start_matches('#');
    if let Ok(n) = sel.parse::<usize>() {
        n.checked_sub(1).filter(|i| *i < entries.len())
    } else {
        entries.iter().position(|e| e.url == sel)
    }
}

fn move_entry_in(base: &Path, name: &str, selector: &str, dir: MoveDir) -> Result<Option<usize>> {
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    let Some(pl) = db.playlists.iter_mut().find(|p| p.name == name.trim()) else {
        return Ok(None);
    };
    let Some(i) = resolve_entry_index(&pl.entries, selector) else {
        return Ok(None);
    };
    let j = match dir {
        MoveDir::Up if i > 0 => i - 1,
        MoveDir::Down if i + 1 < pl.entries.len() => i + 1,
        _ => return Ok(Some(i)), // déjà en butée
    };
    pl.entries.swap(i, j);
    save_in(base, &db)?;
    Ok(Some(j))
}

/// Déplace une entrée d'un cran (haut/bas) dans sa playlist. `Ok(Some(i))` = nouvelle position (0-based),
/// `Ok(None)` = playlist ou entrée introuvable.
pub fn move_entry(name: &str, selector: &str, dir: MoveDir) -> Result<Option<usize>> {
    move_entry_in(&config_base()?, name, selector, dir)
}

fn move_playlist_in(base: &Path, name: &str, dir: MoveDir) -> Result<Option<usize>> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    let Some(i) = db.playlists.iter().position(|p| p.name == name) else {
        return Ok(None);
    };
    let j = match dir {
        MoveDir::Up if i > 0 => i - 1,
        MoveDir::Down if i + 1 < db.playlists.len() => i + 1,
        _ => return Ok(Some(i)),
    };
    db.playlists.swap(i, j);
    save_in(base, &db)?;
    Ok(Some(j))
}

/// Déplace une playlist d'un cran (haut/bas) dans la liste des playlists locales.
pub fn move_playlist(name: &str, dir: MoveDir) -> Result<Option<usize>> {
    move_playlist_in(&config_base()?, name, dir)
}

fn remove_playlist_in(base: &Path, name: &str) -> Result<bool> {
    let name = clean_name(name)?;
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    let before = db.playlists.len();
    db.playlists.retain(|p| p.name != name);
    if db.playlists.len() == before {
        return Ok(false);
    }
    save_in(base, &db)?;
    Ok(true)
}

/// Supprime une playlist entière. `Ok(false)` = elle n'existait pas.
pub fn remove_playlist(name: &str) -> Result<bool> {
    remove_playlist_in(&config_base()?, name)
}

fn rename_in(base: &Path, old: &str, new: &str) -> Result<()> {
    let old = clean_name(old)?;
    let new = clean_name(new)?;
    if old == new {
        return Ok(());
    }
    let _guard = crate::fsutil::store_lock();
    let mut db = load_in(base)?;
    if !db.playlists.iter().any(|p| p.name == old) {
        bail!("playlist « {old} » introuvable");
    }
    if db.playlists.iter().any(|p| p.name == new) {
        bail!("la playlist « {new} » existe déjà");
    }
    if let Some(pl) = db.playlists.iter_mut().find(|p| p.name == old) {
        pl.name = new;
    }
    save_in(base, &db)
}

/// Renomme une playlist locale.
pub fn rename(old: &str, new: &str) -> Result<()> {
    rename_in(&config_base()?, old, new)
}

fn get_in(base: &Path, name: &str) -> Result<LocalPlaylist> {
    let db = load_in(base)?;
    db.playlists.into_iter().find(|p| p.name == name.trim()).with_context(|| format!("playlist locale « {} » introuvable", name.trim()))
}

/// Une playlist par son nom.
pub fn get(name: &str) -> Result<LocalPlaylist> {
    get_in(&config_base()?, name)
}

/// Construit l'entrée correspondant à une URL de page Bandcamp (morceau ou album) :
/// récupère titre/artiste/pochette sur la page (avec le cookie si fourni).
pub fn entry_from_url(url: &str, identity: Option<&str>) -> Result<LocalEntry> {
    let url = url.trim();
    if !bandcamp::is_bandcamp_host(url) {
        bail!("URL hors bandcamp.com refusée");
    }
    let kind = page_kind(url).context("l'URL doit être une page Bandcamp /album/… ou /track/…")?;
    let html = bandcamp::fetch_page(url, identity)?;
    let info = bandcamp::parse_album_info(&html, url)?;
    // Sur une page de morceau, la racine de data-tralbum donne l'album d'origine.
    let album_url = if kind == EntryKind::Track { bandcamp::page_album_url(&html, url) } else { None };
    Ok(LocalEntry {
        kind,
        url: url.to_string(),
        title: if info.title.is_empty() { "(sans titre)".into() } else { info.title },
        artist: info.artist,
        art_url: info.art_url,
        album_url,
        added_at: now(),
    })
}

/// Assemble une playlist locale en « album » jouable à partir des pages résolues.
fn assemble(pl: &LocalPlaylist, resolved: &[(&LocalEntry, Result<Album>)]) -> Result<Album> {
    let mut tracks: Vec<Track> = vec![];
    let mut errors: Vec<String> = vec![];
    for (e, r) in resolved {
        match r {
            Ok(a) => {
                // Chaque piste garde la page de son entrée comme album : l'en-tête
                // affichera les infos complètes de l'album, comme en lecture de playlist.
                let au = e.album_url.clone().unwrap_or_else(|| e.url.clone());
                for mut t in a.tracks.clone() {
                    if t.album_url.is_none() {
                        t.album_url = Some(au.clone());
                    }
                    tracks.push(t);
                }
            }
            Err(err) => errors.push(format!("{} ({err:#})", e.title)),
        }
    }
    if tracks.is_empty() {
        let detail = if errors.is_empty() { String::new() } else { format!(": {}", errors.join(" ; ")) };
        bail!("aucune piste écoutable dans « {} »{detail}", pl.name);
    }
    for (i, t) in tracks.iter_mut().enumerate() {
        t.number = (i + 1) as u32; // numérotation dans l'ordre de la playlist
    }
    let duration_secs: f64 = tracks.iter().map(|t| t.duration_secs).sum();
    let art_url = tracks.iter().find_map(|t| t.art_url.clone());
    let about = if errors.is_empty() { None } else { Some(format!("{} entrée(s) en échec : {}", errors.len(), errors.join(" ; "))) };
    let info = AlbumInfo {
        url: String::new(), // pas de page Bandcamp : l'en-tête passe par l'album_url de chaque piste
        title: pl.name.clone(),
        artist: "Playlist locale".to_string(),
        release: None,
        tags: vec![],
        about,
        credits: None,
        art_url,
        page_album_url: None,
        track_count: tracks.len(),
        duration_secs,
    };
    Ok(Album { info, tracks })
}

/// Recharge la page d'une entrée et estampille ses pistes de l'album d'origine.
/// Si l'album a été téléchargé hors ligne, il est relu depuis le disque (pas de réseau).
fn fetch_entry(e: &LocalEntry, identity: Option<&str>) -> Result<Album> {
    for root in crate::offline::offline_roots() {
        if let Some(a) = crate::offline::try_load_album(&e.url, &root) {
            return Ok(a);
        }
    }
    bandcamp::fetch_album_auth(&e.url, identity).map(|mut a| {
        let au = e.album_url.clone().unwrap_or_else(|| e.url.clone());
        for t in &mut a.tracks {
            if t.album_url.is_none() {
                t.album_url = Some(au.clone());
            }
        }
        a
    })
}

fn load_as_album_in(base: &Path, name: &str, identity: Option<&str>) -> Result<Album> {
    let pl = get_in(base, name)?;
    let entries = pl.entries.clone();
    let id = identity.map(str::to_string);
    // Pages rechargées en parallèle borné (`LOAD_THREADS` ; l'agent HTTP partagé est thread-safe).
    let n_threads = LOAD_THREADS.min(entries.len().max(1));
    let chunk = entries.len().div_ceil(n_threads).max(1);
    let mut results: Vec<Result<Album>> = entries.iter().map(|_| Err(anyhow!("entrée non traitée"))).collect();
    std::thread::scope(|s| {
        let mut handles = Vec::new();
        for (ci, part) in entries.chunks(chunk).enumerate() {
            let id = id.clone();
            let base_i = ci * chunk;
            handles.push(
                s.spawn(move || part.iter().enumerate().map(|(j, e)| (base_i + j, fetch_entry(e, id.as_deref()))).collect::<Vec<_>>()),
            );
        }
        for h in handles {
            if let Ok(v) = h.join() {
                for (i, r) in v {
                    results[i] = r;
                }
            }
        }
    });
    let resolved: Vec<(&LocalEntry, Result<Album>)> = pl.entries.iter().zip(results).collect();
    assemble(&pl, &resolved)
}

/// Résout une playlist locale en pistes jouables : chaque entrée recharge sa page
/// (les URL de flux signées expireraient sinon), avec le cookie si fourni.
pub fn load_as_album(name: &str, identity: Option<&str>) -> Result<Album> {
    load_as_album_in(&config_base()?, name, identity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::Release;

    fn temp_base() -> PathBuf {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-local-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn entry(url: &str) -> LocalEntry {
        LocalEntry {
            kind: page_kind(url).unwrap(),
            url: url.to_string(),
            title: "Titre".into(),
            artist: "Artiste".into(),
            art_url: None,
            album_url: None,
            added_at: 0,
        }
    }

    #[test]
    fn album_urls_prefers_the_album_of_a_track() {
        let album = entry("https://a.bandcamp.com/album/x");
        let in_album = LocalEntry { album_url: Some("https://a.bandcamp.com/album/x".into()), ..entry("https://a.bandcamp.com/track/t1") };
        let single = entry("https://b.bandcamp.com/track/s");
        let got = album_urls(&[album, in_album, single]);
        assert_eq!(got, ["https://a.bandcamp.com/album/x", "https://b.bandcamp.com/track/s"]);
    }

    /// Plusieurs threads ajoutent en même temps : aucune entrée ne doit se perdre (cycle lire/modifier/écrire verrouillé).
    #[test]
    fn concurrent_adds_lose_nothing() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-local-concurrent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        create_in(&base, "p").unwrap();
        std::thread::scope(|s| {
            for i in 0..16 {
                let base = &base;
                s.spawn(move || {
                    add_entry_in(base, "p", entry(&format!("https://a.bandcamp.com/album/x{i}")), true).unwrap();
                });
            }
        });
        assert_eq!(load_in(&base).unwrap().playlists[0].entries.len(), 16);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn page_kind_detection() {
        assert_eq!(page_kind("https://a.bandcamp.com/track/x"), Some(EntryKind::Track));
        assert_eq!(page_kind("https://a.bandcamp.com/album/y?from=search"), Some(EntryKind::Album));
        assert_eq!(page_kind("https://bandcamp.com/dan2bit/playlist/x"), None);
        assert_eq!(page_kind("https://a.bandcamp.com/"), None);
        assert_eq!(page_kind("http://a.bandcamp.com/track/x"), None); // https exigé
        assert_eq!(page_kind("https://evil.com/track/x"), None);
    }

    #[test]
    fn crud_roundtrip() {
        let base = temp_base();
        // Base vide au départ.
        assert!(load_in(&base).unwrap().playlists.is_empty());

        create_in(&base, "faves").unwrap();
        assert!(create_in(&base, "faves").is_err()); // doublon refusé
        assert!(create_in(&base, "  ").is_err()); // nom vide refusé

        // add sans create_if_missing sur une playlist inconnue
        assert!(add_entry_in(&base, "nope", entry("https://a.bandcamp.com/album/x"), false).is_err());
        // avec create_if_missing : la playlist est créée à la volée
        assert!(add_entry_in(&base, "faves", entry("https://a.bandcamp.com/album/x"), true).unwrap());
        // même URL : pas de doublon
        assert!(!add_entry_in(&base, "faves", entry("https://a.bandcamp.com/album/x"), true).unwrap());
        assert!(add_entry_in(&base, "faves", entry("https://a.bandcamp.com/track/y"), true).unwrap());

        let db = load_in(&base).unwrap();
        assert_eq!(db.playlists.len(), 1);
        assert_eq!(db.playlists[0].entries.len(), 2);
        assert_eq!(db.playlists[0].entries[1].kind, EntryKind::Track);

        // Fichier en 0600.
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(db_path_in(&base)).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);

        // Suppression par numéro (1-based) puis par URL.
        assert!(remove_entry_in(&base, "faves", "#1").unwrap());
        assert!(remove_entry_in(&base, "faves", "https://a.bandcamp.com/track/y").unwrap());
        assert!(!remove_entry_in(&base, "faves", "https://a.bandcamp.com/track/zzz").unwrap());
        assert!(load_in(&base).unwrap().playlists[0].entries.is_empty());

        assert!(get_in(&base, "faves").unwrap().name == "faves");
        assert!(get_in(&base, "absente").is_err());

        // renommage
        rename_in(&base, "faves", "mes favoris").unwrap();
        assert!(get_in(&base, "faves").is_err());
        assert_eq!(get_in(&base, "mes favoris").unwrap().name, "mes favoris");
        assert!(rename_in(&base, "mes favoris", "mes favoris").is_ok()); // identique = no-op
        assert!(rename_in(&base, "absente", "x").is_err());
        create_in(&base, "deja-la").unwrap();
        assert!(rename_in(&base, "mes favoris", "deja-la").is_err()); // nom pris

        assert!(remove_playlist_in(&base, "mes favoris").unwrap());
        assert!(!remove_playlist_in(&base, "mes favoris").unwrap());
        assert!(remove_playlist_in(&base, "deja-la").unwrap());
        assert!(load_in(&base).unwrap().playlists.is_empty());

        // Réordonnancement : entrées d'une playlist, puis playlists elles-mêmes.
        create_in(&base, "p1").unwrap();
        create_in(&base, "p2").unwrap();
        add_entry_in(&base, "p1", entry("https://a.bandcamp.com/album/a"), true).unwrap();
        add_entry_in(&base, "p1", entry("https://a.bandcamp.com/album/b"), true).unwrap();
        add_entry_in(&base, "p1", entry("https://a.bandcamp.com/album/c"), true).unwrap();
        // entrée : haut/bas par n° et par URL, butées
        assert_eq!(move_entry_in(&base, "p1", "3", MoveDir::Up).unwrap(), Some(1));
        assert_eq!(move_entry_in(&base, "p1", "https://a.bandcamp.com/album/c", MoveDir::Down).unwrap(), Some(2));
        assert_eq!(move_entry_in(&base, "p1", "1", MoveDir::Up).unwrap(), Some(0)); // butée haut
        assert_eq!(move_entry_in(&base, "p1", "3", MoveDir::Down).unwrap(), Some(2)); // butée bas
        assert!(move_entry_in(&base, "p1", "99", MoveDir::Up).unwrap().is_none());
        assert!(move_entry_in(&base, "absente", "1", MoveDir::Up).unwrap().is_none());
        let p1 = get_in(&base, "p1").unwrap();
        let urls: Vec<&str> = p1.entries.iter().map(|e| e.url.as_str()).collect();
        assert_eq!(urls, ["https://a.bandcamp.com/album/a", "https://a.bandcamp.com/album/b", "https://a.bandcamp.com/album/c"]);
        // playlists : p2 monte au-dessus de p1
        assert_eq!(move_playlist_in(&base, "p2", MoveDir::Up).unwrap(), Some(0));
        assert_eq!(load_in(&base).unwrap().playlists[0].name, "p2");
        assert_eq!(move_playlist_in(&base, "p2", MoveDir::Up).unwrap(), Some(0)); // butée
        assert!(move_playlist_in(&base, "absente", MoveDir::Down).unwrap().is_none());
        remove_playlist_in(&base, "p1").unwrap();
        remove_playlist_in(&base, "p2").unwrap();

        // Fichier illisible = erreur, jamais écrasé silencieusement.
        fs::write(db_path_in(&base), b"pas du json").unwrap();
        assert!(load_in(&base).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    fn track(title: &str) -> Track {
        Track {
            number: 0,
            title: title.into(),
            artist: "A".into(),
            album: "Al".into(),
            duration_secs: 60.0,
            stream_url: "https://t4.bcbits.com/stream/x".into(),
            quality: "mp3-128".into(),
            url: None,
            art_url: Some("https://f4.bcbits.com/img/a1_9.jpg".into()),
            album_url: None,
            local_file: None,
        }
    }

    fn album(tracks: Vec<Track>) -> Album {
        Album {
            info: AlbumInfo {
                url: "https://a.bandcamp.com/album/x".into(),
                title: "Al".into(),
                artist: "A".into(),
                release: Some(Release { day: 1, month: 2, year: 2023 }),
                tags: vec![],
                about: None,
                credits: None,
                art_url: Some("https://f4.bcbits.com/img/a1_10.jpg".into()),
                page_album_url: None,
                track_count: tracks.len(),
                duration_secs: 60.0 * tracks.len() as f64,
            },
            tracks,
        }
    }

    #[test]
    fn assemble_playlist() {
        let pl = LocalPlaylist {
            name: "mix".into(),
            entries: vec![
                LocalEntry {
                    kind: EntryKind::Album,
                    url: "https://a.bandcamp.com/album/x".into(),
                    title: "Al".into(),
                    artist: "A".into(),
                    art_url: None,
                    album_url: None,
                    added_at: 0,
                },
                LocalEntry {
                    kind: EntryKind::Track,
                    url: "https://a.bandcamp.com/track/y".into(),
                    title: "T2".into(),
                    artist: "B".into(),
                    art_url: None,
                    album_url: Some("https://a.bandcamp.com/album/z".into()),
                    added_at: 0,
                },
            ],
            created_at: 0,
        };
        let resolved = vec![(&pl.entries[0], Ok(album(vec![track("T1"), track("T2")]))), (&pl.entries[1], Ok(album(vec![track("T3")])))];
        let a = assemble(&pl, &resolved).unwrap();
        assert_eq!(a.info.title, "mix");
        assert_eq!(a.info.artist, "Playlist locale");
        assert_eq!(a.tracks.len(), 3);
        assert_eq!(a.tracks[0].number, 1);
        assert_eq!(a.tracks[2].number, 3);
        // album_url propagé depuis l'entrée (page de l'album, ou album d'origine du morceau)
        assert_eq!(a.tracks[0].album_url.as_deref(), Some("https://a.bandcamp.com/album/x"));
        assert_eq!(a.tracks[2].album_url.as_deref(), Some("https://a.bandcamp.com/album/z"));
        assert_eq!(a.info.track_count, 3);
        assert!(a.info.meta_line().contains("3 pistes"));

        // Une entrée en échec ne bloque pas les autres, mais est signalée.
        let mixed = vec![(&pl.entries[0], Err(anyhow::anyhow!("réseau"))), (&pl.entries[1], Ok(album(vec![track("T3")])))];
        let a = assemble(&pl, &mixed).unwrap();
        assert_eq!(a.tracks.len(), 1);
        assert!(a.info.about.as_deref().unwrap_or("").contains("en échec"));

        // Tout en échec = erreur ; playlist vide = erreur.
        let bad = vec![(&pl.entries[0], Err(anyhow::anyhow!("réseau")))];
        assert!(assemble(&pl, &bad).is_err());
        let empty = LocalPlaylist { name: "v".into(), entries: vec![], created_at: 0 };
        assert!(assemble(&empty, &[]).is_err());
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn live_load_local_playlist() {
        // Réseau requis (ignoré par défaut) : résolution parallèle d'une playlist locale.
        let base = temp_base();
        create_in(&base, "mix").unwrap();
        add_entry_in(&base, "mix", entry_from_url("https://noah390.bandcamp.com/track/lacunae", None).unwrap(), true).unwrap();
        add_entry_in(&base, "mix", entry_from_url("https://noah390.bandcamp.com/album/lacunae", None).unwrap(), true).unwrap();
        let a = load_as_album_in(&base, "mix", None).unwrap();
        assert!(a.tracks.len() >= 2);
        assert_eq!(a.info.title, "mix");
        assert!(a.tracks.iter().all(|t| t.album_url.is_some()));
        assert!(a.tracks.iter().all(|t| t.stream_url.starts_with("https://")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn live_entry_from_url() {
        // Réseau requis (ignoré par défaut) : page de morceau connue (publique).
        // Morceau rattaché à un album : album_url résolu en absolu.
        let e = entry_from_url("https://noah390.bandcamp.com/track/lacunae", None).unwrap();
        assert_eq!(e.kind, EntryKind::Track);
        assert_eq!(e.title, "Lacunae");
        assert_eq!(e.artist, "Noah");
        assert!(e.art_url.is_some());
        assert_eq!(e.album_url.as_deref(), Some("https://noah390.bandcamp.com/album/lacunae"));
        // Single (pas d'album) : album_url absent, l'entrée reste valide.
        let e = entry_from_url("https://zzward.bandcamp.com/track/forget-about-us", None).unwrap();
        assert_eq!(e.kind, EntryKind::Track);
        assert_eq!(e.title, "Forget About Us");
        assert_eq!(e.album_url, None);
        // Une URL de playlist n'est pas une entrée valide ; hors bandcamp = refusé.
        assert!(entry_from_url("https://bandcamp.com/dan2bit/playlist/red-hat-signers", None).is_err());
        assert!(entry_from_url("https://example.com/track/x", None).is_err());
    }
}
