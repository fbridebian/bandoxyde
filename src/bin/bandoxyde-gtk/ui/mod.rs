//! Interface : widgets et états partagés (`Ui`), construits une seule fois.

mod header;
mod player_bar;
mod queue_page;

use crate::prelude::*;
pub(crate) use header::HeaderMenu;
use header::{build_header, HeaderParts};
pub(crate) use player_bar::PlayerBar;
use player_bar::{build_player_bar, PlayerBarParts};
pub(crate) use queue_page::QueueView;
use queue_page::{build_queue_page, QueuePage};
use std::sync::atomic::AtomicBool;

/// Les six pages d'onglet (hors « Lecteur », voir `QueueView`) et la pile qui les contient (`Ui::pages`).
#[derive(Clone)]
pub(crate) struct PageViews {
    pub(crate) col_view: Rc<ListView>,
    pub(crate) wish_view: Rc<ListView>,
    pub(crate) pl_view: Rc<PlaylistView>,
    pub(crate) offline_view: Rc<OfflineView>,
    pub(crate) explorer_view: Rc<ExplorerView>,
    pub(crate) feed_view: Rc<FeedView>,
    pub(crate) view_stack: adw::ViewStack,
}

/// Ce que l'interface sait de la lecture en cours (`Ui::playback`) : position, état, et l'album ou la playlist que montre l'en-tête.
#[derive(Clone)]
pub(crate) struct PlaybackState {
    pub(crate) cur_pos: Rc<Cell<f64>>,
    pub(crate) playing: Rc<Cell<bool>>,
    /// Vrai pendant que la personne fait glisser la barre de progression.
    pub(crate) seeking: Rc<Cell<bool>>,
    pub(crate) album_art: Rc<RefCell<Option<String>>>,
    /// URL de la page dont l'en-tête affiche actuellement les infos (album ou playlist).
    pub(crate) header_url: Rc<RefCell<String>>,
    /// Page album/morceau actuellement chargée (vide si playlist) : cible du « + » de l'en-tête.
    pub(crate) current_page_url: Rc<RefCell<String>>,
}

/// États propres à l'onglet Explorer qui ne sont pas dans `ExplorerView` (`Ui::explorer`).
#[derive(Clone)]
pub(crate) struct ExplorerState {
    /// Prochaine page non lue de la découverte de l'Explorer (peut dépasser la page demandée quand des filtres ont forcé le balayage de
    /// plusieurs pages).
    pub(crate) discover_next_page: Rc<Cell<u32>>,
    pub(crate) search_gen: Rc<Cell<u32>>,
    /// Garde-fou « vue artiste » : une recherche avec le même nom que l'artiste affiché est ignorée.
    pub(crate) artist_guard: Rc<RefCell<String>>,
}

/// Verrou et bandeau des téléchargements (`Ui::download`) : voir `downloads/`.
#[derive(Clone)]
pub(crate) struct DownloadState {
    /// Vrai tant qu'un téléchargement tourne (un seul à la fois).
    pub(crate) downloading: Rc<Cell<bool>>,
    /// Bandeau de progression du téléchargement en lot (visible = lot en cours) et demande d'annulation.
    pub(crate) batch_banner: adw::Banner,
    pub(crate) batch_stop: Arc<AtomicBool>,
}

/// Tout ce que partagent les fonctions de câblage et les gestionnaires d'événements, regroupé par page : `queue` (onglet Lecteur),
/// `pages` (les autres onglets et leur pile), `playback`, `explorer` et `download` (états), `bar` et `menu` (barre du bas, en-tête).
/// Un champ de groupe se prend par un motif imbriqué, qui garde le nom court :
/// `let Ui { queue: QueueView { list, .. }, ev_tx, .. } = ui.clone();`.
/// Cloner un `Ui` ne copie rien : ce ne sont que des références comptées vers les mêmes widgets.
#[derive(Clone)]
pub(crate) struct Ui {
    /// Menu de l'en-tête (compte, dossier de téléchargement, raccourcis, à propos) : voir `HeaderMenu`.
    pub(crate) menu: Rc<HeaderMenu>,
    /// Onglet « Lecteur » : en-tête de l'album, liste et contenu de la file : voir `QueueView`.
    pub(crate) queue: QueueView,
    /// Les autres onglets et la pile : voir `PageViews`.
    pub(crate) pages: PageViews,
    pub(crate) playback: PlaybackState,
    pub(crate) explorer: ExplorerState,
    pub(crate) download: DownloadState,
    /// Fine barre animée en haut du contenu pendant le chargement d'un album ou d'une playlist (voir `Ui::set_loading`).
    pub(crate) loading_bar: gtk::ProgressBar,
    pub(crate) toasts: adw::ToastOverlay,
    pub(crate) covers: Rc<CoverCache>,
    pub(crate) state: Rc<State>,
    /// Barre du bas : morceau en cours, progression, contrôles de lecture et volume : voir `PlayerBar`.
    pub(crate) bar: Rc<PlayerBar>,
    pub(crate) window: adw::ApplicationWindow,
    /// Vrai tant que la personne n'a pas changé d'onglet : le premier résultat de la vérification de session choisit alors
    /// l'onglet de départ (Collection si connecté, Explorer sinon). Voir `pick_start_tab` et `wire_start_tab`.
    pub(crate) start_tab_pending: Rc<Cell<bool>>,
    pub(crate) offline_prefetched: Rc<Cell<bool>>,
    pub(crate) tx: Sender<Cmd>,
    pub(crate) ev_tx: async_channel::Sender<Event>,
}

/// Fonction « Se connecter » passée à la page Playlists : son bouton est visible tant qu'aucun compte n'est connecté, les playlists locales
/// restant affichées. Collection, Souhaits et Flux n'en ont pas : leurs onglets sont masqués hors connexion (`set_account_tabs`).
fn login_requester(ev_tx: &async_channel::Sender<Event>) -> impl Fn() + 'static {
    let ev_tx = ev_tx.clone();
    move || {
        let _ = ev_tx.try_send(Event::ShowLogin);
    }
}

/// Fine barre de chargement (indéterminée, style `osd` : 3 px), superposée au haut du contenu pour ne rien décaler.
/// Masquée au départ ; l'animation ne tourne que tant qu'elle est affichée (un rappel d'image n'est appelé que pour un widget visible).
fn build_loading_bar() -> gtk::ProgressBar {
    let bar = gtk::ProgressBar::builder()
        .valign(gtk::Align::Start)
        .halign(gtk::Align::Fill)
        .visible(false)
        .can_target(false)
        .pulse_step(0.02)
        .build();
    bar.add_css_class("osd");
    bar.add_tick_callback(|bar, _| {
        bar.pulse();
        glib::ControlFlow::Continue
    });
    bar
}

/// Les onglets (hors « Lecteur »), la pile qui les contient et son sélecteur.
struct Pages {
    views: PageViews,
    switcher_box: gtk::Box,
    /// Libellés du sélecteur : masqués par le point de rupture de la fenêtre (voir `build_window`).
    tab_labels: Vec<gtk::Label>,
}

/// Onglets : Lecteur | Explorer | Flux | Collection | Souhaits | Playlists | Téléchargés (leurs pages, la pile et le sélecteur centré).
fn build_pages(
    player_page: &gtk::ScrolledWindow,
    search: gtk::SearchEntry,
    ev_tx: &async_channel::Sender<Event>,
    covers: &Rc<CoverCache>,
    cfg: &bandoxyde::config::Config,
) -> Pages {
    let locs = LocFilter::load(); // lieux d'artistes et tags (cache disque), partagés par Collection, Souhaits et Flux
    let col_view = build_list_page(ListKind::Collection, covers.clone(), locs.clone(), cfg);
    let wish_view = build_list_page(ListKind::Wishlist, covers.clone(), locs.clone(), cfg);
    let pl_view = build_playlist_page(covers.clone(), login_requester(ev_tx), cfg);
    let offline_view = build_offline_page(ev_tx, covers, cfg);
    let explorer_view = build_explorer_page(covers.clone(), search);
    let feed_view = build_feed_page(covers.clone(), locs.clone());
    let view_stack = adw::ViewStack::new();
    view_stack.add_titled_with_icon(player_page, Some(TAB_PLAYER), "Lecteur", "media-playback-start-symbolic");
    view_stack.add_titled_with_icon(&explorer_view.page, Some(TAB_EXPLORER), "Explorer", "system-search-symbolic");
    view_stack.add_titled_with_icon(&feed_view.root, Some(TAB_FEED), "Flux", feed_tab_icon());
    view_stack.add_titled_with_icon(&col_view.root, Some(TAB_COLLECTION), "Collection", collection_tab_icon());
    view_stack.add_titled_with_icon(&wish_view.root, Some(TAB_WISHLIST), "Souhaits", wish_icon(true));
    view_stack.add_titled_with_icon(&pl_view.root, Some(TAB_PLAYLISTS), "Playlists", playlists_tab_icon());
    view_stack.add_titled_with_icon(&offline_view.page, Some(TAB_OFFLINE), "Téléchargés", "folder-download-symbolic");
    // Flux, Collection et Souhaits exigent un compte : masqués tant que la session n'est pas validée (voir `set_account_tabs`).
    for child in [&feed_view.root, &col_view.root, &wish_view.root] {
        view_stack.page(child).set_visible(false);
    }
    let TabSwitcher { root: switcher, labels: tab_labels } = build_tab_switcher(&view_stack);
    let switcher_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    switcher_box.set_halign(gtk::Align::Center);
    switcher_box.set_margin_bottom(6);
    switcher_box.append(&switcher);
    let views = PageViews { col_view, wish_view, pl_view, offline_view, explorer_view, feed_view, view_stack };
    Pages { views, switcher_box, tab_labels }
}

/// Largeur minimale de la fenêtre. Avec un point de rupture, libadwaita ignore le minimum du contenu : sans `width-request`, la fenêtre
/// pourrait être réduite à presque rien (et il avertit). Valeur mesurée : l'en-tête (champ de recherche + boutons de fenêtre) et la
/// barre de lecture demandent environ 490 px ; à revoir si l'on élargit l'un ou l'autre.
const MIN_WINDOW_WIDTH: i32 = 500;
/// Hauteur minimale de la fenêtre (mesurée : en-tête, sélecteur d'onglets, une page et la barre de lecture demandent environ 350 px).
const MIN_WINDOW_HEIGHT: i32 = 360;

/// Fenêtre : en-tête, sélecteur d'onglets, bandeau de téléchargement en lot (renvoyé, car piloté plus tard), contenu et barre de lecture.
/// Sous `ICONS_ONLY_BELOW`, les libellés des onglets (`tab_labels`) sont masqués : il ne reste que les icônes. La taille minimale
/// (`MIN_WINDOW_WIDTH` × `MIN_WINDOW_HEIGHT`) est déclarée ici, car le point de rupture empêche libadwaita de la déduire du contenu.
fn build_window(
    app: &adw::Application,
    header: &adw::HeaderBar,
    switcher_box: &gtk::Box,
    tab_labels: &[gtk::Label],
    content: &adw::ToastOverlay,
    player_bar: &gtk::Box,
) -> (adw::ApplicationWindow, adw::Banner) {
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(header);
    toolbar.add_top_bar(switcher_box);
    let batch_banner = adw::Banner::builder().revealed(false).use_markup(false).button_label("Annuler").build();
    toolbar.add_top_bar(&batch_banner);
    toolbar.set_content(Some(content));
    toolbar.add_bottom_bar(player_bar);
    toolbar.set_bottom_bar_style(adw::ToolbarStyle::Raised);
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(APP_NAME)
        .default_width(820)
        .default_height(700)
        .width_request(MIN_WINDOW_WIDTH)
        .height_request(MIN_WINDOW_HEIGHT)
        .content(&toolbar)
        .build();
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        ICONS_ONLY_BELOW,
        adw::LengthUnit::Sp,
    ));
    let hide_labels: Vec<(&gtk::Label, &str, bool)> = tab_labels.iter().map(|l| (l, "visible", false)).collect();
    narrow.add_setters(&hide_labels);
    window.add_breakpoint(narrow);
    (window, batch_banner)
}

impl Ui {
    /// Chargement d'un album ou d'une playlist en cours (`true`, de la demande à l'arrivée des pistes ou de l'erreur) : fine barre
    /// animée en haut du contenu et curseur « occupé ». Point d'entrée unique pour tous les chemins (ligne cliquée, playlist, artiste…).
    pub(crate) fn set_loading(&self, loading: bool) {
        self.loading_bar.set_visible(loading);
        self.window.set_cursor_from_name(loading.then_some("progress"));
    }

    /// Construit la fenêtre et tous ses widgets (aucun câblage : voir `wiring`). Les widgets viennent des `build_*` ci-dessus ;
    /// les états partagés sont initialisés en place dans le littéral : n'ajoute pas de logique ici, ajoute une fonction.
    /// `cfg` : la configuration lue une seule fois au démarrage (`main`), transmise aux pages qui en dépendent.
    pub(crate) fn build(
        app: &adw::Application,
        cmd_tx: &Sender<Cmd>,
        ev_tx: &async_channel::Sender<Event>,
        covers: Rc<CoverCache>,
        cfg: &bandoxyde::config::Config,
    ) -> Ui {
        // Paramètres reçus par référence : on les possède avant la fermeture (`glib::clone!` clonerait la référence, voir `CLAUDE.md`).
        let (cmd_tx, ev_tx) = (cmd_tx.clone(), ev_tx.clone());
        let HeaderParts { bar: header, search, menu } = build_header();
        let QueuePage { page: player_page, view: queue } = build_queue_page();
        let Pages { views: pages, switcher_box, tab_labels } = build_pages(&player_page, search, &ev_tx, &covers, cfg);
        let toasts = adw::ToastOverlay::new();
        let loading_bar = build_loading_bar();
        let content = gtk::Overlay::new();
        content.set_child(Some(&pages.view_stack));
        content.add_overlay(&loading_bar);
        toasts.set_child(Some(&content));
        let PlayerBarParts { root: player_root, bar } = build_player_bar(&pages.view_stack);
        let (window, batch_banner) = build_window(app, &header, &switcher_box, &tab_labels, &toasts, &player_root);
        Ui {
            menu: Rc::new(menu),
            queue,
            pages,
            playback: PlaybackState {
                cur_pos: Rc::new(Cell::new(0.0)),
                playing: Rc::new(Cell::new(false)),
                seeking: Rc::new(Cell::new(false)),
                album_art: Rc::new(RefCell::new(None)),
                header_url: Rc::new(RefCell::new(String::new())),
                current_page_url: Rc::new(RefCell::new(String::new())),
            },
            explorer: ExplorerState {
                discover_next_page: Rc::new(Cell::new(0)),
                search_gen: Rc::new(Cell::new(0)),
                artist_guard: Rc::new(RefCell::new(String::new())),
            },
            download: DownloadState { downloading: Rc::new(Cell::new(false)), batch_banner, batch_stop: Arc::new(AtomicBool::new(false)) },
            loading_bar,
            toasts,
            covers,
            state: Rc::new(State::default()),
            bar: Rc::new(bar),
            window,
            start_tab_pending: Rc::new(Cell::new(true)),
            // Pré-téléchargement hors ligne déjà lancé cette session ?
            offline_prefetched: Rc::new(Cell::new(false)),
            tx: cmd_tx,
            ev_tx,
        }
    }
}
