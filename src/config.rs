//! Configuration persistante de l'appli : `~/.config/bandoxyde/config.json` (droits 0600,
//! écriture atomique tmp + renommage). Le répertoire de téléchargement mp3, surchargeable — par défaut
//! `fsutil::data_root()` (`~/.local/share/bandoxyde/music`) —, l'ordre des artistes de Collection / Souhaits / Téléchargés et les
//! sources affichées par l'onglet Playlists (locales, en ligne).

use crate::lock::lock_or_recover;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

/// Sources affichées par l'onglet Playlists : un seul état à la fois (« tout masqué » n'existe pas).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaylistSources {
    /// Playlists locales et du compte.
    #[default]
    All,
    /// Playlists locales seulement.
    Local,
    /// Playlists du compte (en ligne) seulement.
    Online,
}

impl PlaylistSources {
    /// Les deux cases (locales, en ligne) → source ; aucune ou les deux cochées : tout est affiché.
    pub fn from_shown(local: bool, online: bool) -> Self {
        match (local, online) {
            (true, false) => Self::Local,
            (false, true) => Self::Online,
            _ => Self::All,
        }
    }

    /// Les playlists locales sont-elles affichées ?
    pub fn shows_local(self) -> bool {
        self != Self::Online
    }

    /// Les playlists du compte sont-elles affichées ?
    pub fn shows_online(self) -> bool {
        self != Self::Local
    }

    fn is_all(&self) -> bool {
        *self == Self::All
    }
}

/// Réglages persistants de l'appli, gardés dans `config.json` (voir le début du module).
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
    /// Onglet Playlists : sources affichées (toutes par défaut).
    #[serde(default, skip_serializing_if = "PlaylistSources::is_all")]
    pub playlists_sources: PlaylistSources,
    /// Onglet Téléchargés : artistes classés par dernier téléchargement (sinon de A à Z).
    #[serde(default, rename = "local_sort_recent", skip_serializing_if = "std::ops::Not::not")]
    pub offline_sort_recent: bool,
}

impl Config {
    /// Répertoire de téléchargement effectif de cette configuration : celui enregistré, sinon le défaut de l'appli. Ne touche pas au
    /// disque : une interface qui a déjà lu sa configuration (`load`) l'utilise à la place de `download_dir`.
    pub fn effective_download_dir(&self) -> PathBuf {
        self.download_dir.clone().unwrap_or_else(|| crate::fsutil::data_root().unwrap_or_else(|_| PathBuf::from(".")))
    }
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
///
/// Une copie en mémoire est gardée et relue seulement quand le fichier change (même principe que `offline::shared_index`) : les
/// appelants fréquents (`download_dir`, donc `offline::offline_roots`, appelé à chaque pochette locale et à chaque piste préchargée)
/// ne coûtent plus qu'un `stat`. Une écriture par ce processus (`save_in`) ou par un autre (CLI) est vue au prochain appel.
pub fn load() -> Config {
    base_dir().map(|b| load_cached_in(&b)).unwrap_or_default()
}

/// Empreinte du fichier de configuration (date de modification + taille) : change dès qu'il est réécrit, par ce processus ou un autre.
type ConfigStamp = (SystemTime, u64);
/// Empreinte au moment de la lecture (`None` : fichier absent) et configuration lue.
type CachedConfig = (Option<ConfigStamp>, Config);
static CONFIG_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedConfig>>> = OnceLock::new();

/// Prend `CONFIG_CACHE` (jamais pendant une lecture de fichier ; ordre des verrous : voir `THREADS.md`).
fn config_cache() -> MutexGuard<'static, HashMap<PathBuf, CachedConfig>> {
    lock_or_recover(CONFIG_CACHE.get_or_init(Default::default))
}

fn config_stamp(path: &Path) -> Option<ConfigStamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Comme `load_in`, avec la copie en mémoire de `load` : le fichier n'est relu que si son empreinte a changé.
pub(crate) fn load_cached_in(base: &Path) -> Config {
    let path = path_in(base);
    let stamp = config_stamp(&path);
    if let Some((cached_stamp, config)) = config_cache().get(&path) {
        if *cached_stamp == stamp {
            return config.clone();
        }
    }
    // Lecture hors verrou. L'empreinte a été prise avant : si le fichier change entre-temps, elle sera différente au prochain
    // appel et le fichier sera relu (jamais l'inverse).
    let config = load_in(base);
    config_cache().insert(path, (stamp, config.clone()));
    config
}

/// Lit la configuration dans `base` ; fichier absent ou illisible : valeurs par défaut.
pub(crate) fn load_in(base: &Path) -> Config {
    crate::fsutil::load_json(&path_in(base)).unwrap_or_default()
}

/// Lit la configuration dans `base` pour la MODIFIER puis la réécrire (`update_in`) : un réglage ne doit pas détruire les autres.
/// Absente : valeurs par défaut. Illisible : mise de côté sous `config.json.corrupt-<date>` avant de repartir des valeurs par
/// défaut (voir `fsutil::load_json_for_update`).
fn load_for_update_in(base: &Path) -> Result<Config> {
    crate::fsutil::load_json_for_update(&path_in(base))
}

/// Cycle « lire → modifier → réécrire » de la configuration, sous `store_lock` : deux réglages changés en même temps (threads de
/// l'interface, ou client terminal et interface) ne s'écrasent pas. Tous les `set_*` passent par ici.
fn update(change: impl FnOnce(&mut Config)) -> Result<()> {
    update_in(&base_dir().context("HOME non défini")?, change)
}

/// Comme `update`, dans le dossier `base` indiqué.
fn update_in(base: &Path, change: impl FnOnce(&mut Config)) -> Result<()> {
    let _guard = crate::fsutil::store_lock();
    let mut c = load_for_update_in(base)?;
    change(&mut c);
    save_in(base, &c)
}

/// Enregistre la configuration dans le dossier `base`. Réservé à `update_in` (qui tient `store_lock` pendant tout le cycle lire →
/// modifier → réécrire, voir `THREADS.md`) et aux tests : pas d'API publique qui réécrive le fichier sans ce verrou.
pub(crate) fn save_in(base: &Path, c: &Config) -> Result<()> {
    let path = path_in(base);
    let saved = crate::fsutil::save_json_durable(&path, c); // dossier 0700, fichier 0600, atomique et durable
    config_cache().remove(&path); // la copie en mémoire est périmée (même en cas d'échec : le fichier a pu changer)
    saved
}

/// Répertoire de téléchargement effectif : celui enregistré, sinon le défaut de l'appli.
pub fn download_dir() -> PathBuf {
    load().effective_download_dir()
}

/// Enregistre le répertoire de téléchargement par défaut (utilisé par CLI et GTK).
pub fn set_download_dir(dir: &Path) -> Result<()> {
    update(|c| c.download_dir = Some(dir.to_path_buf()))
}

/// Enregistre l'ordre des artistes de Collection (`wishlist` = faux) ou de Souhaits (`wishlist` = vrai).
pub fn set_sort_az(wishlist: bool, az: bool) -> Result<()> {
    update(|c| {
        if wishlist {
            c.wishlist_sort_az = az;
        } else {
            c.collection_sort_az = az;
        }
    })
}

/// Enregistre l'ordre des artistes de l'onglet Téléchargés : par dernier téléchargement (`recent`) ou de A à Z.
pub fn set_offline_sort_recent(recent: bool) -> Result<()> {
    update(|c| c.offline_sort_recent = recent)
}

/// Enregistre les sources affichées par l'onglet Playlists.
pub fn set_playlist_sources(sources: PlaylistSources) -> Result<()> {
    update(|c| c.playlists_sources = sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn config_aller_retour() {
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
        assert_eq!(c.playlists_sources, PlaylistSources::All);
        // Un réglage se relit sans détruire les autres.
        let c =
            Config { download_dir: Some(PathBuf::from("/tmp/ma-musique")), playlists_sources: PlaylistSources::Local, ..Config::default() };
        save_in(&base, &c).unwrap();
        let back = load_in(&base);
        assert_eq!(back.playlists_sources, PlaylistSources::Local);
        assert!(back.playlists_sources.shows_local() && !back.playlists_sources.shows_online());
        assert_eq!(back.download_dir, Some(PathBuf::from("/tmp/ma-musique")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn ordre_des_telecharges_a_z_par_defaut_et_sans_effet_sur_le_reste() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-local-sort-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        assert!(!load_in(&base).offline_sort_recent);
        let c = Config { download_dir: Some(PathBuf::from("/tmp/ma-musique")), offline_sort_recent: true, ..Config::default() };
        save_in(&base, &c).unwrap();
        let back = load_in(&base);
        assert!(back.offline_sort_recent);
        assert_eq!(back.download_dir, Some(PathBuf::from("/tmp/ma-musique")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn reglages_modifies_en_meme_temps_ne_se_perdent_pas() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-concurrent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // Chaque thread change un réglage différent, plusieurs fois : sans verrou, une lecture périmée en efface d'autres.
        let changes: [fn(&mut Config); 5] = [
            |c| c.collection_sort_az = true,
            |c| c.wishlist_sort_az = true,
            |c| c.offline_sort_recent = true,
            |c| c.playlists_sources = PlaylistSources::Online,
            |c| c.download_dir = Some(PathBuf::from("/tmp/ma-musique")),
        ];
        std::thread::scope(|s| {
            for change in changes {
                let base = &base;
                s.spawn(move || {
                    for _ in 0..20 {
                        update_in(base, change).unwrap();
                    }
                });
            }
        });
        let c = load_in(&base);
        assert!(c.collection_sort_az && c.wishlist_sort_az && c.offline_sort_recent);
        assert_eq!(c.playlists_sources, PlaylistSources::Online);
        assert_eq!(c.download_dir, Some(PathBuf::from("/tmp/ma-musique")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn dossier_de_telechargement_effectif() {
        let c = Config { download_dir: Some(PathBuf::from("/tmp/ma-musique")), ..Config::default() };
        assert_eq!(c.effective_download_dir(), PathBuf::from("/tmp/ma-musique"));
        // Sans réglage : le défaut de l'appli (jamais vide).
        assert!(!Config::default().effective_download_dir().as_os_str().is_empty());
    }

    #[test]
    fn copie_en_memoire_relue_seulement_quand_le_fichier_change() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-config-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // Absent : valeurs par défaut.
        assert!(load_cached_in(&base).download_dir.is_none());
        // Une écriture par `save_in` périme la copie : la valeur suivante est relue.
        let c = Config { download_dir: Some(PathBuf::from("/tmp/a")), ..Config::default() };
        save_in(&base, &c).unwrap();
        assert_eq!(load_cached_in(&base).download_dir, Some(PathBuf::from("/tmp/a")));
        // Fichier réécrit avec la même taille et la même date de modification : la copie en mémoire est servie, sans relire.
        let path = path_in(&base);
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        let text = fs::read_to_string(&path).unwrap().replace("/tmp/a", "/tmp/b");
        fs::write(&path, text).unwrap();
        fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(before).unwrap();
        assert_eq!(load_cached_in(&base).download_dir, Some(PathBuf::from("/tmp/a")));
        // Taille différente (écriture par un autre processus, par exemple) : le fichier est relu.
        fs::write(&path, br#"{"download_dir":"/tmp/plus-long"}"#).unwrap();
        assert_eq!(load_cached_in(&base).download_dir, Some(PathBuf::from("/tmp/plus-long")));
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
