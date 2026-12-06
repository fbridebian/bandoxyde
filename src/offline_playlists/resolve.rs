//! Résolution des entrées en pistes jouables : `entry_from_url` (une page → une entrée) et `load_as_album` (une playlist → un album, ses
//! pages rechargées en parallèle borné, ou relues depuis le disque si l'album est téléchargé).

use super::ops::get_in;
use super::{config_base, LocalEntry, LocalPlaylist};
use crate::bandcamp::{self, Album, AlbumInfo, ItemKind, Track};
use anyhow::{anyhow, bail, Context, Result};
use std::path::Path;

/// Threads qui rechargent en parallèle les pages d'une playlist locale.
const LOAD_THREADS: usize = 4;

/// Construit l'entrée correspondant à une URL de page Bandcamp (morceau ou album) :
/// récupère titre/artiste/pochette sur la page (avec le cookie si fourni).
pub fn entry_from_url(url: &str, identity: Option<&str>) -> Result<LocalEntry> {
    let url = url.trim();
    // `page_kind` vérifie aussi https et l'hôte bandcamp.com.
    let kind = bandcamp::page_kind(url).context("l'URL doit être une page Bandcamp /album/… ou /track/…")?;
    let html = bandcamp::fetch_page(url, identity)?;
    let info = bandcamp::parse_album_info(&html, url)?;
    // Sur une page de morceau, la racine de data-tralbum donne l'album d'origine (déjà lu, rendu absolu et filtré par `parse_album_info`).
    let album_url = if kind == ItemKind::Track { info.page_album_url } else { None };
    Ok(LocalEntry {
        kind,
        url: url.to_string(),
        title: if info.title.is_empty() { "(sans titre)".into() } else { info.title },
        artist: info.artist,
        art_url: info.art_url,
        album_url,
    })
}

/// Assemble une playlist locale en « album » jouable à partir des pages résolues.
pub(super) fn assemble(pl: &LocalPlaylist, resolved: &[(&LocalEntry, Result<Album>)]) -> Result<Album> {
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

pub(super) fn load_as_album_in(base: &Path, name: &str, identity: Option<&str>) -> Result<Album> {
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
