//! `ListView` (une liste distante : collection ou souhaits), son statut et la construction de la page.

use super::filters::{apply_filter, build_filter, build_filter_button};
use super::rows::build_row_factory;
use super::tree::{make_tree, schedule_regroup};
use super::workers::{location_progress, tag_progress};
use crate::prelude::*;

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
    pub(super) groups: gtk::gio::ListStore,
    pub(super) tree: RefCell<gtk::TreeListModel>,
    /// L'arbre courant a été déplié d'office (filtre actif) : son état n'est pas celui de l'utilisateur.
    pub(super) tree_autoexpanded: Cell<bool>,
    /// Artistes (clé `fold`) ouverts par l'utilisateur hors filtre.
    pub(super) open: RefCell<HashSet<String>>,
    /// Empreinte de la liste filtrée au dernier regroupement.
    pub(super) last_sig: Cell<u64>,
    pub(super) regroup_pending: Cell<bool>,
    /// Artistes classés de A à Z (sinon par dernier ajout).
    pub(super) sort_az: Cell<bool>,
    /// Le prochain regroupement remonte la liste en haut (changement d'ordre).
    pub(super) scroll_reset: Cell<bool>,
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

/// Met à jour la ligne d'état de la liste (éléments affichés sur le total, artistes, filtres actifs).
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

/// Page « connexion requise » (affichée tant que le compte n'est pas connecté) ; `description` dit ce que la connexion donne.
/// Partagée avec l'onglet Flux (`feed_page.rs`).
pub(crate) fn build_login_page(description: &str, on_login: impl Fn() + 'static) -> adw::StatusPage {
    let login_btn = gtk::Button::with_label("Se connecter");
    login_btn.add_css_class("suggested-action");
    login_btn.add_css_class("pill");
    login_btn.set_halign(gtk::Align::Center);
    login_btn.connect_clicked(move |_| on_login());
    adw::StatusPage::builder()
        .icon_name("avatar-default-symbolic")
        .title("Connexion requise")
        .description(description)
        .child(&login_btn)
        .build()
}

/// Construit la page d'une liste (Collection ou Souhaits selon `kind`) : barre, filtres, liste virtualisée et page de connexion
/// (`on_login` est appelé par son bouton).
pub(crate) fn build_list_page(kind: ListKind, covers: Rc<CoverCache>, locs: Rc<LocFilter>, on_login: impl Fn() + 'static) -> Rc<ListView> {
    let login_page = build_login_page("Connecte-toi à Bandcamp pour afficher ta collection et ta liste de souhaits.", on_login);

    // Modèle : store → filtre (recherche sur TOUS les éléments) → sélection → vue
    let query = Rc::new(RefCell::new(String::new()));
    let loc_query = Rc::new(RefCell::new(String::new()));
    let tag_query = Rc::new(RefCell::new(String::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = build_filter(&query, &loc_query, &tag_query, &locs);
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

    let factory = build_row_factory(&covers, &play_artist, &row_menu);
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
    let filter_box = build_filter_button(&tag, &loc, Some(&sort_dd));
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
    connect_signals(&lv, &sort_dd);
    lv
}

/// Branche les signaux de la page : ordre des artistes, regroupement après chaque changement de la liste filtrée,
/// recherche, filtres Lieu et Tag.
fn connect_signals(lv: &Rc<ListView>, sort_dd: &gtk::DropDown) {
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
            spawn_save(move || bandoxyde::config::set_sort_az(wishlist, az));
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
            *lv.query.borrow_mut() = text::fold(s.text().trim());
            apply_filter(&lv);
        }
    });
    // Filtre par lieu : même principe, mais la requête est mise à jour tout de suite et le refiltrage attend la fin de la
    // frappe (la lecture des lieux manquants est lancée, avec le même anti-rebond, par `wire_lists`).
    let debounce = Debounce::default();
    lv.loc.connect_changed(glib::clone!(
        #[strong]
        lv,
        move |e| {
            *lv.loc_query.borrow_mut() = text::fold(e.text().trim());
            let lv = lv.clone();
            debounce.call(FILTER_DEBOUNCE, move || apply_filter(&lv));
        }
    ));
    // Filtre par tag : même principe (la lecture des tags manquants est lancée par `wire_lists`).
    let debounce = Debounce::default();
    lv.tag.connect_changed(glib::clone!(
        #[strong]
        lv,
        move |e| {
            *lv.tag_query.borrow_mut() = text::fold(e.text().trim());
            let lv = lv.clone();
            debounce.call(FILTER_DEBOUNCE, move || apply_filter(&lv));
        }
    ));
}
