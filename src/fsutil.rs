//! Utilitaires partagés par les modules de persistance : dossiers XDG de l'appli, écriture atomique
//! privée (0600), plafonnement d'un dossier de cache et horloge en secondes Unix.

use std::fs;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Verrou global des fichiers JSON de l'appli (playlists locales, index des téléchargements).
/// Ces fichiers sont modifiés par cycles « lire → modifier → réécrire » : l'écriture atomique évite
/// la corruption, mais pas la perte d'une mise à jour quand deux threads font le cycle en même temps.
/// À tenir pendant tout le cycle, jamais pendant une requête réseau, et sans l'imbriquer (non réentrant).
/// Ne protège qu'à l'intérieur d'un processus (pas le CLI et l'interface lancés en même temps).
static STORE_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn store_lock() -> MutexGuard<'static, ()> {
    // Un thread qui a paniqué ne doit pas bloquer à jamais les écritures suivantes : le fichier,
    // lui, est toujours cohérent (écriture atomique).
    STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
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
pub(crate) fn now_secs() -> u64 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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
