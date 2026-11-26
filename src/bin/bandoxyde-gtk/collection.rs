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
    let mut order: Vec<Group> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    // Nom d'artiste tel quel → groupe : `fold` (coûteux) n'est calculé qu'une fois par artiste distinct, pas par élément.
    let mut by_raw: HashMap<String, usize> = HashMap::new();
    let mut hasher = DefaultHasher::new();
    filter_active.hash(&mut hasher);
    lv.sort_az.get().hash(&mut hasher);
    for i in 0..lv.filtered.n_items() {
        let Some(obj) = lv.filtered.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
        let it = obj.borrow::<Item>().clone();
        (&it.url, &it.title, &it.artist, &it.art_url).hash(&mut hasher);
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
    // Même contenu qu'au dernier passage (lecture des tags/lieux, synchro sans nouveauté) : on ne touche à rien,
    // ce qui évite de replier les artistes et de remonter la liste.
    let sig = hasher.finish();
    if sig == lv.last_sig.get() {
        update_status(lv);
        return;
    }
    lv.last_sig.set(sig);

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

/// Lieux des artistes, partagés par Collection et Souhaits (une seule table, un seul lecteur de fond).
pub(crate) struct LocFilter {
    /// Origine de la page de l'artiste → (lieu affiché, lieu normalisé pour la recherche) ; lieu vide = aucun lieu sur sa page.
    pub(crate) map: RefCell<HashMap<String, (String, String)>>,
    /// Artistes dont la lecture a échoué pendant cette session (pas de nouvel essai automatique).
    pub(crate) failed: RefCell<HashSet<String>>,
    /// Un lecteur de fond est en cours.
    pub(crate) busy: Cell<bool>,
    /// Demande d'arrêt du lecteur de fond (champs « Lieu » vidés).
    pub(crate) stop: Arc<AtomicBool>,
    /// Tags des éléments (clé = URL de la page de l'élément) → tags passés par `fold`, séparés par des espaces ;
    /// chaîne vide = page lue, aucun tag. Même principe que les lieux, mais une requête par élément.
    pub(crate) tags: RefCell<HashMap<String, String>>,
    pub(crate) tags_failed: RefCell<HashSet<String>>,
    pub(crate) tags_busy: Cell<bool>,
    pub(crate) tags_stop: Arc<AtomicBool>,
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
        Rc::new(LocFilter {
            map: RefCell::new(map),
            failed: RefCell::new(HashSet::new()),
            busy: Cell::new(false),
            stop: Arc::new(AtomicBool::new(false)),
            tags: RefCell::new(tags),
            tags_failed: RefCell::new(HashSet::new()),
            tags_busy: Cell::new(false),
            tags_stop: Arc::new(AtomicBool::new(false)),
        })
    }
}

/// Vrai si le lieu de l'artiste de `it` contient tous les mots de la requête (déjà passée par `fold`).
/// Un artiste dont le lieu n'est pas (encore) connu ne correspond pas dès qu'un lieu est demandé.
fn location_matches(it: &Item, folded_query: &str, locs: &LocFilter) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    let Some(key) = it.url.as_deref().and_then(locations::artist_key) else { return false };
    let map = locs.map.borrow();
    let Some((_, folded)) = map.get(&key) else { return false };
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
    for i in 0..lv.store.n_items() {
        let Some(obj) = lv.store.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
        let Some(key) = obj.borrow::<Item>().url.as_deref().and_then(locations::artist_key) else { continue };
        if seen.contains(&key) {
            continue;
        }
        if map.contains_key(&key) {
            known += 1;
        }
        seen.insert(key);
    }
    (known, seen.len())
}

/// Lance (ou arrête) la lecture en arrière-plan des lieux d'artistes, selon les champs « Lieu » remplis.
/// Rien n'est demandé à Bandcamp tant qu'aucun champ « Lieu » n'est utilisé ; seuls les artistes des
/// listes filtrées par lieu sont lus (une requête par artiste, ~1 par seconde, résultat gardé sur disque).
pub(crate) fn sync_locations(col: &ListView, wish: &ListView, ev_tx: &async_channel::Sender<Event>) {
    let locs = col.locs.clone(); // table partagée par les deux listes
    let active: Vec<&ListView> = [col, wish].into_iter().filter(|lv| !lv.loc_query.borrow().is_empty()).collect();
    if active.is_empty() {
        locs.stop.store(true, Ordering::Relaxed);
        return;
    }
    locs.stop.store(false, Ordering::Relaxed);
    if locs.busy.get() {
        return; // le lecteur en cours continue ; `LocationsDone` relancera s'il reste des artistes
    }
    let mut todo: Vec<String> = Vec::new();
    {
        let (map, failed) = (locs.map.borrow(), locs.failed.borrow());
        let mut seen: HashSet<String> = HashSet::new();
        for lv in &active {
            for i in 0..lv.store.n_items() {
                let Some(obj) = lv.store.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
                let Some(key) = obj.borrow::<Item>().url.as_deref().and_then(locations::artist_key) else { continue };
                if !map.contains_key(&key) && !failed.contains(&key) && seen.insert(key.clone()) {
                    todo.push(key);
                }
            }
        }
    }
    if todo.is_empty() {
        return;
    }
    locs.busy.set(true);
    let (stop, ev_tx) = (locs.stop.clone(), ev_tx.clone());
    thread::spawn(move || run_location_worker(todo, stop, ev_tx));
}

/// (tags lus, pages illisibles, éléments avec une adresse) dans la liste : avancement de la lecture des tags.
/// « Illisible » = page en échec pendant cette session (album retiré, 404…) : elle n'est pas relue en boucle.
fn tag_progress(lv: &ListView) -> (usize, usize, usize) {
    let (map, failed) = (lv.locs.tags.borrow(), lv.locs.tags_failed.borrow());
    let (mut known, mut unreadable, mut all) = (0, 0, 0);
    for i in 0..lv.store.n_items() {
        let Some(obj) = lv.store.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
        let Some(url) = obj.borrow::<Item>().url.clone() else { continue };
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
/// Rien n'est demandé à Bandcamp tant qu'aucun champ « Tag » n'est utilisé ; seuls les éléments des
/// listes filtrées par tag sont lus (une page par élément, ~1 par seconde, résultat gardé sur disque).
pub(crate) fn sync_tags(col: &ListView, wish: &ListView, ev_tx: &async_channel::Sender<Event>) {
    let locs = col.locs.clone();
    let active: Vec<&ListView> = [col, wish].into_iter().filter(|lv| !lv.tag_query.borrow().is_empty()).collect();
    if active.is_empty() {
        locs.tags_stop.store(true, Ordering::Relaxed);
        return;
    }
    locs.tags_stop.store(false, Ordering::Relaxed);
    if locs.tags_busy.get() {
        return; // le lecteur en cours continue ; `TagsDone` relancera s'il reste des éléments
    }
    let mut todo: Vec<String> = Vec::new();
    {
        let (map, failed) = (locs.tags.borrow(), locs.tags_failed.borrow());
        let mut seen: HashSet<String> = HashSet::new();
        for lv in &active {
            for i in 0..lv.store.n_items() {
                let Some(obj) = lv.store.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
                let Some(url) = obj.borrow::<Item>().url.clone() else { continue };
                if !map.contains_key(&url) && !failed.contains(&url) && seen.insert(url.clone()) {
                    todo.push(url);
                }
            }
        }
    }
    if todo.is_empty() {
        return;
    }
    locs.tags_busy.set(true);
    let (stop, ev_tx) = (locs.tags_stop.clone(), ev_tx.clone());
    thread::spawn(move || run_tag_worker(todo, stop, ev_tx));
}

/// Vrai si l'échec est définitif pour cette page (album supprimé ou retiré, page sans données Bandcamp) :
/// réessayer ne servirait à rien et cela ne dit rien de l'état du réseau. Sert aux tags et aux téléchargements en lot.
pub(crate) fn is_permanent_page_error(msg: &str) -> bool {
    ["HTTP 400", "HTTP 401", "HTTP 403", "HTTP 404", "HTTP 410", "data-tralbum"].iter().any(|k| msg.contains(k))
}

/// Thread de fond : lit les tags de chaque élément, les envoie à l'interface et les garde sur disque.
/// Il s'arrête sur demande (`stop`) ou après 5 échecs RÉSEAU de suite (réseau coupé, limitation de débit).
/// Une page définitivement inaccessible (404, album retiré…) est simplement ignorée : elle ne compte pas
/// comme une panne, sinon quelques albums supprimés suffisaient à interrompre toute la lecture.
fn run_tag_worker(todo: Vec<String>, stop: Arc<AtomicBool>, ev_tx: async_channel::Sender<Event>) {
    let mut cache = tags::load();
    let (mut fails, mut dirty, mut aborted, mut stopped) = (0_u32, 0_u32, false, false);
    let mut last_error: Option<String> = None;
    for url in todo {
        if stop.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        match tags::fetch(&url) {
            Ok(t) => {
                fails = 0;
                cache.insert(url.clone(), t.clone());
                dirty += 1;
                if dirty >= 25 {
                    let _ = tags::save(&cache);
                    dirty = 0;
                }
                let _ = ev_tx.send_blocking(Event::Tags(url, Ok(t)));
            }
            Err(e) => {
                let msg = format!("{e:#}");
                eprintln!("[tags] {url} : {msg}");
                if !is_permanent_page_error(&msg) {
                    fails += 1;
                    last_error = Some(msg.clone());
                }
                let _ = ev_tx.send_blocking(Event::Tags(url, Err(msg)));
                if fails >= 5 {
                    aborted = true;
                    break;
                }
            }
        }
        thread::sleep(Duration::from_millis(700));
    }
    // Arrêt demandé (champ vidé, déconnexion) : pas d'écriture finale (le cache ne doit pas réapparaître après la déconnexion).
    if dirty > 0 && !stopped {
        let _ = tags::save(&cache);
    }
    let _ = ev_tx.send_blocking(Event::TagsDone { aborted, last_error: if aborted { last_error } else { None } });
}

/// Thread de fond : lit le lieu de chaque artiste, l'envoie à l'interface et le garde sur disque.
/// Il s'arrête sur demande (`stop`) ou après 5 échecs de suite (réseau coupé, limitation de débit).
fn run_location_worker(todo: Vec<String>, stop: Arc<AtomicBool>, ev_tx: async_channel::Sender<Event>) {
    let mut cache = locations::load();
    let (mut fails, mut dirty, mut aborted, mut stopped) = (0_u32, 0_u32, false, false);
    for origin in todo {
        if stop.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        match locations::fetch(&origin) {
            Ok(loc) => {
                fails = 0;
                cache.insert(origin.clone(), loc.clone().unwrap_or_default());
                dirty += 1;
                if dirty >= 25 {
                    let _ = locations::save(&cache);
                    dirty = 0;
                }
                let _ = ev_tx.send_blocking(Event::Location(origin, Ok(loc)));
            }
            Err(e) => {
                fails += 1;
                let _ = ev_tx.send_blocking(Event::Location(origin, Err(format!("{e:#}"))));
                if fails >= 5 {
                    aborted = true;
                    break;
                }
            }
        }
        thread::sleep(Duration::from_millis(700)); // discret, comme le pré-téléchargement hors ligne
    }
    // Arrêt demandé (champ vidé, déconnexion) : pas d'écriture finale, un cache ne doit pas réapparaître après la déconnexion.
    if dirty > 0 && !stopped {
        let _ = locations::save(&cache);
    }
    let _ = ev_tx.send_blocking(Event::LocationsDone { aborted });
}

/// Une liste distante (collection ou souhaits) : modèle complet en mémoire, mais seules
/// les lignes visibles sont construites (`ListView`), même avec des milliers d'éléments.
pub(crate) struct ListView {
    pub(crate) kind: ListKind,
    pub(crate) root: gtk::Stack, // "login" | "content"
    pub(crate) store: gtk::gio::ListStore,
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
            let it = o.borrow::<Item>();
            library::matches(&it, q.as_str()) && location_matches(&it, lq.as_str(), &locs) && tag_matches(&it, tq.as_str(), &locs)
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
    dl_btn.set_tooltip_text(Some("Télécharger en mp3 les albums affichés (toute la collection sans filtre), dossier au choix"));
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
            lv.filter.changed(gtk::FilterChange::Different);
            schedule_regroup(&lv); // même si la liste filtrée ne change pas, les artistes se (dé)plient selon le filtre
            if lv.filtered.n_items() > 0 {
                lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // résultats depuis le haut
            }
            update_status(&lv);
        }
    });
    // Filtre par lieu : même principe (la lecture des lieux manquants est lancée par `wire_lists`).
    lv.loc.connect_changed({
        let lv = lv.clone();
        move |e| {
            *lv.loc_query.borrow_mut() = library::fold(e.text().trim());
            lv.filter.changed(gtk::FilterChange::Different);
            schedule_regroup(&lv);
            if lv.filtered.n_items() > 0 {
                lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
            update_status(&lv);
        }
    });
    // Filtre par tag : même principe (la lecture des tags manquants est lancée par `wire_lists`).
    lv.tag.connect_changed({
        let lv = lv.clone();
        move |e| {
            *lv.tag_query.borrow_mut() = library::fold(e.text().trim());
            lv.filter.changed(gtk::FilterChange::Different);
            schedule_regroup(&lv);
            if lv.filtered.n_items() > 0 {
                lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
            update_status(&lv);
        }
    });
    lv
}
