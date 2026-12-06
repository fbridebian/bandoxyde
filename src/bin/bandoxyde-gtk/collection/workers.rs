//! Lecteurs de fond des lieux d'artistes et des tags d'albums : un thread à la fois, arrêtable, résultat gardé sur disque
//! et renvoyé à l'interface par événements.

use crate::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// Échecs de suite (réseau coupé, limitation de débit) après lesquels un lecteur de fond s'arrête.
const BG_MAX_FAILS: u32 = 5;
/// Nombre de lectures entre deux sauvegardes du cache disque.
const SAVE_EVERY: u32 = 25;

/// État d'un lecteur de fond (lieux d'artistes ou tags d'éléments) : un seul thread à la fois, arrêtable.
pub(crate) struct BgRead {
    /// Clés dont la lecture a échoué pendant cette session (pas de nouvel essai automatique).
    pub(crate) failed: RefCell<HashSet<String>>,
    /// Un lecteur de fond est en cours.
    pub(crate) busy: Cell<bool>,
    /// Demande d'arrêt du lecteur de fond (champ vidé, déconnexion).
    pub(crate) stop: Arc<AtomicBool>,
}

impl BgRead {
    fn new() -> Self {
        Self { failed: RefCell::new(HashSet::new()), busy: Cell::new(false), stop: Arc::new(AtomicBool::new(false)) }
    }
}

/// Lieux des artistes et tags des éléments, partagés par Collection, Souhaits et Flux (une seule table et un seul
/// lecteur de fond pour chacun).
pub(crate) struct LocFilter {
    /// Origine de la page de l'artiste → (lieu affiché, lieu normalisé pour la recherche) ; lieu vide = aucun lieu sur sa page.
    pub(crate) map: RefCell<HashMap<String, (String, String)>>,
    /// Lecteur de fond des lieux (une requête par artiste).
    pub(crate) loc_read: BgRead,
    /// Tags des éléments (clé = URL de la page de l'élément) → tags passés par `fold`, séparés par des espaces ;
    /// chaîne vide = page lue, aucun tag. Même principe que les lieux, mais une requête par élément.
    pub(crate) tags: RefCell<HashMap<String, String>>,
    /// Lecteur de fond des tags (une page par élément).
    pub(crate) tag_read: BgRead,
}

impl LocFilter {
    /// Table initiale = cache disque (`~/.cache/bandoxyde/locations.json`).
    pub(crate) fn load() -> Rc<LocFilter> {
        let map = locations::load()
            .into_iter()
            .map(|(k, v)| {
                let folded = text::fold(&v);
                (k, (v, folded))
            })
            .collect();
        let tags = tags::load().into_iter().map(|(k, v)| (k, fold_tags(&v))).collect();
        Rc::new(LocFilter::new(map, tags))
    }

    /// Table donnée (lieux : origine de l'artiste → (lieu, lieu normalisé) ; tags : adresse de l'élément → tags normalisés),
    /// sans lecture du disque.
    pub(crate) fn new(map: HashMap<String, (String, String)>, tags: HashMap<String, String>) -> LocFilter {
        LocFilter { map: RefCell::new(map), loc_read: BgRead::new(), tags: RefCell::new(tags), tag_read: BgRead::new() }
    }
}

/// (artistes dont le lieu est connu, artistes distincts) dans la liste : avancement de la lecture des lieux.
pub(super) fn location_progress(lv: &ListView) -> (usize, usize) {
    let map = lv.locs.map.borrow();
    let mut seen = HashSet::new();
    let mut known = 0;
    for obj in list_entries(&lv.store) {
        let e = obj.borrow::<ListEntry>();
        let Some(key) = e.artist_key.as_deref() else { continue };
        if seen.contains(key) {
            continue;
        }
        if map.contains_key(key) {
            known += 1;
        }
        seen.insert(key.to_owned()); // une allocation par artiste distinct seulement
    }
    (known, seen.len())
}

/// Clés (`key_of`) des éléments de Collection et Souhaits dont le champ de filtre est rempli (`is_active`), dans l'ordre des listes.
fn list_keys(lists: [&ListView; 2], is_active: impl Fn(&ListView) -> bool, key_of: impl Fn(&ListEntry) -> Option<String>) -> Vec<String> {
    let mut keys = Vec::new();
    for lv in lists.into_iter().filter(|lv| is_active(lv)) {
        keys.extend(list_entries(&lv.store).filter_map(|obj| key_of(&obj.borrow::<ListEntry>())));
    }
    keys
}

/// Lance (ou arrête) un lecteur de fond selon que un champ de filtre est rempli (`active`, dans Collection, Souhaits ou Flux) : les
/// clés données par `keys` (appelée seulement si une lecture peut démarrer) qui ne sont ni connues (`is_known`) ni déjà en échec
/// sont lues par `spawn`, dans un thread, sans jamais en lancer deux à la fois. Rien n'est demandé à Bandcamp tant qu'aucun champ
/// n'est utilisé.
fn sync_bg_read(
    read: &BgRead,
    active: bool,
    keys: impl FnOnce() -> Vec<String>,
    is_known: impl Fn(&str) -> bool,
    spawn: impl FnOnce(Vec<String>, Arc<AtomicBool>),
) {
    if !active {
        read.stop.store(true, Ordering::Relaxed);
        return;
    }
    read.stop.store(false, Ordering::Relaxed);
    if read.busy.get() {
        return; // le lecteur en cours continue ; son événement « terminé » relancera s'il reste des clés
    }
    let todo: Vec<String> = {
        let failed = read.failed.borrow();
        let mut seen: HashSet<String> = HashSet::new();
        keys().into_iter().filter(|key| !is_known(key) && !failed.contains(key) && seen.insert(key.clone())).collect()
    };
    if todo.is_empty() {
        return;
    }
    read.busy.set(true);
    spawn(todo, read.stop.clone());
}

/// Lance (ou arrête) la lecture en arrière-plan des lieux d'artistes, selon les champs « Lieu » remplis.
/// Seuls les artistes des listes (Collection, Souhaits, Flux) filtrées par lieu sont lus (une requête par artiste, espacées de
/// `bandcamp::bulk_pause`, résultat gardé sur disque).
pub(crate) fn sync_locations(col: &ListView, wish: &ListView, feed: &FeedView, ev_tx: &async_channel::Sender<Event>) {
    let locs = &col.locs; // table partagée par les trois pages
    let list_active = |lv: &ListView| !lv.loc_query.borrow().is_empty();
    sync_bg_read(
        &locs.loc_read,
        list_active(col) || list_active(wish) || feed.loc_active(),
        || {
            let mut keys = list_keys([col, wish], list_active, |e| e.artist_key.clone());
            if feed.loc_active() {
                keys.extend(feed.artist_keys());
            }
            keys
        },
        |key| locs.map.borrow().contains_key(key),
        |todo, stop| {
            let ev_tx = ev_tx.clone();
            let generation = library::generation(); // relevée sur le fil GTK, avant tout `clear` : voir `write_if_current`
            thread::spawn(move || run_location_worker(todo, stop, generation, ev_tx));
        },
    );
}

/// (tags lus, pages illisibles, éléments avec une adresse) dans la liste : avancement de la lecture des tags.
/// « Illisible » = page en échec pendant cette session (album retiré, 404…) : elle n'est pas relue en boucle.
pub(super) fn tag_progress(lv: &ListView) -> (usize, usize, usize) {
    let (map, failed) = (lv.locs.tags.borrow(), lv.locs.tag_read.failed.borrow());
    let (mut known, mut unreadable, mut all) = (0, 0, 0);
    for obj in list_entries(&lv.store) {
        let Some(url) = obj.borrow::<ListEntry>().url.clone() else { continue };
        all += 1;
        if map.contains_key(&url) {
            known += 1;
        } else if failed.contains(&url) {
            unreadable += 1;
        }
    }
    (known, unreadable, all)
}

/// Lance (ou arrête) la lecture en arrière-plan des tags, selon les champs « Tag » remplis.
/// Seuls les éléments des listes (Collection, Souhaits, Flux) filtrées par tag sont lus (une page par élément, espacées de
/// `bandcamp::bulk_pause`, résultat gardé sur disque).
pub(crate) fn sync_tags(col: &ListView, wish: &ListView, feed: &FeedView, ev_tx: &async_channel::Sender<Event>) {
    let locs = &col.locs;
    let list_active = |lv: &ListView| !lv.tag_query.borrow().is_empty();
    sync_bg_read(
        &locs.tag_read,
        list_active(col) || list_active(wish) || feed.tag_active(),
        || {
            let mut keys = list_keys([col, wish], list_active, |e| e.item.url.clone());
            if feed.tag_active() {
                keys.extend(feed.tag_urls());
            }
            keys
        },
        |key| locs.tags.borrow().contains_key(key),
        |todo, stop| {
            let ev_tx = ev_tx.clone();
            let generation = library::generation(); // relevée sur le fil GTK, avant tout `clear` : voir `write_if_current`
            thread::spawn(move || run_tag_worker(todo, stop, generation, ev_tx));
        },
    );
}

/// Vrai si l'échec est définitif pour cette page (album supprimé ou retiré, page sans données Bandcamp) :
/// réessayer ne servirait à rien et cela ne dit rien de l'état du réseau. Sert aux tags et aux téléchargements en lot.
pub(crate) fn is_permanent_page_error(msg: &str) -> bool {
    ["HTTP 400", "HTTP 401", "HTTP 403", "HTTP 404", "HTTP 410", "data-tralbum"].iter().any(|k| msg.contains(k))
}

/// Boucle commune des lecteurs de fond : lit chaque clé de `todo` (`fetch`), l'ajoute au cache disque `cache`
/// (`to_cache`, sauvegardé par `save` toutes les `SAVE_EVERY` lectures) et envoie le résultat à l'interface (`item_event`).
/// S'arrête sur demande (`stop`) ou après `BG_MAX_FAILS` échecs de suite (réseau coupé, limitation de débit) ; un échec pour lequel
/// `counts_as_failure` est faux (page définitivement inaccessible) n'est pas une panne. Une pause de `bandcamp::bulk_pause` sépare deux
/// lectures, pour rester discret avec Bandcamp. Renvoie (arrêt sur échecs, dernière erreur comptée).
///
/// Arrêt demandé (champ vidé, déconnexion) : pas d'écriture finale. Les écritures périodiques et la finale passent par
/// `library::write_if_current` (les appelants), qui les écarte si la déconnexion a effacé le cache entre-temps.
#[allow(clippy::too_many_arguments)]
fn run_bg_worker<T, V>(
    todo: Vec<String>,
    stop: &AtomicBool,
    mut cache: HashMap<String, V>,
    ev_tx: &async_channel::Sender<Event>,
    fetch: impl Fn(&str) -> anyhow::Result<T>,
    to_cache: impl Fn(&T) -> V,
    save: impl Fn(&HashMap<String, V>) -> anyhow::Result<()>,
    item_event: impl Fn(String, Result<T, String>) -> Event,
    counts_as_failure: impl Fn(&str) -> bool,
    log_label: Option<&str>,
) -> (bool, Option<String>) {
    let (mut fails, mut dirty, mut aborted, mut stopped) = (0_u32, 0_u32, false, false);
    let mut last_error: Option<String> = None;
    for key in todo {
        if stop.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        match fetch(&key) {
            Ok(t) => {
                fails = 0;
                cache.insert(key.clone(), to_cache(&t));
                dirty += 1;
                if dirty >= SAVE_EVERY {
                    let _ = save(&cache);
                    dirty = 0;
                }
                let _ = ev_tx.send_blocking(item_event(key, Ok(t)));
            }
            Err(e) => {
                let msg = err_text(e);
                if let Some(label) = log_label {
                    eprintln!("[{label}] {key} : {msg}");
                }
                if counts_as_failure(&msg) {
                    fails += 1;
                    last_error = Some(msg.clone());
                }
                let _ = ev_tx.send_blocking(item_event(key, Err(msg)));
                if fails >= BG_MAX_FAILS {
                    aborted = true;
                    break;
                }
            }
        }
        bandcamp::bulk_pause();
    }
    if dirty > 0 && !stopped {
        let _ = save(&cache);
    }
    (aborted, last_error)
}

/// Thread de fond : lit les tags de chaque élément, les envoie à l'interface et les garde sur disque.
/// Une page définitivement inaccessible (404, album retiré…) est simplement ignorée : elle ne compte pas
/// comme une panne, sinon quelques albums supprimés suffisaient à interrompre toute la lecture.
fn run_tag_worker(todo: Vec<String>, stop: Arc<AtomicBool>, generation: u64, ev_tx: async_channel::Sender<Event>) {
    // Relâche `tag_read.busy` même si le thread panique (voir `guard`) : arrêt « sur échecs », avec la cause interne.
    let mut done =
        DoneGuard::new(&ev_tx, (true, Some(INTERNAL_ERROR.to_string())), |(aborted, last_error)| Event::TagsDone { aborted, last_error });
    let (aborted, last_error) = run_bg_worker(
        todo,
        &stop,
        tags::load(),
        &ev_tx,
        tags::fetch,
        |t: &Vec<String>| t.clone(),
        |map| library::write_if_current(generation, || tags::save(map)),
        Event::Tags,
        |msg| !is_permanent_page_error(msg),
        Some("tags"),
    );
    *done = (aborted, if aborted { last_error } else { None });
}

/// Thread de fond : lit le lieu de chaque artiste, l'envoie à l'interface et le garde sur disque.
fn run_location_worker(todo: Vec<String>, stop: Arc<AtomicBool>, generation: u64, ev_tx: async_channel::Sender<Event>) {
    // Relâche `loc_read.busy` même si le thread panique (voir `guard`).
    let mut done = DoneGuard::new(&ev_tx, true, |aborted| Event::LocationsDone { aborted });
    let (aborted, _) = run_bg_worker(
        todo,
        &stop,
        locations::load(),
        &ev_tx,
        locations::fetch,
        |loc: &Option<String>| loc.clone().unwrap_or_default(),
        |map| library::write_if_current(generation, || locations::save(map)),
        Event::Location,
        |_| true,
        None,
    );
    *done = aborted;
}
