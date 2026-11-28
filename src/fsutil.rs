//! Utilitaires partagés par les modules de persistance : dossiers XDG de l'appli, écriture atomique
//! privée (0600), lecture / écriture JSON, plafonnement d'un dossier de cache et horloge en secondes Unix.

use crate::lock::lock_or_recover;
use anyhow::Result;
use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// Verrou global des fichiers JSON de l'appli (playlists locales, index des téléchargements).
/// Ces fichiers sont modifiés par cycles « lire → modifier → réécrire » : l'écriture atomique évite
/// la corruption, mais pas la perte d'une mise à jour quand deux threads font le cycle en même temps.
/// À tenir pendant tout le cycle, jamais pendant une requête réseau, et sans l'imbriquer (non réentrant).
/// Protège aussi entre processus (le client terminal et l'interface lancés en même temps) : un verrou `flock` sur
/// `<config>/bandoxyde/store.lock` s'ajoute au verrou du processus. Si ce fichier ne peut pas être ouvert, seul le verrou
/// du processus reste en place (comme avant).
static STORE_LOCK: Mutex<()> = Mutex::new(());

// Seul recours à `unsafe` du projet (`unsafe_code = "deny"` dans `Cargo.toml`) : `flock(2)` n'a pas d'équivalent stable dans la bibliothèque
// standard (`File::lock` date de Rust 1.89, le projet vise 1.88).
#[allow(unsafe_code)]
extern "C" {
    fn flock(fd: std::os::raw::c_int, operation: std::os::raw::c_int) -> std::os::raw::c_int;
}
/// Verrou exclusif (valeur de `LOCK_EX` sous Linux).
const LOCK_EX: std::os::raw::c_int = 2;

/// Verrou tenu pendant tout un cycle « lire → modifier → réécrire ». Relâché à la destruction : le verrou du processus,
/// puis la fermeture du fichier, qui libère le `flock`.
pub(crate) struct StoreGuard {
    _process: MutexGuard<'static, ()>,
    _file: Option<fs::File>,
}

/// Prend le verrou exclusif `flock` sur `file` (bloquant) ; `Err` avec l'erreur du système si le verrou n'est pas disponible.
#[allow(unsafe_code)]
fn flock_exclusive(file: &fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY : `file` est un descripteur valide pendant tout l'appel.
    if unsafe { flock(file.as_raw_fd(), LOCK_EX) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Ouvre (en le créant au besoin) le fichier de verrou et attend d'obtenir le verrou exclusif.
fn lock_file() -> Option<fs::File> {
    let path = config_base()?.join("bandoxyde").join("store.lock");
    fs::DirBuilder::new().recursive(true).mode(0o700).create(path.parent()?).ok()?;
    let file = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(&path).ok()?;
    loop {
        match flock_exclusive(&file) {
            Ok(()) => return Some(file),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None, // verrou indisponible (système de fichiers sans flock…) : on se contente de celui du processus
        }
    }
}

/// Prend le verrou d'écriture des fichiers de données (verrou du processus, puis `flock`). À garder pendant tout un cycle
/// lire → modifier → réécrire.
pub(crate) fn store_lock() -> StoreGuard {
    // Un thread qui a paniqué ne doit pas bloquer à jamais les écritures suivantes : le fichier,
    // lui, est toujours cohérent (écriture atomique).
    let process = lock_or_recover(&STORE_LOCK);
    StoreGuard { _process: process, _file: lock_file() }
}

/// `$VAR` s'il est défini et non vide, sinon `$HOME/<home_fallback>` (convention XDG).
fn xdg_base(var: &str, home_fallback: &str) -> Option<PathBuf> {
    match std::env::var_os(var).filter(|v| !v.is_empty()) {
        Some(x) => Some(PathBuf::from(x)),
        None => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(home_fallback)),
    }
}

/// `$XDG_CONFIG_HOME`, sinon `~/.config`.
pub(crate) fn config_base() -> Option<PathBuf> {
    xdg_base("XDG_CONFIG_HOME", ".config")
}

/// `$XDG_CACHE_HOME`, sinon `~/.cache`.
pub(crate) fn cache_base() -> Option<PathBuf> {
    xdg_base("XDG_CACHE_HOME", ".cache")
}

/// `$XDG_DATA_HOME`, sinon `~/.local/share`.
pub(crate) fn data_base() -> Option<PathBuf> {
    xdg_base("XDG_DATA_HOME", ".local/share")
}

/// Hash FNV-1a 64 bits d'une chaîne : stable d'une version de Rust à l'autre (contrairement à
/// `DefaultHasher`, dont l'algorithme n'est pas garanti), donc adapté aux noms de fichiers de cache.
pub(crate) fn stable_hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Secondes écoulées depuis l'epoch Unix (0 si l'horloge est avant 1970).
pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Cadence du ménage des caches disque : `evict_oldest` liste et `stat` tout le dossier (jusqu'à
/// quelques milliers de fichiers), trop coûteux pour chaque écriture. Le plafond peut donc être
/// dépassé d'au plus `EVICT_EVERY - 1` fichiers entre deux ménages.
pub(crate) const EVICT_EVERY: u64 = 50;

/// Compteur d'écritures d'un cache : `tick()` est vrai une fois toutes les `every` écritures,
/// la première comprise (un dossier déjà trop plein au lancement est donc nettoyé dès la 1re écriture).
pub(crate) struct EvictCounter {
    n: std::sync::atomic::AtomicU64,
    every: u64,
}

impl EvictCounter {
    pub(crate) const fn new(every: u64) -> Self {
        Self { n: std::sync::atomic::AtomicU64::new(0), every }
    }

    /// À appeler après chaque écriture ; vrai quand il faut lancer le ménage.
    pub(crate) fn tick(&self) -> bool {
        // `checked_rem` plutôt que `% == 0` / `is_multiple_of` (stable seulement depuis Rust 1.90, le projet vise 1.88).
        self.n.fetch_add(1, std::sync::atomic::Ordering::Relaxed).checked_rem(self.every) == Some(0)
    }
}

/// Supprime les entrées les plus anciennes (mtime) pour revenir sous `max_files`.
pub(crate) fn evict_oldest(dir: &Path, max_files: usize) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, PathBuf)> =
        rd.filter_map(|e| e.ok()).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    let excess = files.len().saturating_sub(max_files);
    if excess == 0 {
        return;
    }
    files.sort_by_key(|(mt, _)| *mt);
    for (_, p) in files.into_iter().take(excess) {
        let _ = fs::remove_file(p);
    }
}

/// Écriture atomique (fichier tmp unique + rename) en mode 0600, pour les fichiers pouvant
/// contenir des données personnelles (URLs de pages, pochettes de playlists privées…).
/// Le fichier n'est jamais lisible par un autre utilisateur, même pendant l'écriture.
pub(crate) fn write_atomic_private(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let tmp = p.with_extension(format!("tmp-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    {
        let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
    }
    if let Err(e) = fs::rename(&tmp, p) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Comme `write_atomic_private`, en créant d'abord le dossier parent (mode 0700) s'il manque.
pub(crate) fn save_private(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = p.parent() {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    write_atomic_private(p, bytes)
}

/// Lit et décode un fichier JSON ; `None` s'il est absent, illisible ou d'un ancien format (l'appelant repart alors de zéro).
pub(crate) fn load_json<T: DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(p).ok()?).ok()
}

/// Écrit `value` en JSON compact par `save_private` (dossier parent créé en 0700, fichier en 0600, écriture atomique).
pub(crate) fn save_json<T: Serialize + ?Sized>(p: &Path, value: &T) -> Result<()> {
    save_private(p, &serde_json::to_vec(value)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn json_aller_retour() {
        use std::collections::HashMap;
        let d = std::env::temp_dir().join(format!("bandoxyde-test-json-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let p = d.join("sous").join("x.json");
        assert_eq!(load_json::<HashMap<String, u32>>(&p), None); // absent
        let m = HashMap::from([("a".to_string(), 1_u32)]);
        save_json(&p, &m).unwrap(); // crée le dossier manquant
        assert_eq!(load_json::<HashMap<String, u32>>(&p), Some(m));
        fs::write(&p, b"pas du json").unwrap();
        assert_eq!(load_json::<HashMap<String, u32>>(&p), None); // illisible
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn hash_stable() {
        // Valeurs de référence FNV-1a 64 bits : si elles changent, les caches sur disque deviennent orphelins.
        assert_eq!(stable_hash(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(stable_hash("a"), 0xaf63_dc4c_8601_ec8c);
        assert_ne!(stable_hash("https://a.bandcamp.com/album/x"), stable_hash("https://a.bandcamp.com/album/y"));
    }

    #[test]
    fn ecriture_atomique_privee() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let p = d.join("sous").join("x.bin");
        save_private(&p, b"hello").unwrap(); // crée le dossier manquant
        assert_eq!(fs::read(&p).unwrap(), b"hello");
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(p.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        write_atomic_private(&p, b"salut").unwrap(); // remplace
        assert_eq!(fs::read(&p).unwrap(), b"salut");
        // pas de fichier tmp qui traîne
        assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn compteur_de_menage() {
        let c = EvictCounter::new(50);
        assert_eq!((0..120).filter(|_| c.tick()).count(), 3); // écritures 0, 50 et 100 sur 120
        let c = EvictCounter::new(50);
        assert!(c.tick(), "la première écriture déclenche un ménage");
        assert!((1..50).all(|_| !c.tick()));
        assert!(c.tick());
    }

    #[test]
    fn eviction_garde_les_plus_recentes() {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-evict-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        for i in 0..5_u64 {
            let p = d.join(format!("f{i}"));
            fs::write(&p, b"x").unwrap();
            let t = SystemTime::UNIX_EPOCH + Duration::from_secs(i);
            fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        }
        evict_oldest(&d, 3);
        let mut left: Vec<String> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left, vec!["f2", "f3", "f4"]);
        evict_oldest(&d, 100); // sous le plafond : rien à faire
        assert_eq!(fs::read_dir(&d).unwrap().count(), 3);
        let _ = fs::remove_dir_all(&d);
    }
}
