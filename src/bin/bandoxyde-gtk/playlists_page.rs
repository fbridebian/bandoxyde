//! Onglet Playlists : les playlists locales (fichier JSON, sans connexion) et celles du compte Bandcamp (privées et publiques) dans une
//! même liste. Un sélecteur « Toutes | Locales | En ligne » choisit les sources affichées. Chaque playlist se déplie : pistes pour une
//! playlist du compte, entrées pour une playlist locale. Les actions propres aux playlists locales sont dans `local_playlists.rs`.

use crate::prelude::*;

/// Action qui lit les pistes d'une playlist dépliée (adresse de la playlist). Posée après coup par `wire_playlists`.
pub(crate) type TrackLoader = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;

/// Action qui télécharge les albums d'une playlist du compte (adresse de la playlist). Posée après coup par `wire_playlists`.
pub(crate) type PlaylistDownloader = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;

/// Page « Playlists » : playlists locales, puis playlists du compte connecté (privées + publiques). Une playlist se déplie pour
/// lister ses pistes (compte : lues sur sa page Bandcamp au premier dépliage) ou ses entrées (locale : déjà connues).
pub(crate) struct PlaylistView {
    pub(crate) root: adw::Clamp,
    /// Les playlists locales (les `n_local` premières lignes), puis celles du compte : voir `replace_local` et `replace_online`.
    pub(crate) store: gtk::gio::ListStore,
    pub(crate) filter: gtk::CustomFilter,
    pub(crate) filtered: gtk::FilterListModel,
    /// Arbre à deux niveaux au-dessus de `filtered` : les playlists, puis leurs pistes ou leurs entrées.
    pub(crate) tree: gtk::TreeListModel,
    pub(crate) view: gtk::ListView,
    pub(crate) search: gtk::SearchEntry,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) more_btn: gtk::Button,
    /// « Se connecter » : visible tant que l'on sait qu'aucun compte n'est connecté (voir `set_session`).
    pub(crate) login_btn: gtk::Button,
    /// Bouton « + » et son popover : nom de la nouvelle playlist locale.
    pub(crate) create_menu: gtk::MenuButton,
    pub(crate) new_entry: gtk::Entry,
    pub(crate) create_btn: gtk::Button,
    /// Boutons du sélecteur de sources : toutes, playlists locales seulement, playlists du compte seulement.
    pub(crate) all_btn: gtk::ToggleButton,
    pub(crate) local_btn: gtk::ToggleButton,
    pub(crate) online_btn: gtk::ToggleButton,
    pub(crate) status: gtk::Label,
    pub(crate) query: Rc<RefCell<String>>,
    pub(crate) next_cursor: Rc<RefCell<Option<String>>>,
    pub(crate) syncing: Cell<bool>,
    /// Nombre de playlists locales au début de `store`.
    n_local: Cell<u32>,
    /// Numéro de la dernière lecture des playlists locales demandée (voir `next_local_generation`).
    local_gen: Cell<u32>,
    /// Sources affichées (lues par le filtre, réglées par le sélecteur) : mémorisées dans la config (voir `sources_changed`).
    show_local: Rc<Cell<bool>>,
    show_online: Rc<Cell<bool>>,
    /// Vrai quand la vérification de session a conclu qu'aucun compte n'est connecté.
    logged_out: Cell<bool>,
    /// Lignes filles de chaque playlist du compte (clé : son adresse), créées au premier dépliage et gardées ensuite : replier puis
    /// déplier ne relit rien. Vidé quand la liste est rechargée ou le compte quitté (`forget_tracks`).
    children: PlChildren,
    /// Lignes filles de chaque playlist locale (clé : son nom), créées une fois par lecture du fichier (voir `replace_local`).
    local_children: PlChildren,
    /// Playlists du compte dont les pistes ont été demandées (une requête par playlist). Retirée en cas d'échec : on peut réessayer.
    pub(crate) requested: RefCell<HashSet<String>>,
    pub(crate) load_tracks: TrackLoader,
    pub(crate) download_playlist: PlaylistDownloader,
    /// Exécuteur des actions des playlists locales (renommer, supprimer, déplacer…), posé après coup par `wire_playlists`.
    pub(crate) local_hook: LocalActionHook,
}

/// Élément du store des playlists du compte : la playlist et son titre passé par `fold`, calculé une seule fois à l'insertion
/// (le filtre, appelé pour chaque playlist à chaque saisie, ne fait plus qu'une recherche de sous-chaînes).
/// Se déréférence en `PlaylistSummary`.
pub(crate) struct PlaylistRow {
    summary: PlaylistSummary,
    hay: String,
}

impl PlaylistRow {
    /// Résumé de playlist avec son texte de recherche normalisé.
    pub(crate) fn new(summary: PlaylistSummary) -> Self {
        let hay = library::fold(&summary.title);
        Self { summary, hay }
    }
}

impl std::ops::Deref for PlaylistRow {
    type Target = PlaylistSummary;
    fn deref(&self) -> &PlaylistSummary {
        &self.summary
    }
}

/// Élément du store des playlists locales : la playlist et son nom passé par `fold` (comme `PlaylistRow`).
/// Se déréférence en `local::LocalPlaylist`.
pub(crate) struct LocalRow {
    playlist: local::LocalPlaylist,
    hay: String,
}

impl LocalRow {
    /// Playlist locale avec son texte de recherche normalisé.
    pub(crate) fn new(playlist: local::LocalPlaylist) -> Self {
        let hay = library::fold(&playlist.name);
        Self { playlist, hay }
    }
}

impl std::ops::Deref for LocalRow {
    type Target = local::LocalPlaylist;
    fn deref(&self) -> &local::LocalPlaylist {
        &self.playlist
    }
}

/// Contenu d'une ligne de l'arbre : GTK appelle `create_func` pour *chaque* ligne (y compris les pistes, pour savoir si elles
/// ont des enfants), donc tous les niveaux portent le même type d'objet et on les distingue par ce `match`.
pub(crate) enum PlNode {
    /// Playlist du compte.
    Playlist(PlaylistRow),
    /// Playlist locale.
    Local(LocalRow),
    Track(Track),
    /// Entrée d'une playlist locale (album ou morceau) : le nom de sa playlist sert aux actions (monter, descendre, retirer).
    LocalEntry {
        playlist: String,
        entry: local::LocalEntry,
    },
    /// Ligne provisoire d'une playlist du compte dépliée : l'afficher à l'écran lance la lecture de ses pistes (voir `TrackLoader`).
    Loading(String),
    /// Lecture des pistes en échec (adresse de la playlist, message) : un clic réessaie.
    Failed {
        url: String,
        msg: String,
    },
}

/// Objet du store des playlists du compte pour `summary`.
fn playlist_object(summary: PlaylistSummary) -> glib::BoxedAnyObject {
    glib::BoxedAnyObject::new(PlNode::Playlist(PlaylistRow::new(summary)))
}

/// Objet du store des playlists locales pour `playlist`.
fn local_object(playlist: local::LocalPlaylist) -> glib::BoxedAnyObject {
    glib::BoxedAnyObject::new(PlNode::Local(LocalRow::new(playlist)))
}

/// Ce que lit un clic sur une ligne de l'arbre : une playlist du compte (son adresse) ou une playlist locale (son nom).
pub(crate) enum PlayTarget {
    Online(String),
    Local(String),
}

/// Playlist à lire pour une ligne de l'arbre : la sienne, ou celle dont la ligne est une piste ou une entrée.
pub(crate) fn play_target(row: &gtk::TreeListRow) -> Option<PlayTarget> {
    let owner = if row.depth() == 0 { row.clone() } else { row.parent()? };
    let obj = owner.item().and_downcast::<glib::BoxedAnyObject>()?;
    let node = obj.borrow::<PlNode>();
    match &*node {
        PlNode::Playlist(p) => Some(PlayTarget::Online(p.url.clone())),
        PlNode::Local(l) => Some(PlayTarget::Local(l.name.clone())),
        _ => None,
    }
}

/// Nom de la playlist locale d'une ligne de l'arbre (`None` pour toute autre ligne).
fn local_name_of(row: &gtk::TreeListRow) -> Option<String> {
    let obj = row.item().and_downcast::<glib::BoxedAnyObject>()?;
    let node = obj.borrow::<PlNode>();
    match &*node {
        PlNode::Local(l) => Some(l.name.clone()),
        _ => None,
    }
}

impl PlaylistView {
    /// Oublie les pistes lues (liste rechargée, compte quitté) : elles seront relues au prochain dépliage.
    pub(crate) fn forget_tracks(&self) {
        self.children.borrow_mut().clear();
        self.requested.borrow_mut().clear();
    }

    /// Remet la ligne « Chargement… » dans une playlist dont la lecture a échoué : l'afficher relance la requête.
    pub(crate) fn show_loading(&self, url: &str) {
        let store = self.children.borrow().get(url).cloned();
        if let Some(store) = store {
            store.splice(0, store.n_items(), &[glib::BoxedAnyObject::new(PlNode::Loading(url.to_string()))]);
        }
    }

    /// Range les pistes lues (ou l'erreur) dans les lignes de la playlist `url`. Sans effet si la liste a été rechargée entre-temps.
    pub(crate) fn fill_tracks(&self, url: &str, result: Result<Vec<Track>, String>) {
        let nodes: Vec<glib::BoxedAnyObject> = match result {
            Ok(tracks) => tracks.into_iter().map(|t| glib::BoxedAnyObject::new(PlNode::Track(t))).collect(),
            Err(msg) => {
                self.requested.borrow_mut().remove(url);
                vec![glib::BoxedAnyObject::new(PlNode::Failed { url: url.to_string(), msg })]
            }
        };
        let store = self.children.borrow().get(url).cloned();
        if let Some(store) = store {
            store.splice(0, store.n_items(), &nodes);
        }
    }

    /// Ouvre une nouvelle génération de lecture des playlists locales et renvoie son numéro : `Event::LocalPlaylists` le rapporte, et
    /// `is_current_local` écarte alors le résultat d'une lecture plus ancienne.
    pub(crate) fn next_local_generation(&self) -> u32 {
        let id = self.local_gen.get().wrapping_add(1);
        self.local_gen.set(id);
        id
    }

    /// Vrai si `generation` est celle de la dernière lecture demandée (sinon une lecture plus récente est en route).
    pub(crate) fn is_current_local(&self, generation: u32) -> bool {
        self.local_gen.get() == generation
    }

    /// Remplace les playlists locales par celles du fichier (relu après chaque modification). Les playlists que la personne avait
    /// dépliées le restent.
    pub(crate) fn replace_local(&self, playlists: Vec<local::LocalPlaylist>) {
        let open = self.open_local();
        self.local_children.borrow_mut().clear();
        let items: Vec<glib::BoxedAnyObject> = playlists.into_iter().map(local_object).collect();
        self.store.splice(0, self.n_local.get(), &items);
        self.n_local.set(items.len() as u32);
        self.reopen_local(&open);
        update_playlist_status(self);
    }

    /// Remplace les playlists du compte (liste rechargée).
    pub(crate) fn replace_online(&self, items: Vec<PlaylistSummary>) {
        self.forget_tracks();
        let items: Vec<glib::BoxedAnyObject> = items.into_iter().map(playlist_object).collect();
        let at = self.n_local.get();
        self.store.splice(at, self.store.n_items() - at, &items);
    }

    /// Ajoute une page de playlists du compte à la fin de la liste (« Charger plus »).
    pub(crate) fn append_online(&self, items: Vec<PlaylistSummary>) {
        let items: Vec<glib::BoxedAnyObject> = items.into_iter().map(playlist_object).collect();
        self.store.splice(self.store.n_items(), 0, &items);
    }

    /// Retire les playlists du compte (déconnexion, changement de compte) : les playlists locales restent.
    pub(crate) fn clear_online(&self) {
        self.replace_online(Vec::new());
    }

    /// Un compte vient d'être connecté (`true`) ou la session est absente (`false`) : bouton « Se connecter », actualisation, état.
    pub(crate) fn set_session(&self, connected: bool) {
        self.logged_out.set(!connected);
        self.login_btn.set_visible(!connected);
        self.refresh_btn.set_sensitive(connected);
        update_playlist_status(self);
    }

    /// Adresses des albums d'une playlist locale (pour les télécharger) ; `None` si elle n'existe plus.
    pub(crate) fn local_albums(&self, name: &str) -> Option<Vec<String>> {
        for i in 0..self.n_local.get() {
            let Some(obj) = self.store.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
            let node = obj.borrow::<PlNode>();
            if let PlNode::Local(l) = &*node {
                if l.name == name {
                    return Some(local::album_urls(&l.entries));
                }
            }
        }
        None
    }

    /// Vrai si les playlists locales sont affichées.
    pub(crate) fn shows_local(&self) -> bool {
        self.show_local.get()
    }

    /// Les sources affichées ont changé : refiltre, met l'état à jour et mémorise le choix dans la config.
    fn sources_changed(&self) {
        self.filter.changed(gtk::FilterChange::Different);
        if self.filtered.n_items() > 0 {
            self.view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
        update_playlist_status(self);
        let sources = bandoxyde::config::PlaylistSources::from_shown(self.show_local.get(), self.show_online.get());
        spawn_save(move || bandoxyde::config::set_playlist_sources(sources));
    }

    /// Noms des playlists locales actuellement dépliées.
    fn open_local(&self) -> HashSet<String> {
        let mut open = HashSet::new();
        for i in 0..self.tree.n_items() {
            let Some(row) = self.tree.row(i) else { continue };
            if row.depth() == 0 && row.is_expanded() {
                open.extend(local_name_of(&row));
            }
        }
        open
    }

    /// Déplie les playlists locales dont le nom est dans `open` (après une reconstruction, qui les avait toutes repliées).
    fn reopen_local(&self, open: &HashSet<String>) {
        if open.is_empty() {
            return;
        }
        // Déplier une ligne insère ses lignes filles juste après elle : `n_items` est relu à chaque tour.
        let mut i = 0;
        while i < self.tree.n_items() {
            if let Some(row) = self.tree.row(i) {
                if row.depth() == 0 && local_name_of(&row).is_some_and(|name| open.contains(&name)) {
                    row.set_expanded(true);
                }
            }
            i += 1;
        }
    }
}

/// Met à jour la ligne d'état (« N playlists » ou « n sur N », plus « chargement… » pendant une synchro).
pub(crate) fn update_playlist_status(pv: &PlaylistView) {
    let local = pv.n_local.get();
    let online = pv.store.n_items() - local;
    let (show_local, show_online) = (pv.show_local.get(), pv.show_online.get());
    let available = (if show_local { local } else { 0 }) + (if show_online { online } else { 0 });
    let shown = pv.filtered.n_items();
    let mut label = if pv.query.borrow().is_empty() { format!("{available} playlist(s)") } else { format!("{shown} sur {available}") };
    if show_online && pv.logged_out.get() {
        label.push_str(" · connecte-toi pour voir celles de ton compte");
    }
    if pv.syncing.get() {
        label.push_str(" · chargement…");
    }
    pv.status.set_label(&label);
}

/// Enfants (pistes ou entrées) des playlists dépliées, par clé de playlist (adresse pour le compte, nom pour le local).
type PlChildren = Rc<RefCell<HashMap<String, gtk::gio::ListStore>>>;

/// Construit l'onglet Playlists : recherche, sélecteur de sources, création d'une playlist locale, liste dépliable.
/// `on_login` : bouton « Se connecter », visible quand aucun compte n'est connecté.
pub(crate) fn build_playlist_page(covers: Rc<CoverCache>, on_login: impl Fn() + 'static) -> Rc<PlaylistView> {
    let cfg = bandoxyde::config::load();
    let show_local = Rc::new(Cell::new(cfg.playlists_sources.shows_local()));
    let show_online = Rc::new(Cell::new(cfg.playlists_sources.shows_online()));
    let query = Rc::new(RefCell::new(String::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = build_filter(&query, &show_local, &show_online);
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let children: PlChildren = Rc::new(RefCell::new(HashMap::new()));
    let local_children: PlChildren = Rc::new(RefCell::new(HashMap::new()));
    let tree = build_tree_model(&filtered, &children, &local_children);
    let selection = gtk::NoSelection::new(Some(tree.clone()));
    let load_tracks: TrackLoader = Rc::new(RefCell::new(None));
    let download_playlist: PlaylistDownloader = Rc::new(RefCell::new(None));
    let local_hook: LocalActionHook = Rc::new(RefCell::new(None));

    let view = gtk::ListView::new(Some(selection), Some(build_node_factory(covers, load_tracks.clone())));
    view.set_single_click_activate(true);
    view.set_show_separators(true);
    // Les boutons d'une ligne déclenchent une action du groupe `playlists` avec l'adresse, le nom ou le couple (playlist, adresse)
    // pour paramètre (posés à chaque liaison de la ligne, voir `RowParts::show`) : les lignes sont recyclées, rien n'est capturé.
    view.insert_action_group("playlists", Some(&build_row_actions(&download_playlist, &local_hook)));

    let PlaylistControls {
        content,
        search,
        refresh_btn,
        more_btn,
        login_btn,
        create_menu,
        new_entry,
        create_btn,
        all_btn,
        local_btn,
        online_btn,
        status,
    } = build_controls(&view, &show_local, &show_online, on_login);

    let pv = Rc::new(PlaylistView {
        root: content,
        store,
        filter,
        filtered,
        tree,
        view,
        search,
        refresh_btn,
        more_btn,
        login_btn,
        create_menu,
        new_entry,
        create_btn,
        all_btn,
        local_btn,
        online_btn,
        status,
        query,
        next_cursor: Rc::new(RefCell::new(None)),
        syncing: Cell::new(false),
        n_local: Cell::new(0),
        local_gen: Cell::new(0),
        show_local,
        show_online,
        logged_out: Cell::new(false),
        children,
        local_children,
        requested: RefCell::new(HashSet::new()),
        load_tracks,
        download_playlist,
        local_hook,
    });
    pv.search.connect_search_changed(glib::clone!(
        #[strong]
        pv,
        move |s| {
            *pv.query.borrow_mut() = library::fold(s.text().trim());
            pv.filter.changed(gtk::FilterChange::Different);
            if pv.filtered.n_items() > 0 {
                pv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
            update_playlist_status(&pv);
        }
    ));
    connect_source_toggle(&pv, &pv.all_btn, (true, true));
    connect_source_toggle(&pv, &pv.local_btn, (true, false));
    connect_source_toggle(&pv, &pv.online_btn, (false, true));
    update_playlist_status(&pv);
    pv
}

/// Un bouton du sélecteur de sources : une fois actif, il fixe les sources affichées à `(locales, en ligne)`.
fn connect_source_toggle(pv: &Rc<PlaylistView>, button: &gtk::ToggleButton, sources: (bool, bool)) {
    let pv = pv.clone();
    button.connect_toggled(move |b| {
        if !b.is_active() {
            return; // le bouton qui perd l'activation : le nouveau actif s'en charge
        }
        pv.show_local.set(sources.0);
        pv.show_online.set(sources.1);
        pv.sources_changed();
    });
}

/// Groupe d'actions des boutons des lignes : `download` (playlist du compte, paramètre : son adresse), `local-*` (playlist locale,
/// paramètre : son nom) et `entry-*` (entrée d'une playlist locale, paramètre : (nom de la playlist, adresse de l'entrée)).
fn build_row_actions(download_playlist: &PlaylistDownloader, local_hook: &LocalActionHook) -> gtk::gio::SimpleActionGroup {
    let group = gtk::gio::SimpleActionGroup::new();
    let download = gtk::gio::SimpleAction::new("download", Some(glib::VariantTy::STRING));
    download.connect_activate(glib::clone!(
        #[strong]
        download_playlist,
        move |_, param| {
            let Some(url) = param.and_then(|p| p.get::<String>()) else { return };
            let hook = download_playlist.borrow().clone();
            if let Some(hook) = hook {
                hook(url);
            }
        }
    ));
    group.add_action(&download);
    add_local_action(&group, "local-download", local_hook, LocalAction::Download);
    add_local_action(&group, "local-rename", local_hook, LocalAction::Rename);
    add_local_action(&group, "local-delete", local_hook, LocalAction::Delete);
    add_local_action(&group, "local-up", local_hook, |name: String| LocalAction::MovePlaylist(name, local::MoveDir::Up));
    add_local_action(&group, "local-down", local_hook, |name: String| LocalAction::MovePlaylist(name, local::MoveDir::Down));
    add_local_action(&group, "entry-up", local_hook, |(playlist, url): (String, String)| LocalAction::MoveEntry {
        playlist,
        url,
        dir: local::MoveDir::Up,
    });
    add_local_action(&group, "entry-down", local_hook, |(playlist, url): (String, String)| LocalAction::MoveEntry {
        playlist,
        url,
        dir: local::MoveDir::Down,
    });
    add_local_action(&group, "entry-remove", local_hook, |(playlist, url): (String, String)| LocalAction::RemoveEntry { playlist, url });
    group
}

/// Ajoute à `group` l'action `name`, de paramètre de type `T` : l'activer appelle l'exécuteur `hook` avec `make(paramètre)`.
fn add_local_action<T: glib::variant::StaticVariantType + glib::variant::FromVariant + 'static>(
    group: &gtk::gio::SimpleActionGroup,
    name: &str,
    hook: &LocalActionHook,
    make: impl Fn(T) -> LocalAction + 'static,
) {
    let action = gtk::gio::SimpleAction::new(name, Some(&*T::static_variant_type()));
    action.connect_activate(glib::clone!(
        #[strong]
        hook,
        move |_, param| {
            let Some(value) = param.and_then(|p| p.get::<T>()) else { return };
            let exec = hook.borrow().clone();
            if let Some(exec) = exec {
                exec(make(value));
            }
        }
    ));
    group.add_action(&action);
}

/// Filtre : la recherche et les sources affichées ne portent que sur les playlists, les pistes et entrées suivent leur playlist.
fn build_filter(query: &Rc<RefCell<String>>, show_local: &Rc<Cell<bool>>, show_online: &Rc<Cell<bool>>) -> gtk::CustomFilter {
    let (query, show_local, show_online) = (query.clone(), show_local.clone(), show_online.clone());
    gtk::CustomFilter::new(move |obj| {
        let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
        let node = o.borrow::<PlNode>();
        match &*node {
            PlNode::Playlist(p) => show_online.get() && library::words_match(&p.hay, &query.borrow()),
            PlNode::Local(l) => show_local.get() && library::words_match(&l.hay, &query.borrow()),
            _ => true,
        }
    })
}

/// Arbre playlists → pistes ou entrées. Un dépliage crée (une fois) les lignes filles de la playlist : pour une playlist du compte,
/// d'abord « Chargement… », dont l'affichage lance la lecture de ses pistes ; pour une playlist locale, ses entrées. `create_func`
/// sert aussi à savoir si une ligne a des enfants : elle ne doit donc rien lancer elle-même.
fn build_tree_model(filtered: &gtk::FilterListModel, children: &PlChildren, local_children: &PlChildren) -> gtk::TreeListModel {
    let (children, local_children) = (children.clone(), local_children.clone());
    gtk::TreeListModel::new(filtered.clone(), false, false, move |obj| {
        let boxed = obj.downcast_ref::<glib::BoxedAnyObject>()?;
        match &*boxed.borrow::<PlNode>() {
            PlNode::Playlist(p) => {
                let mut map = children.borrow_mut();
                let store = map.entry(p.url.clone()).or_insert_with(|| {
                    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
                    store.append(&glib::BoxedAnyObject::new(PlNode::Loading(p.url.clone())));
                    store
                });
                Some(store.clone().upcast())
            }
            // Une playlist locale vide n'a rien à déplier.
            PlNode::Local(l) if !l.entries.is_empty() => {
                let mut map = local_children.borrow_mut();
                let store = map.entry(l.name.clone()).or_insert_with(|| {
                    let nodes: Vec<glib::BoxedAnyObject> = l
                        .entries
                        .iter()
                        .map(|e| glib::BoxedAnyObject::new(PlNode::LocalEntry { playlist: l.name.clone(), entry: e.clone() }))
                        .collect();
                    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
                    store.splice(0, 0, &nodes);
                    store
                });
                Some(store.clone().upcast())
            }
            _ => None, // une piste, une entrée ou une ligne provisoire n'a pas d'enfants
        }
    })
}

/// Ce que fait un bouton d'une ligne : (action du groupe `playlists`, paramètre, info-bulle). `None` : bouton masqué.
type RowButton<'a> = Option<(&'a str, glib::Variant, &'a str)>;

/// Widgets d'une ligne de l'arbre (créés par `build_row_widget`, retrouvés à chaque liaison par `from_expander`).
struct RowParts {
    img: gtk::Image,
    title: gtk::Label,
    sub: gtk::Label,
    play: gtk::Image,
    /// Télécharger les albums de la playlist (lignes de playlist seulement).
    dl: gtk::Button,
    /// Supprimer la playlist locale, ou retirer une entrée.
    trash: gtk::Button,
    /// Renommer la playlist locale.
    edit: gtk::Button,
    /// Monter la playlist locale, ou une entrée.
    up: gtk::Button,
    /// Descendre la playlist locale, ou une entrée.
    down: gtk::Button,
}

impl RowParts {
    /// Retrouve les widgets d'une ligne construite par `build_row_widget` (`None` si la structure ne correspond pas).
    fn from_expander(expander: &gtk::TreeExpander) -> Option<RowParts> {
        let row = expander.child().and_downcast::<gtk::Box>()?;
        let img = row.first_child().and_downcast::<gtk::Image>()?;
        let txt = img.next_sibling().and_downcast::<gtk::Box>()?;
        let play = txt.next_sibling().and_downcast::<gtk::Image>()?;
        let dl = play.next_sibling().and_downcast::<gtk::Button>()?;
        let trash = dl.next_sibling().and_downcast::<gtk::Button>()?;
        let edit = trash.next_sibling().and_downcast::<gtk::Button>()?;
        let up = edit.next_sibling().and_downcast::<gtk::Button>()?;
        let down = up.next_sibling().and_downcast::<gtk::Button>()?;
        let title = txt.first_child().and_downcast::<gtk::Label>()?;
        let sub = title.next_sibling().and_downcast::<gtk::Label>()?;
        Some(RowParts { img, title, sub, play, dl, trash, edit, up, down })
    }

    /// Règle les cinq boutons de la ligne : chacun reçoit son action, son paramètre et son info-bulle, ou est masqué.
    fn set_buttons(&self, dl: RowButton<'_>, trash: RowButton<'_>, edit: RowButton<'_>, up: RowButton<'_>, down: RowButton<'_>) {
        for (button, spec) in [(&self.dl, dl), (&self.trash, trash), (&self.edit, edit), (&self.up, up), (&self.down, down)] {
            match spec {
                Some((action, target, tooltip)) => {
                    button.set_action_name(Some(&format!("playlists.{action}")));
                    button.set_action_target_value(Some(&target));
                    button.set_tooltip_text(Some(tooltip));
                    button.set_visible(true);
                }
                None => button.set_visible(false),
            }
        }
    }

    /// Affiche `node` dans la ligne. Renvoie l'adresse de la playlist à lire si c'est la ligne provisoire « Chargement… ».
    fn show(&self, node: &PlNode, covers: &CoverCache) -> Option<String> {
        let RowParts { img, title, sub, play, .. } = self;
        match node {
            PlNode::Playlist(p) => {
                let vis = if p.is_private { "privée" } else { "publique" };
                title.set_label(&p.title);
                sub.set_label(&format!("{} piste(s) · {}", p.num_tracks, vis));
                img.set_pixel_size(48);
                play.set_visible(true);
                self.set_buttons(
                    Some(("download", p.url.to_variant(), "Télécharger les albums de cette playlist (mp3)")),
                    None,
                    None,
                    None,
                    None,
                );
                covers.show(img, p.art_url.as_deref());
                None
            }
            PlNode::Local(l) => {
                title.set_label(&l.name);
                sub.set_label(&format!("{} entrée(s) · locale", l.entries.len()));
                img.set_pixel_size(48);
                play.set_visible(true);
                let name = l.name.to_variant();
                self.set_buttons(
                    Some(("local-download", name.clone(), "Télécharger les albums de cette playlist (mp3)")),
                    Some(("local-delete", name.clone(), "Supprimer cette playlist")),
                    Some(("local-rename", name.clone(), "Renommer cette playlist")),
                    Some(("local-up", name.clone(), "Monter cette playlist")),
                    Some(("local-down", name, "Descendre cette playlist")),
                );
                covers.show(img, l.entries.iter().find_map(|e| e.art_url.as_deref()));
                None
            }
            PlNode::Track(t) => {
                title.set_label(&t.title);
                let duration = fmt_duration(t.duration_secs);
                sub.set_label(&if t.artist.is_empty() { duration } else { format!("{} · {duration}", t.artist) });
                img.set_pixel_size(40);
                play.set_visible(true);
                self.set_buttons(None, None, None, None, None);
                covers.show(img, t.art_url.as_deref());
                None
            }
            PlNode::LocalEntry { playlist, entry } => {
                title.set_label(&entry.title);
                sub.set_label(&format!("{} · {}", entry.artist, entry.kind.label()));
                img.set_pixel_size(40);
                play.set_visible(true);
                let target = (playlist.clone(), entry.url.clone()).to_variant();
                self.set_buttons(
                    None,
                    Some(("entry-remove", target.clone(), "Retirer de la playlist")),
                    None,
                    Some(("entry-up", target.clone(), "Monter cette entrée")),
                    Some(("entry-down", target, "Descendre cette entrée")),
                );
                covers.show(img, entry.art_url.as_deref());
                None
            }
            PlNode::Loading(url) => {
                title.set_label("Chargement des pistes…");
                sub.set_label("");
                img.set_pixel_size(40);
                play.set_visible(false);
                self.set_buttons(None, None, None, None, None);
                covers.show(img, None);
                Some(url.clone())
            }
            PlNode::Failed { msg, .. } => {
                title.set_label(&format!("Erreur : {msg}"));
                sub.set_label("Clique pour réessayer.");
                img.set_pixel_size(40);
                play.set_visible(false);
                self.set_buttons(None, None, None, None, None);
                covers.show(img, None);
                None
            }
        }
    }
}

/// Bouton plat à icône d'une ligne (l'action, le paramètre et l'info-bulle sont posés à chaque liaison : `RowParts::set_buttons`).
fn row_button(icon: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.set_valign(gtk::Align::Center);
    b
}

/// Widget vide d'une ligne : pochette, titre + sous-titre, icône de lecture, boutons ⤓ 🗑 ✏ ↑ ↓, dans un `TreeExpander`.
fn build_row_widget() -> gtk::TreeExpander {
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
    row.set_margin_start(4);
    row.set_margin_end(12);
    row.append(&img);
    row.append(&txt);
    row.append(&play);
    // Même ordre que `RowParts::from_expander`.
    for icon in ["folder-download-symbolic", "user-trash-symbolic", "document-edit-symbolic", "go-up-symbolic", "go-down-symbolic"] {
        row.append(&row_button(icon));
    }
    let expander = gtk::TreeExpander::new();
    expander.set_child(Some(&row));
    expander
}

/// Fabrique des lignes de l'arbre (playlists, pistes, entrées, « Chargement… », erreurs : voir `PlNode`).
fn build_node_factory(covers: Rc<CoverCache>, load_tracks: TrackLoader) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        item.set_child(Some(&build_row_widget()));
    });
    factory.connect_bind(glib::clone!(
        #[strong]
        covers,
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(tree_row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
            let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
            expander.set_list_row(Some(&tree_row));
            let Some(obj) = tree_row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(parts) = RowParts::from_expander(&expander) else { return };
            let to_load = parts.show(&obj.borrow::<PlNode>(), &covers);
            // « Chargement… » n'existe que sous une playlist du compte dépliée : son affichage déclenche la lecture des pistes.
            if let Some(url) = to_load {
                let load = load_tracks.borrow().clone();
                if let Some(load) = load {
                    load(url);
                }
            }
        }
    ));
    factory.connect_unbind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
        expander.set_list_row(None);
        if let Some(parts) = RowParts::from_expander(&expander) {
            covers.show(&parts.img, None);
        }
    });
    factory
}

/// Barre du haut (recherche, nouvelle playlist locale, « Charger plus », actualisation, connexion), sélecteur de sources et état de la
/// liste, puis la liste elle-même, dans une colonne centrée.
struct PlaylistControls {
    content: adw::Clamp,
    search: gtk::SearchEntry,
    refresh_btn: gtk::Button,
    more_btn: gtk::Button,
    login_btn: gtk::Button,
    create_menu: gtk::MenuButton,
    new_entry: gtk::Entry,
    create_btn: gtk::Button,
    all_btn: gtk::ToggleButton,
    local_btn: gtk::ToggleButton,
    online_btn: gtk::ToggleButton,
    status: gtk::Label,
}

/// Bouton « + » : popover avec le nom de la nouvelle playlist locale. Renvoie le bouton, le champ et le bouton « Créer ».
fn build_create_menu() -> (gtk::MenuButton, gtk::Entry, gtk::Button) {
    let new_entry = gtk::Entry::builder().placeholder_text("Nom de la nouvelle playlist locale…").width_request(260).build();
    let create_btn = gtk::Button::with_label("Créer");
    create_btn.add_css_class("suggested-action");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.set_margin_top(12);
    row.set_margin_bottom(12);
    row.set_margin_start(12);
    row.set_margin_end(12);
    row.append(&new_entry);
    row.append(&create_btn);
    let pop = gtk::Popover::builder().child(&row).build();
    let menu = gtk::MenuButton::builder().icon_name("list-add-symbolic").popover(&pop).build();
    menu.add_css_class("flat");
    menu.set_tooltip_text(Some("Créer une playlist locale"));
    // Le champ prend le focus à l'ouverture : on tape tout de suite le nom.
    pop.connect_show(glib::clone!(
        #[strong]
        new_entry,
        move |_| {
            new_entry.grab_focus();
        }
    ));
    (menu, new_entry, create_btn)
}

/// Sélecteur des sources affichées : trois boutons liés, un seul actif (Toutes, Locales, En ligne), réglés d'après `show_local` et
/// `show_online`. `PlaylistView` câble leurs signaux.
fn build_source_toggle(
    show_local: &Cell<bool>,
    show_online: &Cell<bool>,
) -> (gtk::Box, gtk::ToggleButton, gtk::ToggleButton, gtk::ToggleButton) {
    let all_btn = gtk::ToggleButton::with_label("Toutes");
    let local_btn = gtk::ToggleButton::with_label("Locales");
    let online_btn = gtk::ToggleButton::with_label("En ligne");
    local_btn.set_group(Some(&all_btn));
    online_btn.set_group(Some(&all_btn));
    all_btn.set_tooltip_text(Some("Afficher les playlists locales et celles du compte"));
    local_btn.set_tooltip_text(Some("Afficher seulement les playlists locales"));
    online_btn.set_tooltip_text(Some("Afficher seulement les playlists du compte (en ligne)"));
    match (show_local.get(), show_online.get()) {
        (true, false) => local_btn.set_active(true),
        (false, true) => online_btn.set_active(true),
        _ => all_btn.set_active(true),
    }
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("linked");
    bar.append(&all_btn);
    bar.append(&local_btn);
    bar.append(&online_btn);
    (bar, all_btn, local_btn, online_btn)
}

/// Construit la page : barre du haut, état et liste (voir `PlaylistControls`).
fn build_controls(
    view: &gtk::ListView,
    show_local: &Cell<bool>,
    show_online: &Cell<bool>,
    on_login: impl Fn() + 'static,
) -> PlaylistControls {
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans les playlists…").hexpand(true).build();
    let (create_menu, new_entry, create_btn) = build_create_menu();
    let (sources_bar, all_btn, local_btn, online_btn) = build_source_toggle(show_local, show_online);
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Recharger la liste des playlists du compte depuis Bandcamp"));
    refresh_btn.set_sensitive(false); // actif une fois connecté : `PlaylistView::set_session`
    let more_btn = gtk::Button::with_label("Charger plus");
    more_btn.add_css_class("flat");
    more_btn.set_visible(false);
    let login_btn = gtk::Button::with_label("Se connecter");
    login_btn.add_css_class("flat");
    login_btn.set_tooltip_text(Some("Se connecter à Bandcamp pour afficher les playlists de ton compte (privées et publiques)"));
    login_btn.set_visible(false); // affiché par `PlaylistView::set_session(false)`
    login_btn.connect_clicked(move |_| on_login());
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&login_btn);
    top.append(&more_btn);
    top.append(&create_menu);
    top.append(&refresh_btn);
    let status = gtk::Label::builder().xalign(1.0).hexpand(true).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let filter_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    filter_row.append(&sources_bar);
    filter_row.append(&status);
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(view).build();
    scrolled.add_css_class("card");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&filter_row);
    col.append(&scrolled);
    let content =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();
    PlaylistControls {
        content,
        search,
        refresh_btn,
        more_btn,
        login_btn,
        create_menu,
        new_entry,
        create_btn,
        all_btn,
        local_btn,
        online_btn,
        status,
    }
}
