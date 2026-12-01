//! Configuration persistante de l'appli : `~/.config/bandoxyde/config.json` (droits 0600,
//! écriture atomique tmp + renommage). Le répertoire de téléchargement mp3, surchargeable — par défaut
//! `offline::data_root()` (`~/.local/share/bandoxyde/music`) —, l'ordre des artistes de Collection / Souhaits et les sources affichées par
//! l'onglet Playlists (locales, en ligne).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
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
    /// Onglet Playlists : playlists locales masquées (sinon affichées).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub playlists_hide_local: bool,
    /// Onglet Playlists : playlists du compte (en ligne) masquées (sinon affichées).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub playlists_hide_online: bool,
}

fn base_dir() -> Option<PathBuf> {
    crate::fsutil::config_base()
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

/// Lit la configuration dans `base` ; fichier absent ou illisible : valeurs par défaut.
pub(crate) fn load_in(base: &Path) -> Config {
    crate::fsutil::load_json(&path_in(base)).unwrap_or_default()
}

/// Lit la configuration pour la MODIFIER puis la réécrire (`set_download_dir`, `set_sort_az`) : un réglage ne doit pas détruire les
/// autres. Absente : valeurs par défaut. Illisible : mise de côté sous `config.json.corrupt-<date>` avant de repartir des valeurs par
/// défaut (voir `fsutil::load_json_for_update`).
fn load_for_update() -> Result<Config> {
    load_for_update_in(&base_dir().context("HOME non défini")?)
}

/// Comme `load_for_update`, dans le dossier `base` indiqué.
fn load_for_update_in(base: &Path) -> Result<Config> {
    crate::fsutil::load_json_for_update(&path_in(base))
}

/// Enregistre la configuration dans le dossier de configuration de l'utilisateur.
pub fn save(c: &Config) -> Result<()> {
    let base = base_dir().context("HOME non défini")?;
    save_in(&base, c)
}

/// Comme `save`, dans le dossier `base` indiqué.
pub(crate) fn save_in(base: &Path, c: &Config) -> Result<()> {
    crate::fsutil::save_json_durable(&path_in(base), c) // dossier 0700, fichier 0600, atomique et durable
}

/// Répertoire de téléchargement effectif : celui enregistré, sinon le défaut de l'appli.
pub fn download_dir() -> PathBuf {
    let configured = base_dir().and_then(|b| load_in(&b).download_dir);
    configured.unwrap_or_else(|| crate::offline::data_root().unwrap_or_else(|_| PathBuf::from(".")))
}

/// Enregistre le répertoire de téléchargement par défaut (utilisé par CLI et GTK).
pub fn set_download_dir(dir: &Path) -> Result<()> {
    let mut c = load_for_update()?;
    c.download_dir = Some(dir.to_path_buf());
    save(&c)
}

/// Enregistre l'ordre des artistes de Collection (`wishlist` = faux) ou de Souhaits (`wishlist` = vrai).
pub fn set_sort_az(wishlist: bool, az: bool) -> Result<()> {
    let mut c = load_for_update()?;
    if wishlist {
        c.wishlist_sort_az = az;
    } else {
        c.collection_sort_az = az;
    }
    save(&c)
}

/// Enregistre les sources affichées par l'onglet Playlists : les playlists locales (`local`) et celles du compte (`online`).
pub fn set_playlist_sources(local: bool, online: bool) -> Result<()> {
    let mut c = load_for_update()?;
    c.playlists_hide_local = !local;
    c.playlists_hide_online = !online;
    save(&c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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

    #[test]
    fn sources_des_playlists_toutes_affichees_par_defaut() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-sources-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // Absent : tout est affiché.
        let c = load_in(&base);
        assert!(!c.playlists_hide_local && !c.playlists_hide_online);
        // Un réglage se relit sans détruire les autres.
        let c = Config { download_dir: Some(PathBuf::from("/tmp/ma-musique")), playlists_hide_local: true, ..Config::default() };
        save_in(&base, &c).unwrap();
        let back = load_in(&base);
        assert!(back.playlists_hide_local && !back.playlists_hide_online);
        assert_eq!(back.download_dir, Some(PathBuf::from("/tmp/ma-musique")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn config_illisible_mise_de_cote_avant_modification() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-aside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let c = Config { download_dir: Some(PathBuf::from("/tmp/ma-musique")), ..Config::default() };
        save_in(&base, &c).unwrap();
        assert_eq!(load_for_update_in(&base).unwrap().download_dir, Some(PathBuf::from("/tmp/ma-musique")));
        // Abîmée : la modification repart des valeurs par défaut, mais l'ancien contenu est conservé à côté.
        fs::write(path_in(&base), b"pas du json").unwrap();
        assert!(load_for_update_in(&base).unwrap().download_dir.is_none());
        let aside: Vec<_> = fs::read_dir(dir_in(&base)).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
        assert_eq!(aside.len(), 1);
        assert!(aside[0].file_name().unwrap().to_string_lossy().starts_with("config.json.corrupt-"));
        assert_eq!(fs::read(&aside[0]).unwrap(), b"pas du json");
        let _ = fs::remove_dir_all(&base);
    }
}
