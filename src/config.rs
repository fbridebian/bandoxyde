//! Configuration persistante de l'appli : `~/.config/bandoxyde/config.json` (droits 0600,
//! écriture atomique tmp + renommage). Pour l'instant : le répertoire de téléchargement mp3,
//! surchargeable — par défaut `offline::data_root()` (`~/.local/share/bandoxyde/music`).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// Répertoire de téléchargement mp3 choisi dans l'appli (`None` = valeur par défaut).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_dir: Option<PathBuf>,
    /// Collection : artistes classés de A à Z (sinon par dernier ajout).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collection_sort_az: bool,
    /// Souhaits : artistes classés de A à Z (sinon par dernier ajout).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wishlist_sort_az: bool,
}

fn base_dir() -> Option<PathBuf> {
    match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(x) => Some(PathBuf::from(x)),
        None => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")),
    }
}

fn dir_in(base: &Path) -> PathBuf {
    base.join("bandoxyde")
}

fn path_in(base: &Path) -> PathBuf {
    dir_in(base).join("config.json")
}

/// Charge la config ; fichier absent ou illisible -> valeurs par défaut (jamais de panic).
pub fn load() -> Config {
    base_dir().map(|b| load_in(&b)).unwrap_or_default()
}

pub(crate) fn load_in(base: &Path) -> Config {
    let Ok(raw) = fs::read(path_in(base)) else { return Config::default() };
    serde_json::from_slice(&raw).unwrap_or_default()
}

pub fn save(c: &Config) -> Result<()> {
    let base = base_dir().context("HOME non défini")?;
    save_in(&base, c)
}

pub(crate) fn save_in(base: &Path, c: &Config) -> Result<()> {
    let dir = dir_in(base);
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let p = path_in(base);
    let tmp = p.with_extension("json.tmp");
    let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(&serde_json::to_vec(c)?)?;
    drop(f);
    fs::rename(&tmp, &p)?; // écriture atomique
    Ok(())
}

/// Répertoire de téléchargement effectif : celui enregistré, sinon le défaut de l'appli.
pub fn download_dir() -> PathBuf {
    let configured = base_dir().and_then(|b| load_in(&b).download_dir);
    configured.unwrap_or_else(|| crate::offline::data_root().unwrap_or_else(|_| PathBuf::from(".")))
}

/// Enregistre le répertoire de téléchargement par défaut (utilisé par CLI et GTK).
pub fn set_download_dir(dir: &Path) -> Result<()> {
    let mut c = load();
    c.download_dir = Some(dir.to_path_buf());
    save(&c)
}

/// Enregistre l'ordre des artistes de Collection (`wishlist` = faux) ou de Souhaits (`wishlist` = vrai).
pub fn set_sort_az(wishlist: bool, az: bool) -> Result<()> {
    let mut c = load();
    if wishlist {
        c.wishlist_sort_az = az;
    } else {
        c.collection_sort_az = az;
    }
    save(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // Absent -> défaut.
        assert!(load_in(&base).download_dir.is_none());
        let c = Config { download_dir: Some(PathBuf::from("/tmp/ma-musique")), ..Config::default() };
        save_in(&base, &c).unwrap();
        assert_eq!(load_in(&base).download_dir, Some(PathBuf::from("/tmp/ma-musique")));
        // Fichier illisible -> défaut, pas de panic.
        fs::write(path_in(&base), b"pas du json").unwrap();
        assert!(load_in(&base).download_dir.is_none());
        // Droits 0600 sur le fichier.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            save_in(&base, &c).unwrap();
            let md = fs::metadata(path_in(&base)).unwrap();
            assert_eq!(md.permissions().mode() & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&base);
    }
}
