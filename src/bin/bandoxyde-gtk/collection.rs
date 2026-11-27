//! Onglets Collection et Souhaits : liste virtualisée avec filtre, synchronisation et pochettes,
//! rangée par artiste (ligne dépliable par artiste, ses albums dessous).

use crate::prelude::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};

/// Action du bouton ▶ d'un artiste : (nom, adresses de ses albums). Posée après coup par `wire_lists`.
pub(crate) type PlayArtist = Rc<RefCell<Option<Rc<dyn Fn(String, Vec<String>)>>>>;

/// Un artiste de Collection / Souhaits : ses éléments (dans l'ordre de la liste, du plus récent au plus ancien).
/// Les artistes sont eux-mêmes rangés par leur élément le plus récent.
pub(crate) struct Group {
    /// Nom de l'artiste passé par `fold` (clé de regroupement et mémoire des artistes dépliés).
    key: String,
    /// Nom affiché.
    artist: String,
    /// Pochette de l'artiste : celle de son élément le plus récent.
    cover: Option<String>,
    items: Vec<Item>,
}

/// Élément du store de Collection / Souhaits : l'élément et ce que les filtres en dérivent (son texte de recherche,
/// `library::search_text`, et la clé de son artiste), calculés une seule fois à l'insertion — le filtre, appelé pour
/// chaque élément à chaque saisie, ne fait alors plus qu'une recherche de sous-chaînes, sans allocation.
/// Se déréférence en `Item`.
pub(crate) struct ListEntry {
    pub(crate) item: Item,
    hay: String,
    /// Clé de l'artiste (`locations::artist_key`) ; `None` si l'élément n'a pas d'adresse exploitable.
    pub(crate) artist_key: Option<String>,
}

impl ListEntry {
    pub(crate) fn new(item: Item) -> Self {
        let hay = library::search_text(&item);
        let artist_key = item.url.as_deref().and_then(locations::artist_key);
        Self { item, hay, artist_key }
    }
}

impl std::ops::Deref for ListEntry {
    type Target = Item;
    fn deref(&self) -> &Item {
        &self.item
    }
}

/// Délai sans frappe avant d'appliquer un filtre texte (Lieu, Tag) : chaque application refiltre toute la liste.
pub(crate) const FILTER_DEBOUNCE: Duration = Duration::from_millis(250);

/// Anti-rebond : `call` n'exécute `f` qu'après `delay` sans nouvel appel (un appel plus récent annule le précédent).
/// Même principe que les autres anti-rebonds de l'interface (compteur de génération), sans garder de `SourceId`.
#[derive(Clone, Default)]
pub(crate) struct Debounce(Rc<Cell<u32>>);

impl Debounce {
    pub(crate) fn call(&self, delay: Duration, f: impl FnOnce() + 'static) {
        let id = self.0.get().wrapping_add(1);
        self.0.set(id);
        let generation = self.0.clone();
        glib::timeout_add_local_once(delay, move || {
            if generation.get() == id {
                f();
            }
        });
    }
}

/// Parcourt un modèle de Collection / Souhaits (le store, ou la liste filtrée) : ses objets, dans l'ordre. Chacun
/// contient un `ListEntry` (`obj.borrow::<ListEntry>()`) ; un objet d'un autre type est ignoré.
pub(crate) fn list_entries<M: glib::prelude::IsA<gtk::gio::ListModel>>(model: &M) -> impl Iterator<Item = glib::BoxedAnyObject> + '_ {
    (0..model.n_items()).filter_map(move |i| model.item(i).and_downcast::<glib::BoxedAnyObject>())
}

/// Contenu d'une ligne de l'arbre : GTK appelle `create_func` pour *chaque* ligne (y compris les éléments, pour savoir
/// s'ils ont des enfants), donc les deux niveaux portent le même type d'objet et on les distingue par ce `match`.
pub(crate) enum Node {
    Group(Group),
    Item(Item),
}

/// Cible du menu contextuel pour la ligne `item` : un album (ou morceau), ou tous les éléments d'un artiste.
/// `None` si la ligne n'a pas d'adresse Bandcamp exploitable.
fn target_of(item: &gtk::ListItem) -> Option<RowTarget> {
    let tree_row = item.item().and_downcast::<gtk::TreeListRow>()?;
    let obj = tree_row.item().and_downcast::<glib::BoxedAnyObject>()?;
    let node = obj.borrow::<Node>();
    let web = |u: &Option<String>| u.clone().filter(|u| u.starts_with("https://"));
    match &*node {
        Node::Group(g) => {
            let urls: Vec<String> = g.items.iter().filter_map(|i| web(&i.url)).collect();
            (!urls.is_empty()).then(|| RowTarget::Artist { name: g.artist.clone(), urls })
        }
        Node::Item(it) => web(&it.url).map(|url| RowTarget::Album { url, title: it.title.clone() }),
    }
}

/// Arbre à deux niveaux au-dessus de `groups` : artistes, puis leurs éléments (créés au premier dépliage seulement).
/// `autoexpand` : tous les artistes sont dépliés (filtre actif), comme dans « Albums locaux ».
fn make_tree(groups: &gtk::gio::ListStore, autoexpand: bool) -> gtk::TreeListModel {
    gtk::TreeListModel::new(groups.clone(), false, autoexpand, |obj| {
        let boxed = obj.downcast_ref::<glib::BoxedAnyObject>()?;
        let node = boxed.borrow::<Node>();
        let Node::Group(group) = &*node else { return None }; // un élément n'a pas d'enfants
        let children = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
        let rows: Vec<glib::BoxedAnyObject> = group.items.iter().cloned().map(|it| glib::BoxedAnyObject::new(Node::Item(it))).collect();
        children.splice(0, 0, &rows);
        Some(children.upcast())
    })
}

/// Demande un regroupement par artiste au prochain tour de la boucle GTK (les demandes multiples sont fusionnées).
/// Applique les requêtes de filtre (recherche, lieu, tag) déjà mises à jour : refiltre la liste, regroupe par artiste et
/// remonte les résultats en haut.
fn apply_filter(lv: &Rc<ListView>) {
    lv.filter.changed(gtk::FilterChange::Different);
    schedule_regroup(lv); // même si la liste filtrée ne change pas, les artistes se (dé)plient selon le filtre
    if lv.filtered.n_items() > 0 {
        lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // résultats depuis le haut
    }
    update_status(lv);
}

fn schedule_regroup(lv: &Rc<ListView>) {
    if lv.regroup_pending.replace(true) {
        return;
    }
    let lv = lv.clone();
    glib::idle_add_local_once(move || {
        lv.regroup_pending.set(false);
        regroup(&lv);
    });
}

/// Reconstruit les artistes à partir de la liste filtrée. L'ordre des artistes est celui de leur premier élément
/// dans la liste (Bandcamp : du plus récent au plus ancien), donc le dernier achat / souhait en tête.
/// Sans filtre, les artistes ouverts par l'utilisateur le restent ; avec un filtre, tous sont dépliés
/// et l'état d'avant le filtre est retrouvé quand on l'efface.
fn regroup(lv: &ListView) {
    let filter_active = !lv.query.borrow().is_empty() || !lv.loc_query.borrow().is_empty() || !lv.tag_query.borrow().is_empty();
    let entries: Vec<glib::BoxedAnyObject> = list_entries(&lv.filtered).collect();

    // Signature du contenu, calculée par référence (sans cloner les éléments) : les relances sans changement
    // (lecture des tags/lieux toutes les 700 ms, synchro sans nouveauté) s'arrêtent ici. Même contenu qu'au dernier
    // passage : on ne touche à rien, ce qui évite de replier les artistes et de remonter la liste.
    let mut hasher = DefaultHasher::new();
    filter_active.hash(&mut hasher);
    lv.sort_az.get().hash(&mut hasher);
    for obj in &entries {
        let e = obj.borrow::<ListEntry>();
        (&e.url, &e.title, &e.artist, &e.art_url).hash(&mut hasher);
    }
    let sig = hasher.finish();
    if sig == lv.last_sig.get() {
        update_status(lv);
        return;
    }
    lv.last_sig.set(sig);

    let mut order: Vec<Group> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    // Nom d'artiste tel quel → groupe : `fold` (coûteux) n'est calculé qu'une fois par artiste distinct, pas par élément.
    let mut by_raw: HashMap<String, usize> = HashMap::new();
    for obj in &entries {
        let it = obj.borrow::<ListEntry>().item.clone();
        let idx = match by_raw.get(&it.artist) {
            Some(&n) => n,
            None => {
                let key = library::fold(&it.artist);
                let n = match index.get(&key) {
                    Some(&n) => n,
                    None => {
                        let artist = if it.artist.trim().is_empty() { "Artiste inconnu".to_string() } else { it.artist.clone() };
                        order.push(Group { key: key.clone(), artist, cover: None, items: vec![] });
                        index.insert(key, order.len() - 1);
                        order.len() - 1
                    }
                };
                by_raw.insert(it.artist.clone(), n);
                n
            }
        };
        let g = &mut order[idx];
        if g.cover.is_none() {
            g.cover = it.art_url.clone();
        }
        g.items.push(it);
    }
    // Par défaut : ordre de première apparition (dernier ajout en tête). A → Z : par nom, « artiste inconnu » à la fin.
    if lv.sort_az.get() {
        order.sort_by(|a, b| (a.key.is_empty(), &a.key).cmp(&(b.key.is_empty(), &b.key)));
    }

    // Artistes ouverts par l'utilisateur : relevés seulement si l'arbre précédent n'était pas déplié d'office.
    if !lv.tree_autoexpanded.get() {
        let old = lv.tree.borrow().clone();
        let mut open = lv.open.borrow_mut();
        open.clear();
        for i in 0..old.n_items() {
            let Some(row) = old.row(i) else { continue };
            if row.depth() == 0 && row.is_expanded() {
                if let Some(o) = row.item().and_downcast::<glib::BoxedAnyObject>() {
                    if let Node::Group(g) = &*o.borrow::<Node>() {
                        open.insert(g.key.clone());
                    }
                }
            }
        }
    }

    lv.selection.set_model(None::<&gtk::TreeListModel>);
    let objs: Vec<glib::BoxedAnyObject> = order.into_iter().map(|g| glib::BoxedAnyObject::new(Node::Group(g))).collect();
    lv.groups.splice(0, lv.groups.n_items(), &objs);
    let tree = make_tree(&lv.groups, filter_active);
    if !filter_active {
        let open = lv.open.borrow();
        if !open.is_empty() {
            // À l'envers : déplier une ligne ne décale pas celles qui la précèdent.
            for i in (0..tree.n_items()).rev() {
                let Some(row) = tree.row(i) else { continue };
                if let Some(o) = row.item().and_downcast::<glib::BoxedAnyObject>() {
                    if matches!(&*o.borrow::<Node>(), Node::Group(g) if open.contains(&g.key)) {
                        row.set_expanded(true);
                    }
                }
            }
        }
    }
    lv.selection.set_model(Some(&tree));
    if lv.scroll_reset.replace(false) && tree.n_items() > 0 {
        lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // changement d'ordre : on repart du haut
    }
    *lv.tree.borrow_mut() = tree;
    lv.tree_autoexpanded.set(filter_active);
    update_status(lv);
}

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

/// Lieux des artistes et tags des éléments, partagés par Collection et Souhaits (une seule table et un seul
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
                let folded = library::fold(&v);
                (k, (v, folded))
            })
            .collect();
        let tags = tags::load().into_iter().map(|(k, v)| (k, fold_tags(&v))).collect();
        Rc::new(LocFilter { map: RefCell::new(map), loc_read: BgRead::new(), tags: RefCell::new(tags), tag_read: BgRead::new() })
    }
}

/// Vrai si le lieu de l'artiste de `it` contient tous les mots de la requête (déjà passée par `fold`).
/// Un artiste dont le lieu n'est pas (encore) connu ne correspond pas dès qu'un lieu est demandé.
fn location_matches(e: &ListEntry, folded_query: &str, locs: &LocFilter) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    let Some(key) = e.artist_key.as_deref() else { return false };
    let map = locs.map.borrow();
    let Some((_, folded)) = map.get(key) else { return false };
    folded_query.split_whitespace().all(|w| folded.contains(w))
}

/// Tags d'un élément sous la forme stockée en mémoire : passés par `fold`, séparés par des espaces.
pub(crate) fn fold_tags(tags: &[String]) -> String {
    library::fold(&tags.join(" "))
}

/// Vrai si les tags de `it` contiennent tous les mots de la requête (déjà passée par `fold`).
/// Un élément dont les tags ne sont pas (encore) lus ne correspond pas dès qu'un tag est demandé.
fn tag_matches(it: &Item, folded_query: &str, locs: &LocFilter) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    let Some(url) = it.url.as_deref() else { return false };
    locs.tags.borrow().get(url).is_some_and(|t| tags::matches(t, folded_query))
}

/// (artistes dont le lieu est connu, artistes distincts) dans la liste : avancement de la lecture des lieux.
fn location_progress(lv: &ListView) -> (usize, usize) {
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

/// Lance (ou arrête) un lecteur de fond selon les champs de filtre remplis (`is_active`) : les clés (`key_of`) des
/// éléments des listes concernées qui ne sont ni connues (`is_known`) ni déjà en échec sont lues par `spawn`,
/// dans un thread, sans jamais en lancer deux à la fois. Rien n'est demandé à Bandcamp tant qu'aucun champ n'est utilisé.
fn sync_bg_read(
    read: &BgRead,
    lists: [&ListView; 2],
    is_active: impl Fn(&ListView) -> bool,
    key_of: impl Fn(&ListEntry) -> Option<String>,
    is_known: impl Fn(&str) -> bool,
    spawn: impl FnOnce(Vec<String>, Arc<AtomicBool>),
) {
    let active: Vec<&ListView> = lists.into_iter().filter(|lv| is_active(lv)).collect();
    if active.is_empty() {
        read.stop.store(true, Ordering::Relaxed);
        return;
    }
    read.stop.store(false, Ordering::Relaxed);
    if read.busy.get() {
        return; // le lecteur en cours continue ; son événement « terminé » relancera s'il reste des clés
    }
    let mut todo: Vec<String> = Vec::new();
    {
        let failed = read.failed.borrow();
        let mut seen: HashSet<String> = HashSet::new();
        for lv in &active {
            for obj in list_entries(&lv.store) {
                let Some(key) = key_of(&obj.borrow::<ListEntry>()) else { continue };
                if !is_known(&key) && !failed.contains(&key) && seen.insert(key.clone()) {
                    todo.push(key);
                }
            }
        }
    }
    if todo.is_empty() {
        return;
    }
    read.busy.set(true);
    spawn(todo, read.stop.clone());
}

/// Lance (ou arrête) la lecture en arrière-plan des lieux d'artistes, selon les champs « Lieu » remplis.
/// Seuls les artistes des listes filtrées par lieu sont lus (une requête par artiste, ~1 par seconde,
/// résultat gardé sur disque).
pub(crate) fn sync_locations(col: &ListView, wish: &ListView, ev_tx: &async_channel::Sender<Event>) {
    let locs = &col.locs; // table partagée par les deux listes
    sync_bg_read(
        &locs.loc_read,
        [col, wish],
        |lv| !lv.loc_query.borrow().is_empty(),
        |e| e.artist_key.clone(),
        |key| locs.map.borrow().contains_key(key),
        |todo, stop| {
            let ev_tx = ev_tx.clone();
            thread::spawn(move || run_location_worker(todo, stop, ev_tx));
        },
    );
}

/// (tags lus, pages illisibles, éléments avec une adresse) dans la liste : avancement de la lecture des tags.
/// « Illisible » = page en échec pendant cette session (album retiré, 404…) : elle n'est pas relue en boucle.
fn tag_progress(lv: &ListView) -> (usize, usize, usize) {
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
/// Seuls les éléments des listes filtrées par tag sont lus (une page par élément, ~1 par seconde,
/// résultat gardé sur disque).
pub(crate) fn sync_tags(col: &ListView, wish: &ListView, ev_tx: &async_channel::Sender<Event>) {
    let locs = &col.locs;
    sync_bg_read(
        &locs.tag_read,
        [col, wish],
        |lv| !lv.tag_query.borrow().is_empty(),
        |e| e.item.url.clone(),
        |key| locs.tags.borrow().contains_key(key),
        |todo, stop| {
            let ev_tx = ev_tx.clone();
            thread::spawn(move || run_tag_worker(todo, stop, ev_tx));
        },
    );
}

/// Vrai si l'échec est définitif pour cette page (album supprimé ou retiré, page sans données Bandcamp) :
/// réessayer ne servirait à rien et cela ne dit rien de l'état du réseau. Sert aux tags et aux téléchargements en lot.
pub(crate) fn is_permanent_page_error(msg: &str) -> bool {
    ["HTTP 400", "HTTP 401", "HTTP 403", "HTTP 404", "HTTP 410", "data-tralbum"].iter().any(|k| msg.contains(k))
}

/// Boucle commune des lecteurs de fond : lit chaque clé de `todo` (`fetch`), l'ajoute au cache disque `cache`
/// (`to_cache`, sauvegardé toutes les 25 lectures par `save`) et envoie le résultat à l'interface (`item_event`).
/// S'arrête sur demande (`stop`) ou après 5 échecs de suite (réseau coupé, limitation de débit) ; un échec pour lequel
/// `counts_as_failure` est faux (page définitivement inaccessible) n'est pas une panne. Une pause de 700 ms sépare deux
/// lectures, pour rester discret avec Bandcamp. Renvoie (arrêt sur échecs, dernière erreur comptée).
///
/// Arrêt demandé (champ vidé, déconnexion) : pas d'écriture finale, un cache ne doit pas réapparaître après la déconnexion.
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
                if dirty >= 25 {
                    let _ = save(&cache);
                    dirty = 0;
                }
                let _ = ev_tx.send_blocking(item_event(key, Ok(t)));
            }
            Err(e) => {
                let msg = format!("{e:#}");
                if let Some(label) = log_label {
                    eprintln!("[{label}] {key} : {msg}");
                }
                if counts_as_failure(&msg) {
                    fails += 1;
                    last_error = Some(msg.clone());
                }
                let _ = ev_tx.send_blocking(item_event(key, Err(msg)));
                if fails >= 5 {
                    aborted = true;
                    break;
                }
            }
        }
        thread::sleep(Duration::from_millis(700));
    }
    if dirty > 0 && !stopped {
        let _ = save(&cache);
    }
    (aborted, last_error)
}

/// Thread de fond : lit les tags de chaque élément, les envoie à l'interface et les garde sur disque.
/// Une page définitivement inaccessible (404, album retiré…) est simplement ignorée : elle ne compte pas
/// comme une panne, sinon quelques albums supprimés suffisaient à interrompre toute la lecture.
fn run_tag_worker(todo: Vec<String>, stop: Arc<AtomicBool>, ev_tx: async_channel::Sender<Event>) {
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
        tags::save,
        Event::Tags,
        |msg| !is_permanent_page_error(msg),
        Some("tags"),
    );
    *done = (aborted, if aborted { last_error } else { None });
}

/// Thread de fond : lit le lieu de chaque artiste, l'envoie à l'interface et le garde sur disque.
fn run_location_worker(todo: Vec<String>, stop: Arc<AtomicBool>, ev_tx: async_channel::Sender<Event>) {
    // Relâche `loc_read.busy` même si le thread panique (voir `guard`).
    let mut done = DoneGuard::new(&ev_tx, true, |aborted| Event::LocationsDone { aborted });
    let (aborted, _) = run_bg_worker(
        todo,
        &stop,
        locations::load(),
        &ev_tx,
        locations::fetch,
        |loc: &Option<String>| loc.clone().unwrap_or_default(),
        locations::save,
        Event::Location,
        |_| true,
        None,
    );
    *done = aborted;
}

/// Une liste distante (collection ou souhaits) : modèle complet en mémoire, mais seules
/// les lignes visibles sont construites (`ListView`), même avec des milliers d'éléments.
pub(crate) struct ListView {
    pub(crate) kind: ListKind,
    pub(crate) root: gtk::Stack, // "login" | "content"
    pub(crate) store: gtk::gio::ListStore,
    /// Adresses des éléments de `store`, tenues à jour par `replace_items` / `insert_items` / `remove_url` / `clear`
    /// (seuls points d'écriture du store) : `has_url` répond en O(1) au lieu de parcourir toute la liste.
    urls: RefCell<HashSet<String>>,
    pub(crate) filter: gtk::CustomFilter,
    pub(crate) filtered: gtk::FilterListModel,
    /// Sélection (aucune) posée sur l'arbre artistes → éléments ; son modèle est remplacé à chaque regroupement.
    pub(crate) selection: gtk::NoSelection,
    /// Un élément par artiste (`Group`), dans l'ordre d'affichage.
    groups: gtk::gio::ListStore,
    tree: RefCell<gtk::TreeListModel>,
    /// L'arbre courant a été déplié d'office (filtre actif) : son état n'est pas celui de l'utilisateur.
    tree_autoexpanded: Cell<bool>,
    /// Artistes (clé `fold`) ouverts par l'utilisateur hors filtre.
    open: RefCell<HashSet<String>>,
    /// Empreinte de la liste filtrée au dernier regroupement.
    last_sig: Cell<u64>,
    regroup_pending: Cell<bool>,
    /// Artistes classés de A à Z (sinon par dernier ajout).
    sort_az: Cell<bool>,
    /// Le prochain regroupement remonte la liste en haut (changement d'ordre).
    scroll_reset: Cell<bool>,
    /// Action du bouton ▶ d'un artiste.
    pub(crate) play_artist: PlayArtist,
    /// Menu contextuel des lignes (clic droit ou bouton ⋮).
    pub(crate) row_menu: RowMenu,
    pub(crate) view: gtk::ListView,
    pub(crate) search: gtk::SearchEntry,
    /// Filtre libre par lieu de l'artiste (en plus de la recherche), comme le champ « Lieu » d'Explorer.
    pub(crate) loc: gtk::Entry,
    /// Filtre libre par tag de l'album (lus sur la page de chaque élément, au besoin).
    pub(crate) tag: gtk::Entry,
    pub(crate) refresh_btn: gtk::Button,
    /// Télécharger en mp3 la liste affichée (Collection uniquement ; masqué sur Souhaits).
    pub(crate) dl_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    pub(crate) query: Rc<RefCell<String>>,
    /// Requête « Lieu » (déjà passée par `fold`).
    pub(crate) loc_query: Rc<RefCell<String>>,
    /// Requête « Tag » (déjà passée par `fold`).
    pub(crate) tag_query: Rc<RefCell<String>>,
    pub(crate) locs: Rc<LocFilter>,
    pub(crate) syncing: Cell<bool>,
}

impl ListView {
    /// Vrai si un élément de la liste a l'adresse `url` (recherche O(1)).
    pub(crate) fn has_url(&self, url: &str) -> bool {
        self.urls.borrow().contains(url)
    }

    /// Remplace tout le contenu de la liste.
    pub(crate) fn replace_items(&self, items: Vec<Item>) {
        *self.urls.borrow_mut() = items.iter().filter_map(|it| it.url.clone()).collect();
        self.store.splice(0, self.store.n_items(), &wrap_entries(items));
    }

    /// Insère `items` à la position `at` (ramenée à la fin de la liste si elle la dépasse).
    pub(crate) fn insert_items(&self, at: usize, items: Vec<Item>) {
        self.urls.borrow_mut().extend(items.iter().filter_map(|it| it.url.clone()));
        let at = (at as u32).min(self.store.n_items());
        self.store.splice(at, 0, &wrap_entries(items));
    }

    /// Retire de la liste tous les éléments d'adresse `url`.
    pub(crate) fn remove_url(&self, url: &str) {
        if !self.urls.borrow_mut().remove(url) {
            return;
        }
        let mut i = 0;
        while i < self.store.n_items() {
            let hit = self
                .store
                .item(i)
                .and_downcast::<glib::BoxedAnyObject>()
                .is_some_and(|o| o.borrow::<ListEntry>().url.as_deref() == Some(url));
            if hit {
                self.store.remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// Vide la liste.
    pub(crate) fn clear(&self) {
        self.urls.borrow_mut().clear();
        self.store.remove_all();
    }
}

fn wrap_entries(items: Vec<Item>) -> Vec<glib::BoxedAnyObject> {
    items.into_iter().map(|it| glib::BoxedAnyObject::new(ListEntry::new(it))).collect()
}

pub(crate) fn update_status(lv: &ListView) {
    let total = lv.store.n_items();
    let shown = lv.filtered.n_items();
    let noun = |n: u32| if n == 1 { "élément" } else { "éléments" };
    let loc_active = !lv.loc_query.borrow().is_empty();
    let tag_active = !lv.tag_query.borrow().is_empty();
    let artists = lv.groups.n_items();
    let mut base = if lv.query.borrow().is_empty() && !loc_active && !tag_active {
        format!("{artists} artiste(s) · {total} {}", noun(total))
    } else {
        format!("{artists} artiste(s) · {shown} sur {total} {}", noun(total))
    };
    if loc_active {
        let (known, all) = location_progress(lv);
        if known < all {
            base = format!("{base} · lieux lus : {known}/{all} artistes");
        }
    }
    if tag_active {
        let (known, unreadable, all) = tag_progress(lv);
        if known < all {
            base = if unreadable > 0 {
                format!("{base} · tags lus : {known}/{all} ({unreadable} illisible(s))")
            } else {
                format!("{base} · tags lus : {known}/{all}")
            };
        }
    }
    lv.status.set_label(&if lv.syncing.get() { format!("{base} · synchronisation…") } else { base });
}

/// Nom de l'icône d'entonnoir : `funnel-symbolic` (Adwaita récent), sinon une icône plus ancienne.
fn filter_icon_name() -> &'static str {
    let theme = gtk::gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d));
    match theme {
        Some(t) if t.has_icon("funnel-symbolic") => "funnel-symbolic",
        Some(t) if t.has_icon("view-filter-symbolic") => "view-filter-symbolic",
        _ => "edit-find-symbolic",
    }
}

/// Bouton entonnoir + popover (Tag, Lieu, ordre des artistes). Un point s'affiche sur le bouton tant qu'un
/// filtre (tag ou lieu) est actif. Renvoie le conteneur à placer dans la barre (bouton + point).
/// Les champs restent les mêmes objets qu'avant : leurs gestionnaires (`build_list_page`, `wire_lists`) n'ont pas changé.
fn build_filter_button(tag: &gtk::Entry, loc: &gtk::Entry, sort_dd: &gtk::DropDown) -> gtk::Overlay {
    let label = |text: &str| {
        let l = gtk::Label::builder().label(text).xalign(0.0).build();
        l.add_css_class("dim-label");
        l.add_css_class("caption");
        l
    };
    let clear_btn = gtk::Button::with_label("Effacer tag et lieu");
    clear_btn.add_css_class("flat");
    clear_btn.set_sensitive(false);
    clear_btn.set_halign(gtk::Align::End);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_width_request(260);
    content.append(&label("Tag"));
    content.append(tag);
    content.append(&label("Lieu"));
    content.append(loc);
    content.append(&label("Ordre des artistes"));
    content.append(sort_dd);
    content.append(&clear_btn);
    let pop = gtk::Popover::builder().child(&content).build();
    let btn = gtk::MenuButton::builder().icon_name(filter_icon_name()).popover(&pop).build();
    btn.add_css_class("flat");
    btn.set_tooltip_text(Some("Filtres : tag, lieu, ordre des artistes"));

    // Point « filtre actif » posé en haut à droite du bouton (ne capte pas les clics).
    let dot = gtk::Image::from_icon_name("media-record-symbolic");
    dot.set_pixel_size(10);
    dot.add_css_class("accent");
    dot.set_halign(gtk::Align::End);
    dot.set_valign(gtk::Align::Start);
    dot.set_margin_top(4);
    dot.set_margin_end(4);
    dot.set_can_target(false);
    dot.set_visible(false);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&btn));
    overlay.add_overlay(&dot);

    let refresh: Rc<dyn Fn()> = Rc::new({
        let (tag, loc, dot, clear_btn, btn) = (tag.clone(), loc.clone(), dot.clone(), clear_btn.clone(), btn.clone());
        move || {
            let active = !tag.text().trim().is_empty() || !loc.text().trim().is_empty();
            dot.set_visible(active);
            clear_btn.set_sensitive(active);
            btn.set_tooltip_text(Some(if active { "Filtres actifs (tag ou lieu)" } else { "Filtres : tag, lieu, ordre des artistes" }));
        }
    });
    for e in [tag, loc] {
        e.connect_changed({
            let refresh = refresh.clone();
            move |_| refresh()
        });
        e.connect_activate({
            let pop = pop.clone();
            move |_| pop.popdown() // Entrée : referme le popover, le filtre est déjà appliqué
        });
    }
    clear_btn.connect_clicked({
        let (tag, loc) = (tag.clone(), loc.clone());
        move |_| {
            tag.set_text("");
            loc.set_text("");
        }
    });
    overlay
}

pub(crate) fn build_list_page(kind: ListKind, covers: Rc<CoverCache>, locs: Rc<LocFilter>, on_login: impl Fn() + 'static) -> Rc<ListView> {
    // Page « connexion requise »
    let login_btn = gtk::Button::with_label("Se connecter");
    login_btn.add_css_class("suggested-action");
    login_btn.add_css_class("pill");
    login_btn.set_halign(gtk::Align::Center);
    login_btn.connect_clicked(move |_| on_login());
    let login_page = adw::StatusPage::builder()
        .icon_name("avatar-default-symbolic")
        .title("Connexion requise")
        .description("Connecte-toi à Bandcamp pour afficher ta collection et ta liste de souhaits.")
        .child(&login_btn)
        .build();

    // Modèle : store → filtre (recherche sur TOUS les éléments) → sélection → vue
    let query = Rc::new(RefCell::new(String::new()));
    let loc_query = Rc::new(RefCell::new(String::new()));
    let tag_query = Rc::new(RefCell::new(String::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = gtk::CustomFilter::new({
        let (query, loc_query, tag_query, locs) = (query.clone(), loc_query.clone(), tag_query.clone(), locs.clone());
        move |obj| {
            let (q, lq, tq) = (query.borrow(), loc_query.borrow(), tag_query.borrow());
            if q.is_empty() && lq.is_empty() && tq.is_empty() {
                return true;
            }
            let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
            let e = o.borrow::<ListEntry>();
            library::words_match(&e.hay, q.as_str()) && location_matches(&e, lq.as_str(), &locs) && tag_matches(&e.item, tq.as_str(), &locs)
        }
    });
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    // Puis regroupement par artiste : filtered → artistes (`regroup`) → arbre artistes/éléments → sélection → vue.
    let groups = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let tree = make_tree(&groups, false);
    let selection = gtk::NoSelection::new(Some(tree.clone()));
    let play_artist: PlayArtist = Rc::new(RefCell::new(None));
    let row_menu: RowMenu = Rc::new(RefCell::new(None));
    let cfg = bandoxyde::config::load();
    let sort_az = match kind {
        ListKind::Collection => cfg.collection_sort_az,
        ListKind::Wishlist => cfg.wishlist_sort_az,
    };

    // Lignes : [flèche] pochette | titre + sous-titre | icône lecture. Niveau 0 = artiste (pochette de son dernier
    // élément, nombre d'éléments), niveau 1 = élément (titre, type) ; un clic sur un élément le charge.
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup({
        let (play_artist, row_menu) = (play_artist.clone(), row_menu.clone());
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
            img.set_pixel_size(48);
            let title = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
            let sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
            sub.add_css_class("dim-label");
            sub.add_css_class("caption");
            let txt = gtk::Box::new(gtk::Orientation::Vertical, 2);
            txt.set_hexpand(true);
            txt.set_valign(gtk::Align::Center);
            txt.append(&title);
            txt.append(&sub);
            let play = gtk::Image::from_icon_name("media-playback-start-symbolic");
            play.add_css_class("dim-label");
            // ▶ des lignes d'artiste : lit tous ses albums. La ligne est relue au clic (la ligne GTK est recyclée).
            let play_btn = gtk::Button::from_icon_name("media-playback-start-symbolic");
            play_btn.add_css_class("flat");
            play_btn.set_valign(gtk::Align::Center);
            play_btn.set_tooltip_text(Some("Lire tous les albums de cet artiste"));
            play_btn.connect_clicked({
                let (weak, play_artist) = (item.downgrade(), play_artist.clone());
                move |_| {
                    let Some(item) = weak.upgrade() else { return };
                    let Some(tree_row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
                    let Some(obj) = tree_row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
                    let (name, urls) = match &*obj.borrow::<Node>() {
                        Node::Group(g) => (g.artist.clone(), g.items.iter().filter_map(|i| i.url.clone()).collect::<Vec<_>>()),
                        Node::Item(_) => return,
                    };
                    let action = play_artist.borrow().clone();
                    if let (Some(f), false) = (action, urls.is_empty()) {
                        f(name, urls);
                    }
                }
            });
            // ⋮ : menu contextuel (lire, ajouter à la file, playlist locale, télécharger, ouvrir sur Bandcamp).
            let more_btn = gtk::Button::from_icon_name("view-more-symbolic");
            more_btn.add_css_class("flat");
            more_btn.set_valign(gtk::Align::Center);
            more_btn.set_tooltip_text(Some("Actions (ou clic droit sur la ligne)"));
            more_btn.connect_clicked({
                let (weak, row_menu) = (item.downgrade(), row_menu.clone());
                move |b| {
                    let Some(item) = weak.upgrade() else { return };
                    let Some(target) = target_of(&item) else { return };
                    let menu = row_menu.borrow().clone();
                    if let Some(f) = menu {
                        f(b.upcast_ref::<gtk::Widget>(), None, b, target);
                    }
                }
            });
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.set_margin_top(6);
            row.set_margin_bottom(6);
            row.set_margin_start(4);
            row.set_margin_end(4);
            row.append(&img);
            row.append(&txt);
            row.append(&play);
            row.append(&play_btn);
            row.append(&more_btn);
            let expander = gtk::TreeExpander::new();
            expander.set_child(Some(&row));
            // Clic droit n'importe où sur la ligne : même menu, ouvert au point cliqué.
            let right_click = gtk::GestureClick::builder().button(3).build();
            right_click.connect_pressed({
                let (weak, row_menu, more_btn) = (item.downgrade(), row_menu.clone(), more_btn.clone());
                move |g, _, x, y| {
                    let Some(item) = weak.upgrade() else { return };
                    let Some(target) = target_of(&item) else { return };
                    let widget = g.widget();
                    let menu = row_menu.borrow().clone();
                    if let Some(f) = menu {
                        g.set_state(gtk::EventSequenceState::Claimed);
                        f(&widget, Some((x as i32, y as i32)), &more_btn, target);
                    }
                }
            });
            expander.add_controller(right_click);
            item.set_child(Some(&expander));
        }
    });
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(tree_row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
            let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
            expander.set_list_row(Some(&tree_row));
            let Some(obj) = tree_row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(row) = expander.child().and_downcast::<gtk::Box>() else { return };
            let Some(img) = row.first_child().and_downcast::<gtk::Image>() else { return };
            let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
            let Some(play) = txt.next_sibling().and_downcast::<gtk::Image>() else { return };
            let Some(play_btn) = play.next_sibling().and_downcast::<gtk::Button>() else { return };
            let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
            let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
            let node = obj.borrow::<Node>();
            match &*node {
                Node::Group(g) => {
                    let n = g.items.len();
                    title.set_label(&g.artist);
                    title.add_css_class("heading");
                    sub.set_label(&format!("{n} {}", if n == 1 { "élément" } else { "éléments" }));
                    img.set_pixel_size(48);
                    play.set_visible(false);
                    play_btn.set_visible(true);
                    covers.show(&img, g.cover.as_deref()); // téléchargée seulement pour les lignes visibles
                }
                Node::Item(it) => {
                    title.set_label(&it.title);
                    title.remove_css_class("heading");
                    sub.set_label(kind_label(&it.kind));
                    img.set_pixel_size(40);
                    play.set_visible(true);
                    play_btn.set_visible(false);
                    covers.show(&img, it.art_url.as_deref());
                }
            }
        }
    });
    factory.connect_unbind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
            expander.set_list_row(None);
            if let Some(img) = expander.child().and_downcast::<gtk::Box>().and_then(|r| r.first_child()).and_downcast::<gtk::Image>() {
                covers.show(&img, None);
            }
        }
    });
    let view = gtk::ListView::new(Some(selection.clone()), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);

    // Page : filtre + actualiser, état, liste
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans toute la liste…").hexpand(true).build();
    let loc = gtk::Entry::builder().placeholder_text("Lieu…").hexpand(true).build();
    loc.set_tooltip_text(Some("Filtrer par lieu de l'artiste (ex. « France », « Berlin »)"));
    let tag = gtk::Entry::builder().placeholder_text("Tag…").hexpand(true).build();
    tag.set_tooltip_text(Some("Filtrer par tag de l'album (ex. « ambient », « jazz »). Les tags sont lus sur la page de chaque album : c'est long la première fois."));
    let sort_dd = gtk::DropDown::from_strings(&["Dernier ajout", "A → Z"]);
    sort_dd.set_selected(u32::from(sort_az));
    sort_dd.set_tooltip_text(Some("Ordre des artistes"));
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Resynchroniser toute la liste avec Bandcamp"));
    let dl_btn = gtk::Button::from_icon_name("folder-download-symbolic");
    dl_btn.add_css_class("flat");
    dl_btn.set_tooltip_text(Some(
        "Télécharger en mp3 les albums affichés (toute la collection sans filtre), dans le dossier de téléchargement",
    ));
    dl_btn.set_visible(kind == ListKind::Collection);
    // Tag, lieu et ordre des artistes vivent dans un popover (bouton entonnoir) : la barre ne garde que recherche + ↻.
    let filter_box = build_filter_button(&tag, &loc, &sort_dd);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&filter_box);
    top.append(&dl_btn);
    top.append(&refresh_btn);
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();
    scrolled.add_css_class("card");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&status);
    col.append(&scrolled);
    let clamp =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();

    let root = gtk::Stack::new();
    root.add_named(&login_page, Some("login"));
    root.add_named(&clamp, Some("content"));
    root.set_visible_child_name("login");

    let lv = Rc::new(ListView {
        kind,
        root,
        store,
        urls: RefCell::new(HashSet::new()),
        filter,
        filtered,
        selection,
        groups,
        tree: RefCell::new(tree),
        tree_autoexpanded: Cell::new(false),
        open: RefCell::new(HashSet::new()),
        last_sig: Cell::new(0),
        regroup_pending: Cell::new(false),
        sort_az: Cell::new(sort_az),
        scroll_reset: Cell::new(false),
        play_artist,
        row_menu,
        view,
        search,
        loc,
        tag,
        refresh_btn,
        dl_btn,
        status,
        query,
        loc_query,
        tag_query,
        locs,
        syncing: Cell::new(false),
    });
    // Ordre des artistes : dernier ajout / A → Z (mémorisé dans la config, une valeur par liste).
    sort_dd.connect_selected_notify({
        let lv = lv.clone();
        move |d| {
            let az = d.selected() == 1;
            if lv.sort_az.replace(az) == az {
                return;
            }
            lv.scroll_reset.set(true);
            schedule_regroup(&lv);
            let wishlist = lv.kind == ListKind::Wishlist;
            thread::spawn(move || {
                let _ = bandoxyde::config::set_sort_az(wishlist, az);
            });
        }
    });
    // Tout changement de la liste filtrée (recherche, lieu, tag, synchro) relance le regroupement par artiste.
    lv.filtered.connect_items_changed({
        let lv = lv.clone();
        move |_, _, _, _| schedule_regroup(&lv)
    });
    lv.search.connect_search_changed({
        let lv = lv.clone();
        move |s| {
            *lv.query.borrow_mut() = library::fold(s.text().trim());
            apply_filter(&lv);
        }
    });
    // Filtre par lieu : même principe, mais la requête est mise à jour tout de suite et le refiltrage attend la fin de la
    // frappe (la lecture des lieux manquants est lancée, avec le même anti-rebond, par `wire_lists`).
    lv.loc.connect_changed({
        let (lv, debounce) = (lv.clone(), Debounce::default());
        move |e| {
            *lv.loc_query.borrow_mut() = library::fold(e.text().trim());
            let lv = lv.clone();
            debounce.call(FILTER_DEBOUNCE, move || apply_filter(&lv));
        }
    });
    // Filtre par tag : même principe (la lecture des tags manquants est lancée par `wire_lists`).
    lv.tag.connect_changed({
        let (lv, debounce) = (lv.clone(), Debounce::default());
        move |e| {
            *lv.tag_query.borrow_mut() = library::fold(e.text().trim());
            let lv = lv.clone();
            debounce.call(FILTER_DEBOUNCE, move || apply_filter(&lv));
        }
    });
    lv
}
