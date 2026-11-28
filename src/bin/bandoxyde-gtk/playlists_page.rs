//! Onglet Playlists du compte Bandcamp (privées et publiques) : chaque playlist se déplie pour montrer ses pistes.

use crate::prelude::*;

/// Action qui lit les pistes d'une playlist dépliée (adresse de la playlist). Posée après coup par `wire_playlists`.
pub(crate) type TrackLoader = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;

/// Action qui télécharge les albums d'une playlist du compte (adresse de la playlist). Posée après coup par `wire_playlists`.
pub(crate) type PlaylistDownloader = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;

/// Page « Playlists » : playlists du compte connecté (privées + publiques), comme la collection. Une playlist se déplie
/// pour lister ses pistes, lues sur sa page Bandcamp au premier dépliage.
pub(crate) struct PlaylistView {
    pub(crate) root: gtk::Stack, // "login" | "content"
    pub(crate) store: gtk::gio::ListStore,
    pub(crate) filter: gtk::CustomFilter,
    pub(crate) filtered: gtk::FilterListModel,
    /// Arbre à deux niveaux au-dessus de `filtered` : les playlists, puis leurs pistes.
    pub(crate) tree: gtk::TreeListModel,
    pub(crate) view: gtk::ListView,
    pub(crate) search: gtk::SearchEntry,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) more_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    pub(crate) query: Rc<RefCell<String>>,
    pub(crate) next_cursor: Rc<RefCell<Option<String>>>,
    pub(crate) syncing: Cell<bool>,
    /// Lignes filles de chaque playlist (clé : son adresse), créées au premier dépliage et gardées ensuite : replier puis
    /// déplier ne relit rien. Vidé quand la liste est rechargée ou le compte quitté (`forget_tracks`).
    children: Rc<RefCell<HashMap<String, gtk::gio::ListStore>>>,
    /// Playlists dont les pistes ont été demandées (une requête par playlist). Retirée en cas d'échec : on peut réessayer.
    pub(crate) requested: RefCell<HashSet<String>>,
    pub(crate) load_tracks: TrackLoader,
    pub(crate) download_playlist: PlaylistDownloader,
}

/// Élément du store des playlists : la playlist et son titre passé par `fold`, calculé une seule fois à l'insertion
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

/// Contenu d'une ligne de l'arbre : GTK appelle `create_func` pour *chaque* ligne (y compris les pistes, pour savoir si elles
/// ont des enfants), donc tous les niveaux portent le même type d'objet et on les distingue par ce `match`.
pub(crate) enum PlNode {
    Playlist(PlaylistRow),
    Track(Track),
    /// Ligne provisoire d'une playlist dépliée : l'afficher à l'écran lance la lecture de ses pistes (voir `TrackLoader`).
    Loading(String),
    /// Lecture des pistes en échec (adresse de la playlist, message) : un clic réessaie.
    Failed {
        url: String,
        msg: String,
    },
}

/// Objet du store des playlists pour `summary`.
pub(crate) fn playlist_object(summary: PlaylistSummary) -> glib::BoxedAnyObject {
    glib::BoxedAnyObject::new(PlNode::Playlist(PlaylistRow::new(summary)))
}

/// Adresse de la playlist d'une ligne de l'arbre : la sienne, ou celle de la playlist dont la ligne est une piste.
pub(crate) fn playlist_url_of(row: &gtk::TreeListRow) -> Option<String> {
    let owner = if row.depth() == 0 { row.clone() } else { row.parent()? };
    let obj = owner.item().and_downcast::<glib::BoxedAnyObject>()?;
    let node = obj.borrow::<PlNode>();
    match &*node {
        PlNode::Playlist(p) => Some(p.url.clone()),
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
}

/// Met à jour la ligne d'état (« N playlists » ou « n sur N », plus « chargement… » pendant une synchro).
pub(crate) fn update_playlist_status(pv: &PlaylistView) {
    let total = pv.store.n_items();
    let shown = pv.filtered.n_items();
    let base = if pv.query.borrow().is_empty() { format!("{total} playlists") } else { format!("{shown} sur {total}") };
    pv.status.set_label(&if pv.syncing.get() { format!("{base} · chargement…") } else { base });
}

/// Enfants (pistes) des playlists dépliées, par adresse de playlist.
type PlChildren = Rc<RefCell<HashMap<String, gtk::gio::ListStore>>>;

/// Construit l'onglet Playlists : recherche, liste dépliable (pistes lues au premier dépliage) et page de connexion.
pub(crate) fn build_playlist_page(covers: Rc<CoverCache>, on_login: impl Fn() + 'static) -> Rc<PlaylistView> {
    let login_page = build_login_page(on_login);

    let query = Rc::new(RefCell::new(String::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = build_filter(&query);
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let children: PlChildren = Rc::new(RefCell::new(HashMap::new()));
    let tree = build_tree_model(&filtered, &children);
    let selection = gtk::NoSelection::new(Some(tree.clone()));
    let load_tracks: TrackLoader = Rc::new(RefCell::new(None));
    let download_playlist: PlaylistDownloader = Rc::new(RefCell::new(None));

    let view = gtk::ListView::new(Some(selection), Some(build_node_factory(covers, load_tracks.clone())));
    view.set_single_click_activate(true);
    view.set_show_separators(true);
    // Le bouton ⤓ d'une ligne de playlist déclenche `playlists.download` avec l'adresse de la playlist pour paramètre
    // (posée à chaque liaison de la ligne, voir `RowParts::show`) : les lignes sont recyclées, aucune adresse n'est capturée.
    let actions = gtk::gio::SimpleActionGroup::new();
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
    actions.add_action(&download);
    view.insert_action_group("playlists", Some(&actions));

    let PlaylistControls { content, search, refresh_btn, more_btn, status } = build_controls(&view);
    let root = gtk::Stack::new();
    root.add_named(&login_page, Some("login"));
    root.add_named(&content, Some("content"));
    root.set_visible_child_name("login");

    let pv = Rc::new(PlaylistView {
        root,
        store,
        filter,
        filtered,
        tree,
        view,
        search,
        refresh_btn,
        more_btn,
        status,
        query,
        next_cursor: Rc::new(RefCell::new(None)),
        syncing: Cell::new(false),
        children,
        requested: RefCell::new(HashSet::new()),
        load_tracks,
        download_playlist,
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
    pv
}

/// Page affichée tant que l'utilisateur n'est pas connecté.
fn build_login_page(on_login: impl Fn() + 'static) -> adw::StatusPage {
    let login_btn = gtk::Button::with_label("Se connecter");
    login_btn.add_css_class("suggested-action");
    login_btn.add_css_class("pill");
    login_btn.set_halign(gtk::Align::Center);
    login_btn.connect_clicked(move |_| on_login());
    adw::StatusPage::builder()
        .icon_name("avatar-default-symbolic")
        .title("Connexion requise")
        .description("Connecte-toi à Bandcamp pour afficher tes playlists (privées et publiques).")
        .child(&login_btn)
        .build()
}

/// Filtre de la recherche : ne porte que sur les playlists, les pistes suivent leur playlist.
fn build_filter(query: &Rc<RefCell<String>>) -> gtk::CustomFilter {
    let query = query.clone();
    gtk::CustomFilter::new(move |obj| {
        let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
        let node = o.borrow::<PlNode>();
        match &*node {
            PlNode::Playlist(p) => library::words_match(&p.hay, &query.borrow()),
            _ => true,
        }
    })
}

/// Arbre playlists → pistes. Un dépliage crée (une fois) les lignes filles de la playlist : d'abord « Chargement… »,
/// dont l'affichage lance la lecture de ses pistes. `create_func` sert aussi à savoir si une ligne a des enfants :
/// elle ne doit donc rien lancer elle-même.
fn build_tree_model(filtered: &gtk::FilterListModel, children: &PlChildren) -> gtk::TreeListModel {
    let children = children.clone();
    gtk::TreeListModel::new(filtered.clone(), false, false, move |obj| {
        let boxed = obj.downcast_ref::<glib::BoxedAnyObject>()?;
        let url = match &*boxed.borrow::<PlNode>() {
            PlNode::Playlist(p) => p.url.clone(),
            _ => return None, // une piste (ou une ligne provisoire) n'a pas d'enfants
        };
        let mut map = children.borrow_mut();
        let store = map.entry(url.clone()).or_insert_with(|| {
            let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
            store.append(&glib::BoxedAnyObject::new(PlNode::Loading(url)));
            store
        });
        Some(store.clone().upcast())
    })
}

/// Widgets d'une ligne de l'arbre (créés par `build_row_widget`, retrouvés à chaque liaison par `from_expander`).
struct RowParts {
    img: gtk::Image,
    title: gtk::Label,
    sub: gtk::Label,
    play: gtk::Image,
    /// Télécharger les albums de la playlist (visible sur les lignes de playlist seulement).
    dl: gtk::Button,
}

impl RowParts {
    /// Retrouve les widgets d'une ligne construite par `build_row_widget` (`None` si la structure ne correspond pas).
    fn from_expander(expander: &gtk::TreeExpander) -> Option<RowParts> {
        let row = expander.child().and_downcast::<gtk::Box>()?;
        let img = row.first_child().and_downcast::<gtk::Image>()?;
        let txt = img.next_sibling().and_downcast::<gtk::Box>()?;
        let play = txt.next_sibling().and_downcast::<gtk::Image>()?;
        let dl = play.next_sibling().and_downcast::<gtk::Button>()?;
        let title = txt.first_child().and_downcast::<gtk::Label>()?;
        let sub = title.next_sibling().and_downcast::<gtk::Label>()?;
        Some(RowParts { img, title, sub, play, dl })
    }

    /// Affiche `node` dans la ligne. Renvoie l'adresse de la playlist à lire si c'est la ligne provisoire « Chargement… ».
    fn show(&self, node: &PlNode, covers: &CoverCache) -> Option<String> {
        let RowParts { img, title, sub, play, dl } = self;
        match node {
            PlNode::Playlist(p) => {
                let vis = if p.is_private { "privée" } else { "publique" };
                title.set_label(&p.title);
                sub.set_label(&format!("{} piste(s) · {}", p.num_tracks, vis));
                img.set_pixel_size(48);
                play.set_visible(true);
                dl.set_visible(true);
                dl.set_action_target_value(Some(&p.url.to_variant()));
                covers.show(img, p.art_url.as_deref());
                None
            }
            PlNode::Track(t) => {
                title.set_label(&t.title);
                let duration = fmt_duration(t.duration_secs);
                sub.set_label(&if t.artist.is_empty() { duration } else { format!("{} · {duration}", t.artist) });
                img.set_pixel_size(40);
                play.set_visible(true);
                dl.set_visible(false);
                covers.show(img, t.art_url.as_deref());
                None
            }
            PlNode::Loading(url) => {
                title.set_label("Chargement des pistes…");
                sub.set_label("");
                img.set_pixel_size(40);
                play.set_visible(false);
                dl.set_visible(false);
                covers.show(img, None);
                Some(url.clone())
            }
            PlNode::Failed { msg, .. } => {
                title.set_label(&format!("Erreur : {msg}"));
                sub.set_label("Clique pour réessayer.");
                img.set_pixel_size(40);
                play.set_visible(false);
                dl.set_visible(false);
                covers.show(img, None);
                None
            }
        }
    }
}

/// Widget vide d'une ligne : pochette, titre + sous-titre, icône de lecture, bouton ⤓, dans un `TreeExpander`.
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
    let dl = gtk::Button::from_icon_name("folder-download-symbolic");
    dl.add_css_class("flat");
    dl.set_valign(gtk::Align::Center);
    dl.set_tooltip_text(Some("Télécharger les albums de cette playlist (mp3)"));
    dl.set_action_name(Some("playlists.download"));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(6);
    row.set_margin_bottom(6);
    row.set_margin_start(4);
    row.set_margin_end(12);
    row.append(&img);
    row.append(&txt);
    row.append(&play);
    row.append(&dl);
    let expander = gtk::TreeExpander::new();
    expander.set_child(Some(&row));
    expander
}

/// Fabrique des lignes de l'arbre (playlists, pistes, « Chargement… », erreurs : voir `PlNode`).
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
            // La ligne « Chargement… » n'existe que sous une playlist dépliée : son affichage déclenche la lecture des pistes.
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

/// Barre du haut (recherche, « Charger plus », actualisation), état de la liste et liste elle-même, dans une colonne centrée.
struct PlaylistControls {
    content: adw::Clamp,
    search: gtk::SearchEntry,
    refresh_btn: gtk::Button,
    more_btn: gtk::Button,
    status: gtk::Label,
}

fn build_controls(view: &gtk::ListView) -> PlaylistControls {
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans les playlists…").hexpand(true).build();
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Recharger la liste des playlists depuis Bandcamp"));
    let more_btn = gtk::Button::with_label("Charger plus");
    more_btn.add_css_class("flat");
    more_btn.set_visible(false);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&more_btn);
    top.append(&refresh_btn);
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(view).build();
    scrolled.add_css_class("card");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&status);
    col.append(&scrolled);
    let content =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();
    PlaylistControls { content, search, refresh_btn, more_btn, status }
}
