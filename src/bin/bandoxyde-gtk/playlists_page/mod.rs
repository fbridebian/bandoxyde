//! Onglet Playlists : les playlists locales (fichier JSON, sans connexion) et celles du compte Bandcamp (privées et publiques) dans une
//! même liste. Un sélecteur « Toutes | Locales | En ligne » choisit les sources affichées. Chaque playlist se déplie : pistes pour une
//! playlist du compte, entrées pour une playlist locale. Les actions propres aux playlists locales sont dans `local_playlists.rs`.
//!
//! Ce fichier porte le modèle : `PlaylistView` (l'état de la page et ses opérations), les éléments du store (`PlaylistRow`, `LocalRow`,
//! `PlNode`) et la mise à jour de l'état. Le reste est dans deux sous-modules :
//! - `page.rs` : construction de la page (`build_playlist_page`, ré-exportée ici), filtre, arbre dépliable, barre du haut, sélecteur de
//!   sources ;
//! - `rows.rs` : widgets d'une ligne (`RowParts`), fabrique des lignes et actions GIO des boutons d'une ligne.

use crate::prelude::*;

mod page;
mod rows;

pub(crate) use page::build_playlist_page;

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
/// Se déréférence en `offline_playlists::LocalPlaylist`.
pub(crate) struct LocalRow {
    playlist: offline_playlists::LocalPlaylist,
    hay: String,
}

impl LocalRow {
    /// Playlist locale avec son texte de recherche normalisé.
    pub(crate) fn new(playlist: offline_playlists::LocalPlaylist) -> Self {
        let hay = library::fold(&playlist.name);
        Self { playlist, hay }
    }
}

impl std::ops::Deref for LocalRow {
    type Target = offline_playlists::LocalPlaylist;
    fn deref(&self) -> &offline_playlists::LocalPlaylist {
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
        entry: offline_playlists::LocalEntry,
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
fn local_object(playlist: offline_playlists::LocalPlaylist) -> glib::BoxedAnyObject {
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
    pub(crate) fn replace_local(&self, playlists: Vec<offline_playlists::LocalPlaylist>) {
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
                    return Some(offline_playlists::album_urls(&l.entries));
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
