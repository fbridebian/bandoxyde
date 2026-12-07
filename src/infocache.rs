//! Cache disque des infos d'album (`~/.cache/bandoxyde/albums/`) : en lecture de playlist,
//! l'en-tête reprend les infos de l'album de chaque piste — le cache rend ce chargement
//! instantané (la première fois seule, on attend le réseau). Une entrée périmée (plus vieille que `FRESH_SECS`)
//! est servie tout de suite et rafraîchie en arrière-plan.

use crate::bandcamp::{self, AlbumInfo};
use crate::fsutil::{evict_oldest, load_json, now_secs, save_json, stable_hash, EvictCounter, EVICT_EVERY};
use crate::lock::lock_or_recover;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// Âge au-delà duquel une entrée est périmée (servie tout de suite, puis rafraîchie en arrière-plan).
const FRESH_SECS: u64 = 7 * 86_400;
/// Nombre maximal d'entrées gardées sur disque (au-delà, les plus anciennes partent).
const MAX_ENTRIES: usize = 2000;
/// Ménage du dossier : une fois toutes les `EVICT_EVERY` écritures seulement (il liste tout le dossier).
static EVICT: EvictCounter = EvictCounter::new(EVICT_EVERY);

#[derive(Serialize, Deserialize)]
struct Entry {
    at: u64,
    info: AlbumInfo,
}

fn base() -> Option<PathBuf> {
    crate::fsutil::cache_base()
}

fn dir_in(base: &std::path::Path) -> PathBuf {
    base.join("bandoxyde").join("albums")
}

fn path_in(base: &std::path::Path, url: &str) -> PathBuf {
    dir_in(base).join(format!("{:016x}.json", stable_hash(url)))
}

/// Supprime tout le cache (à la déconnexion : le pré-téléchargement y a mis les albums de la collection et des souhaits).
pub fn clear() {
    if let Some(b) = base() {
        let _ = std::fs::remove_dir_all(dir_in(&b));
    }
}

fn read_in(base: &std::path::Path, url: &str) -> Option<Entry> {
    load_json(&path_in(base, url)) // fichier illisible ou ancien format : on repart du réseau
}

fn read(url: &str) -> Option<Entry> {
    base().and_then(|b| read_in(&b, url))
}

fn write_in(base: &std::path::Path, url: &str, info: &AlbumInfo) -> Result<()> {
    let p = path_in(base, url);
    let entry = Entry { at: now_secs(), info: info.clone() };
    // écriture atomique 0600 (tmp unique : deux threads de rafraîchissement peuvent viser la même URL)
    save_json(&p, &entry)?;
    if let Some(dir) = p.parent().filter(|_| EVICT.tick()) {
        evict_oldest(dir, MAX_ENTRIES); // plafond du cache disque (dépassé d'au plus EVICT_EVERY − 1 entrées)
    }
    Ok(())
}

fn write(url: &str, info: &AlbumInfo) -> Result<()> {
    let b = base().context("dossier de cache introuvable")?;
    write_in(&b, url, info)
}

/// URLs dont le chargement est en cours : une même page n'est jamais demandée deux fois en parallèle
/// (la boucle d'interface déclenche ces chargements à chaque changement de piste).
static IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

/// Réserve le chargement de `url` ; `None` s'il est déjà en cours. La réservation est libérée à la
/// destruction du jeton, même si le thread panique.
fn begin(url: &str) -> Option<InFlight> {
    let set = IN_FLIGHT.get_or_init(Default::default);
    let mut g = lock_or_recover(set);
    g.insert(url.to_string()).then(|| InFlight(url.to_string()))
}

struct InFlight(String);

impl Drop for InFlight {
    fn drop(&mut self) {
        if let Some(set) = IN_FLIGHT.get() {
            lock_or_recover(set).remove(&self.0);
        }
    }
}

/// Nombre maximal de chargements d'infos d'album lancés en arrière-plan à la fois (`prefetch`, `refresh`). Au-delà, la demande est
/// abandonnée : ces chargements sont facultatifs (`album_info` recharge au besoin), et ils ne doivent pas s'empiler quand Bandcamp
/// ralentit ou limite les requêtes (pause après un 429).
const MAX_BACKGROUND_LOADS: usize = 4;

/// Chargements en arrière-plan en cours (compteur, pas un verrou : voir `THREADS.md`).
static ACTIVE_LOADS: AtomicUsize = AtomicUsize::new(0);

/// Place prise parmi les `MAX_BACKGROUND_LOADS` ; rendue à la destruction, même si le thread panique.
struct Slot<'a>(&'a AtomicUsize);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Prend une place dans `counter` si moins de `max` sont prises ; `None` sinon.
fn take_slot_in(counter: &AtomicUsize, max: usize) -> Option<Slot<'_>> {
    // Comparaison-échange en boucle, et non `fetch_update` (obsolète, renommé `try_update` dans un Rust plus récent que `rust-version`).
    let mut n = counter.load(Ordering::SeqCst);
    loop {
        if n >= max {
            return None;
        }
        match counter.compare_exchange_weak(n, n + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return Some(Slot(counter)),
            Err(actual) => n = actual,
        }
    }
}

fn refresh(url: &str, identity: Option<&str>) {
    let Some(token) = begin(url) else { return };
    let Some(slot) = take_slot_in(&ACTIVE_LOADS, MAX_BACKGROUND_LOADS) else { return };
    let url = url.to_string();
    let id = identity.map(str::to_string);
    let generation = crate::library::generation(); // déconnexion pendant le chargement : l'écriture est abandonnée
    std::thread::spawn(move || {
        let (_token, _slot) = (token, slot);
        if let Ok(info) = bandcamp::fetch_album_info_auth(&url, id.as_deref()) {
            let _ = crate::library::write_if_current(generation, || write(&url, &info));
        }
    });
}

/// Infos d'album : servies depuis le cache si présentes (rafraîchies en arrière-plan si
/// périmées), sinon téléchargées puis mises en cache.
pub fn album_info(url: &str, identity: Option<&str>) -> Result<AlbumInfo> {
    if let Some(e) = read(url) {
        if now_secs().saturating_sub(e.at) >= FRESH_SECS {
            refresh(url, identity);
        }
        return Ok(e.info);
    }
    let info = bandcamp::fetch_album_info_auth(url, identity)?;
    let _ = write(url, &info);
    Ok(info)
}

/// Vrai si les infos de cette URL sont déjà en cache (même périmées). Teste seulement la présence du fichier, sans le
/// lire ni l'analyser : un fichier illisible compte comme présent, et `album_info` retombe alors sur le réseau.
pub fn cached(url: &str) -> bool {
    base().is_some_and(|b| path_in(&b, url).is_file())
}

/// Charge les infos de `url` et les met en cache, sauf si elles y sont déjà ou si `clear` est passé depuis que `generation` a été relevée.
fn fill(url: &str, identity: Option<&str>, generation: u64) {
    if read(url).is_some() {
        return;
    }
    if let Ok(info) = bandcamp::fetch_album_info_auth(url, identity) {
        let _ = crate::library::write_if_current(generation, || write(url, &info));
    }
}

/// Pré-chargement en arrière-plan des infos d'album (si absentes du cache).
///
/// Ne bloque jamais l'appelant (souvent le fil de l'interface) : même la lecture du cache sur
/// disque se fait dans le thread de fond. Un chargement déjà en cours pour cette URL est ignoré, de même que toute demande reçue
/// quand `MAX_BACKGROUND_LOADS` chargements tournent déjà. Un travail de fond qui enchaîne beaucoup d'adresses
/// (`library::prefetch_offline`) utilise `prefetch_now`, pas cette fonction.
pub fn prefetch(url: &str, identity: Option<&str>) {
    let Some(token) = begin(url) else { return };
    let Some(slot) = take_slot_in(&ACTIVE_LOADS, MAX_BACKGROUND_LOADS) else { return };
    let url = url.to_string();
    let id = identity.map(str::to_string);
    let generation = crate::library::generation(); // déconnexion pendant le chargement : l'écriture est abandonnée
    std::thread::spawn(move || {
        let (_token, _slot) = (token, slot);
        fill(&url, id.as_deref(), generation);
    });
}

/// Comme `prefetch`, mais dans le thread de l'appelant, qui rend la main une fois le chargement fait. Pour un travail de fond qui
/// tourne déjà dans son propre thread et enchaîne beaucoup d'adresses : il garde ainsi la cadence (une requête à la fois, retenue par la
/// pause après un 429) au lieu de lancer un fil par adresse. Ne l'appelle jamais depuis le fil de l'interface.
pub fn prefetch_now(url: &str, identity: Option<&str>) {
    let Some(_token) = begin(url) else { return };
    fill(url, identity, crate::library::generation());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::Release;
    use std::fs;

    #[test]
    fn reservation_en_cours_exclusive_et_levee_a_la_destruction() {
        // URLs propres à ce test : l'ensemble est partagé entre tests parallèles.
        let a = "https://test-infocache.bandcamp.com/album/a";
        let b = "https://test-infocache.bandcamp.com/album/b";
        let first = begin(a).expect("première réservation");
        assert!(begin(a).is_none(), "même URL en parallèle refusée");
        assert!(begin(b).is_some(), "une autre URL reste possible");
        drop(first);
        assert!(begin(a).is_some(), "libérée quand le jeton est détruit");
    }

    #[test]
    fn places_de_chargement_bornees_et_rendues_a_la_destruction() {
        // Compteur propre au test : `ACTIVE_LOADS` est partagé entre tests parallèles.
        let n = AtomicUsize::new(0);
        let a = take_slot_in(&n, 2).expect("première place");
        let _b = take_slot_in(&n, 2).expect("seconde place");
        assert!(take_slot_in(&n, 2).is_none(), "plafond atteint : refusé");
        drop(a);
        assert!(take_slot_in(&n, 2).is_some(), "une place rendue peut être reprise");
    }

    #[test]
    fn reservation_en_cours_levee_meme_si_le_fil_panique() {
        let u = "https://test-infocache.bandcamp.com/album/panic";
        let token = begin(u).unwrap();
        let h = std::thread::spawn(move || {
            let _t = token;
            panic!("échec simulé");
        });
        assert!(h.join().is_err());
        assert!(begin(u).is_some(), "le jeton doit être libéré par le dépilage de la panique");
    }

    #[test]
    fn aller_retour() {
        // Base explicite (pas de variable d'environnement) : les tests restent parallèles.
        let d = std::env::temp_dir().join(format!("bandoxyde-test-infocache-{}", std::process::id()));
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
        assert!(now_secs().saturating_sub(e.at) < FRESH_SECS);
        // URL inconnue : pas de cache
        assert!(read_in(&d, "https://a.bandcamp.com/album/autre").is_none());
        let _ = fs::remove_dir_all(&d);
    }
}
