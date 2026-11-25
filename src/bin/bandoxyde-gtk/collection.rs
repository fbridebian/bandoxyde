//! Onglets Collection et Souhaits : liste virtualisée avec filtre, synchronisation et pochettes.

use crate::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// (éléments dont les tags sont lus, éléments avec une adresse) dans la liste : avancement de la lecture des tags.
fn tag_progress(lv: &ListView) -> (usize, usize) {
    let map = lv.locs.tags.borrow();
    let (mut known, mut all) = (0, 0);
    for i in 0..lv.store.n_items() {
        let Some(obj) = lv.store.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
        let Some(url) = obj.borrow::<Item>().url.clone() else { continue };
        all += 1;
        if map.contains_key(&url) {
            known += 1;
        }
    }
    (known, all)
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

/// Thread de fond : lit les tags de chaque élément, les envoie à l'interface et les garde sur disque.
/// Il s'arrête sur demande (`stop`) ou après 5 échecs de suite (réseau coupé, limitation de débit).
fn run_tag_worker(todo: Vec<String>, stop: Arc<AtomicBool>, ev_tx: async_channel::Sender<Event>) {
    let mut cache = tags::load();
    let (mut fails, mut dirty, mut aborted, mut stopped) = (0_u32, 0_u32, false, false);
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
                fails += 1;
                let _ = ev_tx.send_blocking(Event::Tags(url, Err(format!("{e:#}"))));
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
    let _ = ev_tx.send_blocking(Event::TagsDone { aborted });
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
    pub(crate) view: gtk::ListView,
    pub(crate) search: gtk::SearchEntry,
    /// Filtre libre par lieu de l'artiste (en plus de la recherche), comme le champ « Lieu » d'Explorer.
    pub(crate) loc: gtk::Entry,
    /// Filtre libre par tag de l'album (lus sur la page de chaque élément, au besoin).
    pub(crate) tag: gtk::Entry,
    pub(crate) refresh_btn: gtk::Button,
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
    let mut base = if lv.query.borrow().is_empty() && !loc_active && !tag_active {
        format!("{total} {}", noun(total))
    } else {
        format!("{shown} sur {total} {}", noun(total))
    };
    if loc_active {
        let (known, all) = location_progress(lv);
        if known < all {
            base = format!("{base} · lieux lus : {known}/{all} artistes");
        }
    }
    if tag_active {
        let (known, all) = tag_progress(lv);
        if known < all {
            base = format!("{base} · tags lus : {known}/{all}");
        }
    }
    lv.status.set_label(&if lv.syncing.get() { format!("{base} · synchronisation…") } else { base });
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
    let selection = gtk::NoSelection::new(Some(filtered.clone()));

    // Lignes : pochette | titre + artiste | icône lecture
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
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
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        row.set_margin_start(10);
        row.set_margin_end(12);
        row.append(&img);
        row.append(&txt);
        row.append(&play);
        item.set_child(Some(&row));
    });
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(row) = item.child().and_downcast::<gtk::Box>() else { return };
            let Some(img) = row.first_child().and_downcast::<gtk::Image>() else { return };
            let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
            let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
            let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
            let it = obj.borrow::<Item>();
            title.set_label(&it.title);
            sub.set_label(&format!("{} · {}", it.artist, kind_label(&it.kind)));
            covers.show(&img, it.art_url.as_deref()); // téléchargée seulement pour les lignes visibles
        }
    });
    factory.connect_unbind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            if let Some(img) = item.child().and_downcast::<gtk::Box>().and_then(|r| r.first_child()).and_downcast::<gtk::Image>() {
                covers.show(&img, None);
            }
        }
    });
    let view = gtk::ListView::new(Some(selection), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);

    // Page : filtre + actualiser, état, liste
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans toute la liste…").hexpand(true).build();
    let loc = gtk::Entry::builder().placeholder_text("Lieu…").width_request(140).build();
    loc.set_tooltip_text(Some("Filtrer par lieu de l'artiste (ex. « France », « Berlin »)"));
    let tag = gtk::Entry::builder().placeholder_text("Tag…").width_request(120).build();
    tag.set_tooltip_text(Some("Filtrer par tag de l'album (ex. « ambient », « jazz »). Les tags sont lus sur la page de chaque album : c'est long la première fois."));
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Resynchroniser toute la liste avec Bandcamp"));
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&tag);
    top.append(&loc);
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
        view,
        search,
        loc,
        tag,
        refresh_btn,
        status,
        query,
        loc_query,
        tag_query,
        locs,
        syncing: Cell::new(false),
    });
    lv.search.connect_search_changed({
        let lv = lv.clone();
        move |s| {
            *lv.query.borrow_mut() = library::fold(s.text().trim());
            lv.filter.changed(gtk::FilterChange::Different);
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
            if lv.filtered.n_items() > 0 {
                lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
            update_status(&lv);
        }
    });
    lv
}
