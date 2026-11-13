//! Cache disque des infos d'album (`~/.cache/bcplayer/albums/`) : en lecture de playlist,
//! l'en-tête reprend les infos de l'album de chaque piste — le cache rend ce chargement
//! instantané (la première fois seule, on attend le réseau). Une entrée périmée (> 7 jours)
//! est servie tout de suite et rafraîchie en arrière-plan.

use crate::bandcamp::{self, AlbumInfo};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const FRESH_SECS: u64 = 7 * 86_400;
/// Nombre maximal d'entrées gardées sur disque (au-delà, les plus anciennes partent).
const MAX_ENTRIES: usize = 2000;

#[derive(Serialize, Deserialize)]
struct Entry {
    at: u64,
    info: AlbumInfo,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn base() -> Option<PathBuf> {
    match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(x) => Some(PathBuf::from(x)),
        None => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")),
    }
}

fn path_in(base: &std::path::Path, url: &str) -> PathBuf {
    let mut h = DefaultHasher::new();
    url.hash(&mut h);
    base.join("bcplayer").join("albums").join(format!("{:016x}.json", h.finish()))
}

fn read_in(base: &std::path::Path, url: &str) -> Option<Entry> {
    let raw = fs::read(path_in(base, url)).ok()?;
    serde_json::from_slice(&raw).ok() // fichier illisible ou ancien format : on repart du réseau
}

fn read(url: &str) -> Option<Entry> {
    base().and_then(|b| read_in(&b, url))
}

fn write_in(base: &std::path::Path, url: &str, info: &AlbumInfo) -> Result<()> {
    let p = path_in(base, url);
    if let Some(d) = p.parent() {
        fs::create_dir_all(d)?;
    }
    let entry = Entry { at: now(), info: info.clone() };
    // écriture atomique 0600 (tmp unique : deux threads de rafraîchissement peuvent viser la même URL)
    crate::covers::write_atomic_private(&p, &serde_json::to_vec(&entry)?)?;
    if let Some(dir) = p.parent() {
        crate::covers::evict_oldest(dir, MAX_ENTRIES); // plafond du cache disque
    }
    Ok(())
}

fn write(url: &str, info: &AlbumInfo) -> Result<()> {
    let b = base().context("dossier de cache introuvable")?;
    write_in(&b, url, info)
}

fn refresh(url: &str, identity: Option<&str>) {
    let url = url.to_string();
    let id = identity.map(str::to_string);
    std::thread::spawn(move || {
        if let Ok(info) = bandcamp::fetch_album_info_auth(&url, id.as_deref()) {
            let _ = write(&url, &info);
        }
    });
}

/// Infos d'album : servies depuis le cache si présentes (rafraîchies en arrière-plan si
/// périmées), sinon téléchargées puis mises en cache.
pub fn album_info(url: &str, identity: Option<&str>) -> Result<AlbumInfo> {
    if let Some(e) = read(url) {
        if now().saturating_sub(e.at) >= FRESH_SECS {
            refresh(url, identity);
        }
        return Ok(e.info);
    }
    let info = bandcamp::fetch_album_info_auth(url, identity)?;
    let _ = write(url, &info);
    Ok(info)
}

/// Vrai si les infos de cette URL sont déjà en cache (même périmées).
pub fn cached(url: &str) -> bool {
    read(url).is_some()
}

/// Pré-chargement en arrière-plan des infos d'album (si absentes du cache).
pub fn prefetch(url: &str, identity: Option<&str>) {
    if read(url).is_some() {
        return;
    }
    refresh(url, identity);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::Release;

    #[test]
    fn roundtrip() {
        // Base explicite (pas de variable d'environnement) : les tests restent parallèles.
        let d = std::env::temp_dir().join(format!("bcplayer-test-infocache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let info = AlbumInfo {
            url: "https://a.bandcamp.com/album/x".into(),
            title: "Lacunae".into(),
            artist: "Noah".into(),
            release: Some(Release { day: 1, month: 2, year: 2023 }),
            tags: vec!["ambient".into(), "drone".into()],
            about: Some("Un album calme.".into()),
            credits: None,
            art_url: Some("https://f4.bcbits.com/img/a123_10.jpg".into()),
            page_album_url: None,
            track_count: 6,
            duration_secs: 1140.0,
        };
        write_in(&d, "https://a.bandcamp.com/album/x", &info).unwrap();
        let e = read_in(&d, "https://a.bandcamp.com/album/x").unwrap();
        assert_eq!(e.info.title, "Lacunae");
        assert_eq!(e.info.release, Some(Release { day: 1, month: 2, year: 2023 }));
        assert_eq!(e.info.tags, vec!["ambient", "drone"]);
        assert_eq!(e.info.art_url.as_deref(), Some("https://f4.bcbits.com/img/a123_10.jpg"));
        // entrée fraîche servie telle quelle, périmée rafraîchie : dans les deux cas on a l'info
        assert!(now().saturating_sub(e.at) < FRESH_SECS);
        // URL inconnue : pas de cache
        assert!(read_in(&d, "https://a.bandcamp.com/album/autre").is_none());
        let _ = fs::remove_dir_all(&d);
    }
}
