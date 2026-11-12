//! Téléchargement des pochettes, avec cache disque (`~/.cache/bcplayer/covers`).

use crate::bandcamp;
use anyhow::{bail, Result};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

fn cache_path(url: &str) -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".cache"),
    };
    let mut h = DefaultHasher::new();
    url.hash(&mut h);
    Some(base.join("bcplayer").join("covers").join(format!("{:016x}", h.finish())))
}

pub fn fetch(url: &str) -> Result<Vec<u8>> {
    if !url.starts_with("https://") {
        bail!("URL de pochette non sécurisée");
    }
    let path = cache_path(url);
    if let Some(p) = &path {
        if let Ok(bytes) = fs::read(p) {
            if !bytes.is_empty() {
                return Ok(bytes);
            }
        }
    }
    let bytes = bandcamp::download(url)?;
    if let Some(p) = &path {
        if let Some(dir) = p.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(p, &bytes); // le cache est facultatif
    }
    Ok(bytes)
}
