//! Bibliothèque locale : cache disque de la collection / des souhaits + synchronisation incrémentale.
//!
//! Bandcamp renvoie les éléments du plus récent au plus ancien. On garde la liste complète sur
//! disque (affichage instantané au lancement) et on ne va chercher que les nouveautés : on s'arrête
//! dès qu'on retombe sur un élément déjà connu. Une synchronisation complète a lieu périodiquement
//! (les souhaits disparaissent quand on achète) ou à la demande.

use crate::account::{Account, Item, ListKind, Page};
use crate::text::{fold, words_match};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// Taille de page demandée (repli à 20 si Bandcamp la refuse).
const PAGE_SIZE: u32 = 100;
const FALLBACK_PAGE_SIZE: u32 = 20;
/// Âge maximal du cache de la collection avant une resynchronisation complète automatique.
const COLLECTION_MAX_AGE_SECS: u64 = 7 * 86_400;
/// Idem pour les souhaits, qui perdent des éléments quand on les achète : on les revérifie plus souvent.
const WISHLIST_MAX_AGE_SECS: u64 = 86_400;
/// Éléments par liste pré-téléchargés par défaut (appli et `bandoxyde offline`).
pub const DEFAULT_PREFETCH_MAX: usize = 100;

/// Opération à appliquer à la liste affichée.
#[derive(Debug, Clone)]
pub enum Msg {
    /// Remplace toute la liste.
    Replace(Vec<Item>),
    /// Insère des éléments à la position donnée.
    Insert { at: usize, items: Vec<Item> },
}

/// Source de pages (implémentée par `Account` ; simulée dans les tests).
pub trait Fetch {
    fn page(&self, kind: ListKind, fan_id: i64, token: Option<&str>, count: u32) -> Result<Page>;
}

impl Fetch for Account {
    fn page(&self, kind: ListKind, fan_id: i64, token: Option<&str>, count: u32) -> Result<Page> {
        self.items(kind, fan_id, token, count).map(|(p, _)| p)
    }
}

/// Contenu du cache disque d'une liste du compte : les éléments et la date de la dernière synchronisation complète.
#[derive(Serialize, Deserialize)]
pub struct Cached {
    /// Date (secondes Unix) de la dernière synchronisation *complète*.
    pub full_at: u64,
    pub items: Vec<Item>,
}

/// Clé d'unicité d'un élément : son adresse, à défaut « artiste|titre ».
pub fn key(it: &Item) -> String {
    match &it.url {
        Some(u) => u.clone(),
        None => format!("{}|{}", it.artist, it.title),
    }
}

/// Texte dans lequel on cherche un élément : titre + artiste, passés par `fold`. À calculer une fois par
/// élément (à son insertion dans la liste) et à réutiliser avec `words_match` à chaque saisie.
pub fn search_text(item: &Item) -> String {
    fold(&format!("{} {}", item.title, item.artist))
}

/// Vrai si `item` correspond à la requête (déjà passée par `fold`). Tous les mots doivent être présents.
/// Recalcule le texte de recherche à chaque appel : pour filtrer une longue liste, précalculer `search_text`.
pub fn matches(item: &Item, folded_query: &str) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    words_match(&search_text(item), folded_query)
}

fn kind_name(kind: ListKind) -> &'static str {
    match kind {
        ListKind::Collection => "collection",
        ListKind::Wishlist => "wishlist",
    }
}

/// Dossier des caches de l'appli (`$XDG_CACHE_HOME/bandoxyde`, sinon `~/.cache/bandoxyde`), pour l'afficher à la personne ;
/// `None` si ni `XDG_CACHE_HOME` ni `HOME` ne sont définis.
pub fn cache_dir() -> Option<PathBuf> {
    Some(crate::fsutil::cache_base()?.join("bandoxyde"))
}

fn dir() -> Option<PathBuf> {
    Some(cache_dir()?.join("library"))
}

fn path(kind: ListKind, fan_id: i64) -> Option<PathBuf> {
    Some(dir()?.join(format!("{}-{fan_id}.json", kind_name(kind))))
}

/// Pré-télécharge, pour la consultation hors ligne, les infos d'album et les pochettes
/// des `max` premières entrées de la collection et des souhaits (déjà en cache disque :
/// rien n'est retéléchargé). Une petite pause entre deux téléchargements réseau
/// pour rester discret avec Bandcamp. Renvoie le nombre d'éléments parcourus.
///
/// Le travail dure plusieurs minutes : la génération des caches (`generation`) est relevée au départ et comparée avant chaque élément. Si
/// `clear` est passé entre-temps (déconnexion), la boucle s'arrête sans rien envoyer de plus avec l'ancien cookie.
pub fn prefetch_offline(identity: Option<&str>, fan_id: i64, max: usize) -> usize {
    let started = generation();
    let mut n = 0;
    for kind in [ListKind::Collection, ListKind::Wishlist] {
        let Some(cached) = load(kind, fan_id) else { continue };
        for it in cached.items.iter().take(max) {
            if generation() != started {
                return n; // déconnexion pendant le pré-téléchargement : on abandonne
            }
            let mut reseau = false;
            if let Some(u) = &it.url {
                if !crate::infocache::cached(u) {
                    crate::infocache::prefetch_now(u, identity); // dans ce thread : une requête à la fois
                    reseau = true;
                }
            }
            if let Some(a) = &it.art_url {
                if !crate::covers::is_cached(a) {
                    let _ = crate::covers::fetch(a);
                    reseau = true;
                }
            }
            if reseau {
                // Bandcamp limite le volume de pages HTML (~100 requêtes avant 429) :
                // tâche d'arrière-plan, on espace pour ne jamais saturer.
                crate::bandcamp::bulk_pause();
            }
            n += 1;
        }
    }
    n
}

/// Lit le cache disque de la liste `kind` du fan `fan_id` ; `None` s'il est absent ou illisible.
pub fn load(kind: ListKind, fan_id: i64) -> Option<Cached> {
    crate::fsutil::load_json(&path(kind, fan_id)?) // fichier illisible ou ancien format : on repart de zéro
}

/// Écrit le cache disque de la liste (écriture atomique, droits 0600).
pub fn save(kind: ListKind, fan_id: i64, cached: &Cached) -> Result<()> {
    let p = path(kind, fan_id).context("dossier de cache introuvable")?;
    // Données personnelles (ta collection) : dossier et fichier réservés à ton utilisateur.
    crate::fsutil::save_json(&p, cached) // dossier 0700, fichier 0600, atomique
}

/// Retire du cache disque l'élément d'URL `url` (ex. : retiré des souhaits) ; renvoie vrai s'il y était.
/// Sans cela, la synchro incrémentale ne s'en apercevrait qu'à la prochaine synchro complète.
pub fn remove_cached(kind: ListKind, fan_id: i64, url: &str) -> Result<bool> {
    let Some(mut c) = load(kind, fan_id) else { return Ok(false) };
    let before = c.items.len();
    c.items.retain(|it| it.url.as_deref() != Some(url));
    let changed = c.items.len() != before;
    if changed {
        save(kind, fan_id, &c)?;
    }
    Ok(changed)
}

/// Génération des caches du compte : `clear` l'incrémente. Un thread de fond qui réécrit une table entière (listes, tags, lieux) relève la
/// génération en démarrant et n'écrit que si elle n'a pas changé (`write_if_current`) : un cache effacé à la déconnexion ne peut pas
/// réapparaître sous la plume d'un thread encore en cours.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Génération actuelle des caches du compte, à relever au lancement d'un travail de fond (avant de lire la moindre donnée) puis à
/// passer à `write_if_current`.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

/// Exécute `write` (écriture d'un cache du compte) si `clear` n'a pas été appelé depuis que `expected` a été relevé par `generation` ;
/// sinon n'écrit rien et renvoie `Ok`. La vérification et l'écriture se font sous `store_lock`, comme l'effacement de `clear` : l'écriture
/// a donc lieu avant l'effacement (qui l'emporte) ou n'a pas lieu. `write` ne prend pas `store_lock` (non réentrant) et ne fait pas de réseau.
pub fn write_if_current(expected: u64, write: impl FnOnce() -> Result<()>) -> Result<()> {
    write_if(&GENERATION, expected, write)
}

fn write_if(epoch: &AtomicU64, expected: u64, write: impl FnOnce() -> Result<()>) -> Result<()> {
    let _guard = crate::fsutil::store_lock();
    if epoch.load(Ordering::SeqCst) != expected {
        return Ok(());
    }
    write()
}

/// Supprime tout ce que le compte a laissé en cache (à la déconnexion) : listes, tags (ils révèlent le contenu de la collection), lieux
/// (les artistes suivis), infos d'album (`infocache`, alimentées par le pré-téléchargement) et pochettes. Les écritures de fond encore en
/// cours sont neutralisées par la génération (`write_if_current`), y compris celles d'`infocache` et de `covers` ; le pré-téléchargement
/// (`prefetch_offline`) s'arrête de lui-même. Seule une écriture déjà commencée au moment de l'effacement peut encore laisser un fichier.
pub fn clear() {
    {
        let _guard = crate::fsutil::store_lock();
        GENERATION.fetch_add(1, Ordering::SeqCst);
        if let Some(d) = dir() {
            let _ = fs::remove_dir_all(d);
        }
        crate::locations::clear();
        crate::tags::clear();
    }
    crate::infocache::clear();
    crate::covers::clear();
}

/// `save`, sauf si `clear` est passé depuis que `generation` a été relevée (voir `write_if_current`).
fn save_if_current(generation: u64, kind: ListKind, fan_id: i64, cached: &Cached) -> Result<()> {
    write_if_current(generation, || save(kind, fan_id, cached))
}

fn fetch_page(f: &dyn Fetch, kind: ListKind, fan: i64, token: Option<&str>, size: &mut u32) -> Result<Page> {
    match f.page(kind, fan, token, *size) {
        Err(_) if *size > FALLBACK_PAGE_SIZE => {
            *size = FALLBACK_PAGE_SIZE;
            f.page(kind, fan, token, *size)
        }
        r => r,
    }
}

fn keys(items: &[Item]) -> Vec<String> {
    items.iter().map(key).collect()
}

/// Synchronise une liste. `emit` reçoit les mises à jour à appliquer à l'affichage, au fil de l'eau.
/// `now` = secondes Unix. Les pages se suivent à la cadence minimale des requêtes (`bandcamp/http.rs`), sans pause de plus.
/// Cache récent et pas de demande explicite : `sync_incremental` (les nouveautés seulement) ; sinon `sync_full` (toute la liste).
pub fn sync(f: &dyn Fetch, kind: ListKind, fan_id: i64, full_refresh: bool, now: u64, emit: &mut dyn FnMut(Msg)) -> Result<()> {
    let generation = generation(); // relevée avant de lire le cache : une déconnexion en cours de synchro empêche l'écriture finale
    let cached = load(kind, fan_id);
    if let Some(c) = &cached {
        emit(Msg::Replace(c.items.clone())); // affichage immédiat
    }
    let max_age: u64 = match kind {
        ListKind::Collection => COLLECTION_MAX_AGE_SECS,
        ListKind::Wishlist => WISHLIST_MAX_AGE_SECS,
    };
    match cached {
        Some(c) if !full_refresh && !c.items.is_empty() && now.saturating_sub(c.full_at) < max_age => {
            sync_incremental(f, kind, fan_id, generation, c, emit)
        }
        other => sync_full(f, kind, fan_id, generation, other, now, emit),
    }
}

/// Synchronisation incrémentale : lit les pages depuis le haut jusqu'au premier élément déjà connu, et insère les nouveautés en tête.
fn sync_incremental(f: &dyn Fetch, kind: ListKind, fan_id: i64, generation: u64, cached: Cached, emit: &mut dyn FnMut(Msg)) -> Result<()> {
    let mut size = PAGE_SIZE;
    let mut token: Option<String> = None;
    let known: HashSet<String> = cached.items.iter().map(key).collect();
    let mut new_items: Vec<Item> = vec![];
    let mut new_keys: HashSet<String> = HashSet::new();
    loop {
        let page = fetch_page(f, kind, fan_id, token.as_deref(), &mut size)?;
        let mut reached = false;
        let mut fresh = vec![];
        for it in page.items {
            let k = key(&it);
            if known.contains(&k) {
                reached = true;
                break;
            }
            if new_keys.insert(k) {
                fresh.push(it);
            }
        }
        if !fresh.is_empty() {
            emit(Msg::Insert { at: new_items.len(), items: fresh.clone() });
            new_items.extend(fresh);
        }
        token = page.last_token;
        if reached || !page.more_available || token.is_none() {
            break;
        }
    }
    if !new_items.is_empty() {
        new_items.extend(cached.items);
        save_if_current(generation, kind, fan_id, &Cached { full_at: cached.full_at, items: new_items })?;
    }
    Ok(())
}

/// Synchronisation complète : première fois, cache périmé ou demande explicite. `cached` : le cache déjà affiché, s'il existe.
fn sync_full(
    f: &dyn Fetch,
    kind: ListKind,
    fan_id: i64,
    generation: u64,
    cached: Option<Cached>,
    now: u64,
    emit: &mut dyn FnMut(Msg),
) -> Result<()> {
    let mut size = PAGE_SIZE;
    let mut token: Option<String> = None;
    let first_time = cached.is_none();
    let old_keys = cached.as_ref().map(|c| keys(&c.items)).unwrap_or_default();
    let mut all: Vec<Item> = vec![];
    let mut seen: HashSet<String> = HashSet::new();
    loop {
        let page = fetch_page(f, kind, fan_id, token.as_deref(), &mut size)?;
        let fresh: Vec<Item> = page.items.into_iter().filter(|it| seen.insert(key(it))).collect();
        if first_time && !fresh.is_empty() {
            // Rien d'affiché : on montre les éléments au fur et à mesure.
            emit(Msg::Insert { at: all.len(), items: fresh.clone() });
        }
        all.extend(fresh);
        token = page.last_token;
        if !page.more_available || token.is_none() {
            break;
        }
    }
    // Cache déjà affiché : on ne remplace que si quelque chose a changé.
    if !first_time && keys(&all) != old_keys {
        emit(Msg::Replace(all.clone()));
    }
    save_if_current(generation, kind, fan_id, &Cached { full_at: now, items: all })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bandcamp::ItemKind;
    use std::cell::{Cell, RefCell};

    fn item(n: usize) -> Item {
        Item {
            title: format!("T{n}"),
            artist: "A".into(),
            url: Some(format!("https://a.bandcamp.com/album/{n}")),
            kind: ItemKind::Album,
            art_url: None,
        }
    }

    /// Faux serveur : `items` du plus récent au plus ancien, pages de `cap` éléments maximum.
    struct Mock {
        items: RefCell<Vec<Item>>,
        cap: usize,
        calls: Cell<u32>,
        fail_above: Option<u32>,
    }
    impl Fetch for Mock {
        fn page(&self, _k: ListKind, _f: i64, token: Option<&str>, count: u32) -> Result<Page> {
            self.calls.set(self.calls.get() + 1);
            if let Some(max) = self.fail_above {
                if count > max {
                    anyhow::bail!("count trop grand");
                }
            }
            let start: usize = token.map(|t| t.parse().unwrap()).unwrap_or(0);
            let n = (count as usize).min(self.cap);
            let items = self.items.borrow();
            let end = (start + n).min(items.len());
            Ok(Page { items: items[start..end].to_vec(), last_token: Some(end.to_string()), more_available: end < items.len() })
        }
    }

    /// `XDG_CACHE_HOME` est une variable d'environnement du processus entier, et les tests s'exécutent en parallèle :
    /// ce verrou fait passer un seul test à la fois dans un dossier de cache temporaire.
    static CACHE_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_cache_dir<T>(name: &str, f: impl FnOnce() -> T) -> T {
        let _lock = CACHE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("bandoxyde-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        std::env::set_var("XDG_CACHE_HOME", &d);
        let r = f();
        let _ = fs::remove_dir_all(&d);
        r
    }

    fn run(m: &Mock, full: bool, now: u64) -> Vec<Msg> {
        let mut out = vec![];
        sync(m, ListKind::Collection, 7, full, now, &mut |x| out.push(x)).unwrap();
        out
    }

    #[test]
    fn write_if_n_ecrit_plus_quand_la_generation_a_change() {
        let epoch = AtomicU64::new(0);
        let written = Cell::new(0);
        let current = epoch.load(Ordering::SeqCst);
        write_if(&epoch, current, || {
            written.set(written.get() + 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(written.get(), 1, "génération inchangée : on écrit");
        epoch.fetch_add(1, Ordering::SeqCst); // ce que fait `clear`
        write_if(&epoch, current, || {
            written.set(written.get() + 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(written.get(), 1, "cache effacé depuis : rien n'est écrit");
        assert!(write_if(&epoch, epoch.load(Ordering::SeqCst), || anyhow::bail!("échec")).is_err(), "l'erreur d'écriture est rendue");
    }

    #[test]
    fn effacement_retire_tout_le_cache_du_compte_et_empeche_une_synchro_perimee_de_le_reecrire() {
        with_cache_dir("clear", || {
            let base = crate::fsutil::cache_base().unwrap().join("bandoxyde");
            let m = Mock { items: RefCell::new((0..3).map(item).collect()), cap: 10, calls: Cell::new(0), fail_above: None };
            run(&m, true, 1); // écrit library/collection-7.json
            crate::tags::save(&[("https://a.bandcamp.com/album/1".to_string(), vec!["ambient".to_string()])].into()).unwrap();
            crate::locations::save(&[("https://a.bandcamp.com".to_string(), "Lille".to_string())].into()).unwrap();
            for sub in ["albums", "covers"] {
                fs::create_dir_all(base.join(sub)).unwrap();
                fs::write(base.join(sub).join("x"), b"x").unwrap();
            }
            let before = generation();
            clear();
            for gone in ["library", "tags.json", "locations.json", "albums", "covers"] {
                assert!(!base.join(gone).exists(), "{gone} doit avoir disparu");
            }
            // Une écriture décidée avant `clear` (génération périmée) ne ressuscite rien.
            save_if_current(before, ListKind::Collection, 7, &Cached { full_at: 1, items: vec![item(0)] }).unwrap();
            assert!(!base.join("library").exists(), "l'écriture d'avant la déconnexion est écartée");
            // Une écriture décidée après (nouvelle connexion) passe.
            save_if_current(generation(), ListKind::Collection, 7, &Cached { full_at: 1, items: vec![item(0)] }).unwrap();
            assert!(load(ListKind::Collection, 7).is_some());
        });
    }

    #[test]
    fn texte_de_recherche_et_correspondance() {
        let it = Item { title: "Resurrection Song".into(), artist: "BÄRLIN".into(), url: None, kind: ItemKind::Track, art_url: None };
        assert!(matches(&it, ""));
        assert!(matches(&it, "barlin"));
        assert!(matches(&it, "resurrection barlin")); // mots dans le désordre
        assert!(matches(&it, "res song"));
        assert!(!matches(&it, "barlin xyz"));
        // texte précalculé : même résultat que `matches`
        let hay = search_text(&it);
        assert_eq!(hay, "resurrection song barlin");
        for q in ["", "barlin", "resurrection barlin", "res song", "barlin xyz"] {
            assert_eq!(words_match(&hay, q), matches(&it, q), "requête {q:?}");
        }
    }

    #[test]
    fn scenarios_de_synchro() {
        with_cache_dir("sync", || {
            let m = Mock { items: RefCell::new((0..250).map(item).collect()), cap: 100, calls: Cell::new(0), fail_above: None };

            // 1. Premier lancement : tout est chargé par morceaux, 3 pages de 100/100/50.
            let msgs = run(&m, false, 1_000);
            assert_eq!(m.calls.get(), 3);
            let shown: usize = msgs
                .iter()
                .map(|x| match x {
                    Msg::Insert { items, .. } => items.len(),
                    _ => 0,
                })
                .sum();
            assert_eq!(shown, 250);
            assert_eq!(load(ListKind::Collection, 7).unwrap().items.len(), 250);

            // 2. Relance sans nouveauté : affichage du cache + 1 seule requête, rien d'inséré.
            m.calls.set(0);
            let msgs = run(&m, false, 2_000);
            assert!(matches!(&msgs[0], Msg::Replace(v) if v.len() == 250));
            assert_eq!(msgs.len(), 1);
            assert_eq!(m.calls.get(), 1);

            // 3. Trois nouveautés en tête : insérées tout en haut, sans tout retélécharger.
            m.items.borrow_mut().splice(0..0, (1000..1003).map(item));
            m.calls.set(0);
            let msgs = run(&m, false, 3_000);
            assert_eq!(m.calls.get(), 1);
            match &msgs[1] {
                Msg::Insert { at, items } => assert_eq!((*at, items.len()), (0, 3)),
                _ => panic!("insertion attendue"),
            }
            assert_eq!(load(ListKind::Collection, 7).unwrap().items.len(), 253);

            // 4. Plus de 100 nouveautés : les pages suivantes s'insèrent à la suite des précédentes.
            m.items.borrow_mut().splice(0..0, (2000..2150).map(item));
            let msgs = run(&m, false, 4_000);
            let ats: Vec<usize> = msgs.iter().filter_map(|x| if let Msg::Insert { at, .. } = x { Some(*at) } else { None }).collect();
            assert_eq!(ats, vec![0, 100]);
            assert_eq!(load(ListKind::Collection, 7).unwrap().items.len(), 403);

            // 5. Une complète périodique détecte les suppressions.
            m.items.borrow_mut().remove(10);
            let msgs = run(&m, true, 5_000);
            assert!(msgs.iter().any(|x| matches!(x, Msg::Replace(v) if v.len() == 402)));
            assert_eq!(load(ListKind::Collection, 7).unwrap().items.len(), 402);

            // 6. Cache plus vieux que `COLLECTION_MAX_AGE_SECS` : resynchronisation complète automatique.
            m.calls.set(0);
            run(&m, false, 5_000 + 8 * 86_400);
            assert!(m.calls.get() >= 5);

            // 7. Si Bandcamp refuse 100 par page, repli sur 20.
            let m2 = Mock { items: RefCell::new((0..45).map(item).collect()), cap: 100, calls: Cell::new(0), fail_above: Some(20) };
            let mut got = vec![];
            sync(&m2, ListKind::Wishlist, 7, false, 1, &mut |x| got.push(x)).unwrap();
            assert_eq!(load(ListKind::Wishlist, 7).unwrap().items.len(), 45);

            // 8. Fichier de cache illisible : on repart de zéro sans planter.
            fs::write(path(ListKind::Collection, 7).unwrap(), b"pas du json").unwrap();
            assert!(load(ListKind::Collection, 7).is_none());

            // 9. Droits restreints sur le cache.
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path(ListKind::Wishlist, 7).unwrap()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);

            clear();
            assert!(load(ListKind::Wishlist, 7).is_none());
        });
    }

    #[test]
    fn retrait_du_cache_ne_retire_que_l_adresse_donnee() {
        with_cache_dir("remove-cached", || {
            let m = Mock { items: RefCell::new((0..3).map(item).collect()), cap: 10, calls: Cell::new(0), fail_above: None };
            run(&m, false, 1);
            assert!(remove_cached(ListKind::Collection, 7, "https://a.bandcamp.com/album/1").unwrap());
            let urls: Vec<_> = load(ListKind::Collection, 7).unwrap().items.into_iter().filter_map(|i| i.url).collect();
            assert_eq!(urls, ["https://a.bandcamp.com/album/0", "https://a.bandcamp.com/album/2"]);
            assert!(!remove_cached(ListKind::Collection, 7, "https://a.bandcamp.com/album/1").unwrap());
        });
    }
}
