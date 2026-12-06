//! Utilitaires partagés par les modules de persistance : dossiers XDG de l'appli, écriture atomique
//! privée (0600), lecture / écriture JSON, lecture plafonnée (et confinée) d'un fichier venant d'un dossier partagé,
//! plafonnement d'un dossier de cache et horloge en secondes Unix.

use crate::lock::lock_or_recover;
use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// Verrou global des fichiers JSON de l'appli (playlists locales, index des téléchargements).
/// Ces fichiers sont modifiés par cycles « lire → modifier → réécrire » : l'écriture atomique évite
/// la corruption, mais pas la perte d'une mise à jour quand deux threads font le cycle en même temps.
/// À tenir pendant tout le cycle, jamais pendant une requête réseau, et sans l'imbriquer (non réentrant).
/// Protège aussi entre processus (le client terminal et l'interface lancés en même temps) : un verrou de fichier (`File::lock`) sur
/// `<config>/bandoxyde/store.lock` s'ajoute au verrou du processus. Si ce fichier ne peut pas être ouvert, seul le verrou
/// du processus reste en place (comme avant).
static STORE_LOCK: Mutex<()> = Mutex::new(());

/// Verrou tenu pendant tout un cycle « lire → modifier → réécrire ». Relâché à la destruction : le verrou du processus,
/// puis la fermeture du fichier, qui libère le verrou du fichier.
pub(crate) struct StoreGuard {
    _process: MutexGuard<'static, ()>,
    _file: Option<fs::File>,
}

/// Ouvre (en le créant au besoin) le fichier de verrou et attend d'obtenir le verrou exclusif (`File::lock`, bloquant ;
/// `Err` du système si le verrou n'est pas disponible).
fn lock_file() -> Option<fs::File> {
    let path = config_base()?.join("bandoxyde").join("store.lock");
    fs::DirBuilder::new().recursive(true).mode(0o700).create(path.parent()?).ok()?;
    let file = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(&path).ok()?;
    loop {
        match file.lock() {
            Ok(()) => return Some(file),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None, // verrou indisponible (système de fichiers sans verrou…) : on se contente de celui du processus
        }
    }
}

/// Prend le verrou d'écriture des fichiers de données (verrou du processus, puis verrou du fichier). À garder pendant tout un cycle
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

/// Répertoire de téléchargement par défaut dédié à l'application (`<data>/bandoxyde/music`).
pub(crate) fn data_root() -> Result<PathBuf> {
    let base = data_base().context("HOME non défini")?;
    Ok(base.join("bandoxyde").join("music"))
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
        // `checked_rem` plutôt que `% == 0` / `is_multiple_of` (stable seulement depuis Rust 1.90, le projet vise 1.89).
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
/// Pas de `fsync` : pour les caches, qu'on peut refaire. Pour les données de la personne, voir `write_atomic_durable`.
pub(crate) fn write_atomic_private(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic(p, bytes, false)
}

/// Comme `write_atomic_private`, mais durable : le contenu est écrit sur le disque (`fsync`) avant le renommage, et le renommage
/// lui-même l'est ensuite (`fsync` du dossier). Sans cela, une coupure de courant peut laisser un fichier vide ou l'ancien
/// contenu sur certains systèmes de fichiers. Pour les données de la personne (playlists, index des téléchargements, réglages).
pub(crate) fn write_atomic_durable(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic(p, bytes, true)
}

fn write_atomic(p: &Path, bytes: &[u8], durable: bool) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let tmp = p.with_extension(format!("tmp-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let write_tmp = || -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
        if durable {
            f.sync_all()?;
        }
        Ok(())
    };
    if let Err(e) = write_tmp() {
        let _ = fs::remove_file(&tmp); // disque plein, etc. : pas de fichier tmp qui traîne
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, p) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if durable {
        sync_parent_dir(p);
    }
    Ok(())
}

/// Rend durable un renommage dans le dossier de `p` (`fsync` du dossier). Au mieux : certains systèmes de fichiers ne le permettent
/// pas, et le fichier est de toute façon déjà en place.
fn sync_parent_dir(p: &Path) {
    let dir = match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Comme `write_atomic_private`, en créant d'abord le dossier parent (mode 0700) s'il manque.
pub(crate) fn save_private(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    create_parent(p)?;
    write_atomic_private(p, bytes)
}

/// Comme `save_private`, avec `write_atomic_durable` : pour les données de la personne.
pub(crate) fn save_private_durable(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    create_parent(p)?;
    write_atomic_durable(p, bytes)
}

fn create_parent(p: &Path) -> std::io::Result<()> {
    if let Some(dir) = p.parent() {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    Ok(())
}

/// Lit et décode un fichier JSON ; `None` s'il est absent, illisible ou d'un ancien format (l'appelant repart alors de zéro).
pub(crate) fn load_json<T: DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(p).ok()?).ok()
}

/// Lit un fichier JSON pour le MODIFIER puis le réécrire (cycle lire → modifier → réécrire). Absent : valeur par défaut.
/// Illisible (fichier abîmé) : il est d'abord mis de côté sous `<nom>.corrupt-<date>`, pour que la réécriture ne détruise pas la
/// seule copie, puis on repart de la valeur par défaut. Erreur si le fichier ne peut être ni lu ni mis de côté : mieux vaut échouer
/// que perdre les données. Pour une simple consultation, `load_json` suffit (illisible : `None`, rien n'est touché).
pub(crate) fn load_json_for_update<T: DeserializeOwned + Default>(p: &Path) -> Result<T> {
    let raw = match fs::read(p) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(anyhow::Error::from(e).context(format!("lecture de {} impossible", p.display()))),
    };
    match serde_json::from_slice(&raw) {
        Ok(v) => Ok(v),
        Err(e) => {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let aside = p.with_file_name(format!("{name}.corrupt-{}", now_secs()));
            fs::rename(p, &aside).with_context(|| format!("{} est illisible ({e}) et n'a pas pu être mis de côté", p.display()))?;
            crate::diag::report(
                "données",
                format_args!("{} illisible ({e}) : mis de côté dans {}, on repart de zéro", p.display(), aside.display()),
            );
            Ok(T::default())
        }
    }
}

/// Écrit `value` en JSON compact par `save_private` (dossier parent créé en 0700, fichier en 0600, écriture atomique).
pub(crate) fn save_json<T: Serialize + ?Sized>(p: &Path, value: &T) -> Result<()> {
    save_private(p, &serde_json::to_vec(value)?)?;
    Ok(())
}

/// Comme `save_json`, mais durable (`save_private_durable`) : pour les réglages de la personne.
pub(crate) fn save_json_durable<T: Serialize + ?Sized>(p: &Path, value: &T) -> Result<()> {
    save_private_durable(p, &serde_json::to_vec(value)?)?;
    Ok(())
}

/// Lit en entier le fichier `path`, qui doit être un fichier ordinaire d'au plus `max` octets (`what` : « pochette locale », « piste locale »,
/// « album.json »… ouvre les messages d'erreur). Le type est contrôlé avant l'ouverture, car ouvrir un tube nommé bloque jusqu'à l'arrivée d'un
/// écrivain, puis une seconde fois sur le fichier ouvert (le chemin a pu changer entre-temps) ; la lecture s'arrête à `max` + 1 octets : un lien
/// vers `/dev/zero` ne remplit pas la mémoire. Si le chemin vient d'un dossier partagé et doit rester dans des dossiers connus : `read_file_in`.
pub(crate) fn read_file_capped(path: &Path, max: u64, what: &str) -> Result<Vec<u8>> {
    if !fs::metadata(path).with_context(|| format!("{what} : {} introuvable", path.display()))?.is_file() {
        bail!("{what} : ce n'est pas un fichier ordinaire, lecture refusée");
    }
    let file = fs::File::open(path).with_context(|| format!("{what} : lecture de {} impossible", path.display()))?;
    if !file.metadata()?.is_file() {
        bail!("{what} : ce n'est pas un fichier ordinaire, lecture refusée");
    }
    let mut bytes = Vec::new();
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?; // un octet de plus que le plafond suffit pour savoir qu'il est dépassé
    if bytes.len() as u64 > max {
        bail!("{what} : fichier trop volumineux (plus de {} Mo), lecture refusée", max >> 20);
    }
    Ok(bytes)
}

/// Comme `read_file_capped`, pour un chemin qui n'est pas fiable (l'`album.json` d'un dossier partagé ou d'un NAS peut désigner n'importe quel
/// fichier) : une fois les liens symboliques résolus, le fichier doit se trouver dans l'un des dossiers `roots`.
pub(crate) fn read_file_in(path: &Path, roots: &[PathBuf], max: u64, what: &str) -> Result<Vec<u8>> {
    let real = fs::canonicalize(path).with_context(|| format!("{what} : {} introuvable", path.display()))?;
    if !roots.iter().filter_map(|r| fs::canonicalize(r).ok()).any(|r| real.starts_with(r)) {
        bail!("{what} : hors des dossiers connus, lecture refusée");
    }
    read_file_capped(&real, max, what)
}

/// Adresse `file://` du chemin absolu `path`, valide comme URI (MPRIS, `Metadata::art_url`) : tout octet hors `A-Za-z0-9-._~/` (espace,
/// accent, `#`, `?`, `%`…) est codé en `%XX`. `file_url_path` fait l'opération inverse.
pub(crate) fn file_url(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Chemin désigné par une adresse `file://` (inverse de `file_url`) ; `None` si l'adresse n'est pas en `file://`. Un `%` qui n'est pas
/// suivi de deux chiffres hexadécimaux reste tel quel.
pub(crate) fn file_url_path(url: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let bytes = url.strip_prefix("file://")?.as_bytes();
    let hex = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if let (b'%', Some(hi), Some(lo)) = (bytes[i], hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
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
    fn lecture_pour_modifier_met_de_cote_un_fichier_illisible() {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-aside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let p = d.join("x.json");
        // Absent : valeur par défaut, rien n'est créé.
        assert_eq!(load_json_for_update::<serde_json::Value>(&p).unwrap(), serde_json::Value::Null);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 0);
        // Valide : relu tel quel.
        fs::write(&p, br#"{"a":1}"#).unwrap();
        assert_eq!(load_json_for_update::<serde_json::Value>(&p).unwrap()["a"], 1);
        // Illisible : le contenu est conservé à côté, on repart de la valeur par défaut.
        fs::write(&p, b"{ pas du json").unwrap();
        assert_eq!(load_json_for_update::<serde_json::Value>(&p).unwrap(), serde_json::Value::Null);
        assert!(!p.exists());
        let aside: Vec<_> = fs::read_dir(&d).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
        assert_eq!(aside.len(), 1);
        assert!(aside[0].file_name().unwrap().to_string_lossy().starts_with("x.json.corrupt-"));
        assert_eq!(fs::read(&aside[0]).unwrap(), b"{ pas du json");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn ecriture_atomique_durable() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-durable-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let p = d.join("sous").join("x.bin");
        save_private_durable(&p, b"hello").unwrap(); // crée le dossier manquant
        assert_eq!(fs::read(&p).unwrap(), b"hello");
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        write_atomic_durable(&p, b"salut").unwrap(); // remplace
        assert_eq!(fs::read(&p).unwrap(), b"salut");
        assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 1, "pas de fichier tmp qui traîne");
        // Échec (le dossier cible n'existe pas) : erreur, et rien ne traîne.
        assert!(write_atomic_durable(&d.join("absent").join("y.bin"), b"x").is_err());
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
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

    #[test]
    fn lecture_plafonnee_refuse_ce_qui_n_est_pas_un_petit_fichier_ordinaire() {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-plafond-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let petit = d.join("petit.bin");
        fs::write(&petit, [1u8; 64]).unwrap();
        assert_eq!(read_file_capped(&petit, 64, "essai").unwrap().len(), 64, "pile au plafond : accepté");
        let e = read_file_capped(&petit, 63, "essai").unwrap_err();
        assert!(format!("{e:#}").contains("trop volumineux"), "{e:#}");
        // Un dossier, un fichier absent et un lien vers un périphérique (`/dev/zero` : lecture sans fin) sont refusés sans rien lire.
        assert!(read_file_capped(&d, 64, "essai").is_err());
        assert!(read_file_capped(&d.join("absent"), 64, "essai").is_err());
        let zero = d.join("zero.mp3");
        std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
        let e = read_file_capped(&zero, 64, "essai").unwrap_err();
        assert!(format!("{e:#}").contains("pas un fichier ordinaire"), "{e:#}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn lecture_confinee_refuse_un_fichier_hors_des_dossiers_connus() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-fsutil-confine-{}", std::process::id()));
        let (root, other) = (base.join("racine"), base.join("autre"));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(root.join("a.mp3"), b"ID3").unwrap();
        fs::write(other.join("secret.mp3"), b"ID3").unwrap();
        let roots = [root.clone()];
        assert_eq!(read_file_in(&root.join("a.mp3"), &roots, 64, "piste locale").unwrap(), b"ID3");
        assert!(read_file_in(&other.join("secret.mp3"), &roots, 64, "piste locale").is_err(), "fichier hors des dossiers connus");
        // Un lien symbolique placé dans la racine et pointant dehors, ou vers un périphérique, ne contourne pas la règle.
        std::os::unix::fs::symlink(other.join("secret.mp3"), root.join("lien.mp3")).unwrap();
        assert!(read_file_in(&root.join("lien.mp3"), &roots, 64, "piste locale").is_err(), "lien symbolique vers l'extérieur");
        std::os::unix::fs::symlink("/dev/zero", root.join("zero.mp3")).unwrap();
        assert!(read_file_in(&root.join("zero.mp3"), &roots, 64, "piste locale").is_err(), "lien symbolique vers /dev/zero");
        // `..` non plus.
        let sneaky = root.join("..").join("autre").join("secret.mp3");
        assert!(read_file_in(&sneaky, &roots, 64, "piste locale").is_err(), "chemin avec `..`");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn adresse_file_encodee_et_decodee() {
        assert_eq!(file_url(Path::new("/home/a/cover.jpg")), "file:///home/a/cover.jpg");
        let p = Path::new("/home/a/Un album é #1 100%?/cover.jpg");
        let url = file_url(p);
        assert!(url.is_ascii() && !url.contains(' ') && !url.contains('#') && !url.contains('?'), "{url}");
        assert_eq!(url, "file:///home/a/Un%20album%20%C3%A9%20%231%20100%25%3F/cover.jpg");
        assert_eq!(file_url_path(&url).as_deref(), Some(p));
        // Un `%` mal formé reste tel quel ; une autre adresse n'est pas un chemin.
        assert_eq!(file_url_path("file:///a/100%/b%zz").as_deref(), Some(Path::new("/a/100%/b%zz")));
        assert_eq!(file_url_path("https://x/y"), None);
    }
}
