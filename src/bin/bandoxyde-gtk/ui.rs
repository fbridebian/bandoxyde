//! Interface : widgets et états partagés (`Ui`), construits une seule fois.

use crate::prelude::*;
use std::sync::atomic::AtomicBool;

/// Tout ce que partagent les fonctions de câblage et les gestionnaires d'événements.
/// Cloner un `Ui` ne copie rien : ce ne sont que des références comptées vers les mêmes widgets.
#[derive(Clone)]
pub(crate) struct Ui {
    /// Menu de l'en-tête (compte, dossier de téléchargement, raccourcis, à propos) : voir `HeaderMenu`.
    pub(crate) menu: Rc<HeaderMenu>,
    pub(crate) list: gtk::ListBox,
    pub(crate) album_header: Rc<AlbumHeader>,
    pub(crate) queue_search: gtk::SearchEntry,
    /// À côté de la recherche de la file : l'enregistrer comme playlist locale, la vider (grisés tant qu'elle est vide).
    pub(crate) queue_save_btn: gtk::Button,
    pub(crate) queue_clear_btn: gtk::Button,
    /// Fine barre animée en haut du contenu pendant le chargement d'un album ou d'une playlist (voir `Ui::set_loading`).
    pub(crate) loading_bar: gtk::ProgressBar,
    pub(crate) toasts: adw::ToastOverlay,
    pub(crate) covers: Rc<CoverCache>,
    pub(crate) state: Rc<State>,
    pub(crate) col_view: Rc<ListView>,
    pub(crate) wish_view: Rc<ListView>,
    pub(crate) pl_view: Rc<PlaylistView>,
    pub(crate) offline_view: Rc<OfflineView>,
    pub(crate) explorer_view: Rc<ExplorerView>,
    pub(crate) feed_view: Rc<FeedView>,
    pub(crate) view_stack: adw::ViewStack,
    /// Barre du bas : morceau en cours, progression, contrôles de lecture et volume : voir `PlayerBar`.
    pub(crate) bar: Rc<PlayerBar>,
    pub(crate) window: adw::ApplicationWindow,
    pub(crate) tracks: Rc<RefCell<Vec<Track>>>,
    pub(crate) rows: Rc<RefCell<Vec<(adw::ActionRow, gtk::Label)>>>,
    pub(crate) cur_pos: Rc<Cell<f64>>,
    pub(crate) now_idx: Rc<Cell<usize>>,
    /// Vrai tant que la personne n'a pas changé d'onglet : le premier résultat de la vérification de session choisit alors
    /// l'onglet de départ (Collection si connecté, Explorer sinon). Voir `pick_start_tab` et `wire_start_tab`.
    pub(crate) start_tab_pending: Rc<Cell<bool>>,
    pub(crate) album_art: Rc<RefCell<Option<String>>>,
    pub(crate) header_url: Rc<RefCell<String>>,
    pub(crate) playing: Rc<Cell<bool>>,
    pub(crate) current_page_url: Rc<RefCell<String>>,
    pub(crate) artist_guard: Rc<RefCell<String>>,
    pub(crate) offline_prefetched: Rc<Cell<bool>>,
    /// Prochaine page non lue de la découverte de l'Explorer (peut dépasser la page demandée quand des filtres ont forcé le balayage de
    /// plusieurs pages).
    pub(crate) discover_next_page: Rc<Cell<u32>>,
    pub(crate) search_gen: Rc<Cell<u32>>,
    pub(crate) downloading: Rc<Cell<bool>>,
    /// Bandeau de progression du téléchargement en lot (visible = lot en cours) et demande d'annulation.
    pub(crate) batch_banner: adw::Banner,
    pub(crate) batch_stop: Arc<AtomicBool>,
    pub(crate) seeking: Rc<Cell<bool>>,
    pub(crate) tx: Sender<Cmd>,
    pub(crate) ev_tx: async_channel::Sender<Event>,
}

/// Entrées du menu de l'en-tête : le bouton en haut à gauche ouvre un popover qui les contient. Un seul champ dans `Ui` (`ui.menu`).
#[derive(Clone)]
pub(crate) struct HeaderMenu {
    /// Bouton de menu en haut à gauche : ouvre un popover avec `account_item` et `dir_item`.
    pub(crate) account_btn: gtk::MenuButton,
    /// Entrée du menu : connexion / déconnexion (même icône que l'ancien bouton de compte).
    pub(crate) account_item: gtk::Button,
    /// Libellé de `account_item` : « Se connecter » ou « Se déconnecter » selon l'état de la session.
    pub(crate) account_item_label: gtk::Label,
    /// Entrée du menu : choisir le dossier de téléchargement mp3.
    pub(crate) dir_item: gtk::Button,
    /// Ligne d'état en tête du menu : « Connecté en tant que … » (masquée hors connexion).
    pub(crate) account_status: gtk::Label,
    /// Entrées du menu : fenêtre des raccourcis clavier, « À propos ».
    pub(crate) shortcuts_item: gtk::Button,
    pub(crate) about_item: gtk::Button,
}

/// Entrée du menu de l'en-tête : bouton plat « icône + libellé ». Renvoie aussi le libellé, modifiable.
fn menu_item(icon: &str, text: &str) -> (gtk::Button, gtk::Label) {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.append(&gtk::Image::from_icon_name(icon));
    row.append(&label);
    let item = gtk::Button::new();
    item.add_css_class("flat");
    item.set_child(Some(&row));
    (item, label)
}

/// En-tête de la fenêtre : champ de recherche de l'Explorer et menu (compte, dossier de téléchargement, raccourcis, à propos).
struct HeaderParts {
    bar: adw::HeaderBar,
    /// Recherche globale Bandcamp : sa saisie affiche l'onglet Explorer (voir `wire_explorer_search`).
    search: gtk::SearchEntry,
    menu: HeaderMenu,
}

fn build_header() -> HeaderParts {
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher sur Bandcamp…").hexpand(true).width_request(320).build();
    let bar = adw::HeaderBar::new();
    bar.set_title_widget(Some(&search));
    let (account_item, account_item_label) = menu_item("avatar-default-symbolic", "Se connecter");
    let (dir_item, _) = menu_item("folder-open-symbolic", "Dossier de téléchargement");
    let (shortcuts_item, _) = menu_item("input-keyboard-symbolic", "Raccourcis clavier");
    let (about_item, _) = menu_item("help-about-symbolic", &format!("À propos de {APP_NAME}"));
    let account_status = gtk::Label::builder()
        .xalign(0.0)
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .margin_bottom(6)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .visible(false)
        .build();
    account_status.add_css_class("dim-label");
    account_status.add_css_class("caption");
    let menu_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    menu_box.append(&account_status);
    menu_box.append(&account_item);
    menu_box.append(&dir_item);
    menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    menu_box.append(&shortcuts_item);
    menu_box.append(&about_item);
    let menu_popover = gtk::Popover::new();
    menu_popover.set_child(Some(&menu_box));
    let account_btn = gtk::MenuButton::new();
    account_btn.set_icon_name("open-menu-symbolic");
    account_btn.add_css_class("flat");
    account_btn.set_tooltip_text(Some("Menu"));
    account_btn.set_popover(Some(&menu_popover));
    bar.pack_start(&account_btn);
    HeaderParts {
        bar,
        search,
        menu: HeaderMenu { account_btn, account_item, account_item_label, dir_item, account_status, shortcuts_item, about_item },
    }
}

/// Onglet « Lecteur » : en-tête de l'album, recherche dans la file (avec ses deux boutons) et liste des pistes.
struct QueuePage {
    page: gtk::ScrolledWindow,
    list: gtk::ListBox,
    album_header: AlbumHeader,
    queue_search: gtk::SearchEntry,
    save_btn: gtk::Button,
    clear_btn: gtk::Button,
}

fn build_queue_page() -> QueuePage {
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    // Affiché dès qu'aucune ligne n'est visible : file vide, mais aussi recherche dans la file sans résultat (voir `wire_queue_search`).
    // Il n'y a plus de champ d'URL : on lance un album depuis un autre onglet ou avec la recherche de l'en-tête.
    let placeholder =
        gtk::Label::new(Some("Aucune piste à afficher.\nLance un album depuis un autre onglet, ou cherche-le avec la barre du haut."));
    placeholder.add_css_class("dim-label");
    placeholder.set_wrap(true);
    placeholder.set_justify(gtk::Justification::Center);
    placeholder.set_margin_top(48);
    placeholder.set_margin_bottom(48);
    placeholder.set_margin_start(12);
    placeholder.set_margin_end(12);
    list.set_placeholder(Some(&placeholder));

    let album_header = build_album_header();
    let queue_search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans la file…").hexpand(true).build();
    // Icône « playlist » (celle de l'onglet Playlists) : « document-save » ressemblait trop au ⤓ de téléchargement.
    let save_btn = flat_icon_button(playlists_tab_icon(), "Enregistrer la file comme playlist locale");
    let clear_btn = flat_icon_button("edit-clear-all-symbolic", "Vider la file");
    // Sensibles tant que la file n'est pas vide : voir `sync_queue_buttons`.
    save_btn.set_sensitive(false);
    clear_btn.set_sensitive(false);
    let queue_tools = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    queue_tools.append(&queue_search);
    queue_tools.append(&save_btn);
    queue_tools.append(&clear_btn);
    let page_col = gtk::Box::new(gtk::Orientation::Vertical, 16);
    page_col.append(&album_header.root);
    page_col.append(&queue_tools);
    page_col.append(&list);
    let clamp = page_clamp(&page_col);
    let page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();
    QueuePage { page, list, album_header, queue_search, save_btn, clear_btn }
}

/// Fonction « Se connecter » passée à la page Playlists : son bouton est visible tant qu'aucun compte n'est connecté, les playlists locales
/// restant affichées. Collection, Souhaits et Flux n'en ont pas : leurs onglets sont masqués hors connexion (`set_account_tabs`).
fn login_requester(ev_tx: &async_channel::Sender<Event>) -> impl Fn() + 'static {
    let ev_tx = ev_tx.clone();
    move || {
        let _ = ev_tx.try_send(Event::ShowLogin);
    }
}

/// Widgets de la barre du bas : progression, morceau en cours (un clic ouvre l'onglet « Lecteur »), contrôles de lecture et volume.
/// Un seul champ dans `Ui` (`ui.bar`).
#[derive(Clone)]
pub(crate) struct PlayerBar {
    pub(crate) elapsed: gtk::Label,
    pub(crate) total: gtk::Label,
    pub(crate) progress: gtk::Scale,
    pub(crate) now_title: gtk::Label,
    pub(crate) now_sub: gtk::Label,
    pub(crate) now_cover: gtk::Image,
    pub(crate) prev_btn: gtk::Button,
    pub(crate) play_btn: gtk::Button,
    pub(crate) next_btn: gtk::Button,
    pub(crate) shuffle_btn: gtk::ToggleButton,
    pub(crate) repeat_btn: gtk::ToggleButton,
    pub(crate) add_now_btn: gtk::Button,
    pub(crate) mute_btn: gtk::Button,
    pub(crate) volume: gtk::Scale,
}

/// Barre du bas telle que la construit `build_player_bar` : son conteneur et ses widgets.
struct PlayerBarParts {
    root: gtk::Box,
    bar: PlayerBar,
}

fn build_player_bar(view_stack: &adw::ViewStack) -> PlayerBarParts {
    let elapsed = time_label("0:00");
    let total = time_label("0:00");
    let progress = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 1.0);
    progress.set_draw_value(false);
    progress.set_hexpand(true);
    let progress_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    progress_row.append(&elapsed);
    progress_row.append(&progress);
    progress_row.append(&total);

    let now_title = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    now_title.add_css_class("heading");
    now_title.set_label("Aucune lecture");
    let now_sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    now_sub.add_css_class("dim-label");
    now_sub.add_css_class("caption");
    let now_cover = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    now_cover.set_pixel_size(40);
    let now_cover_frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    now_cover_frame.add_css_class("card");
    now_cover_frame.set_overflow(gtk::Overflow::Hidden);
    now_cover_frame.set_valign(gtk::Align::Center);
    now_cover_frame.append(&now_cover);
    let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
    labels.set_hexpand(true);
    labels.set_valign(gtk::Align::Center);
    labels.append(&now_title);
    labels.append(&now_sub);

    // Pochette + titre du morceau en cours : un clic ouvre l'onglet « Lecteur » (lecture en cours).
    let now_inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    now_inner.append(&now_cover_frame);
    now_inner.append(&labels);
    let now_btn = gtk::Button::new();
    now_btn.add_css_class("flat");
    now_btn.set_hexpand(true);
    now_btn.set_child(Some(&now_inner));
    now_btn.set_tooltip_text(Some("Afficher la lecture en cours"));
    now_btn.connect_clicked({
        let view_stack = view_stack.clone();
        move |_| view_stack.set_visible_child_name(TAB_PLAYER)
    });

    let prev_btn = icon_button("media-skip-backward-symbolic");
    let play_btn = icon_button("media-playback-start-symbolic");
    let next_btn = icon_button("media-skip-forward-symbolic");
    let shuffle_btn = gtk::ToggleButton::new();
    shuffle_btn.set_icon_name("media-playlist-shuffle-symbolic");
    shuffle_btn.add_css_class("flat");
    shuffle_btn.set_tooltip_text(Some("Lecture aléatoire (Ctrl+S)"));
    let repeat_btn = gtk::ToggleButton::new();
    repeat_btn.set_icon_name("media-playlist-repeat-symbolic");
    repeat_btn.add_css_class("flat");
    repeat_btn.set_tooltip_text(Some("Répéter : désactivé (Ctrl+R)"));
    let add_now_btn = icon_button("list-add-symbolic");
    add_now_btn.set_tooltip_text(Some("Ajouter le morceau en cours à une playlist locale"));
    let mute_btn = icon_button("audio-volume-high-symbolic");
    let volume = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.05);
    volume.set_value(1.0);
    volume.set_draw_value(false);
    volume.set_width_request(100);

    let controls_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    controls_row.append(&now_btn);
    controls_row.append(&prev_btn);
    controls_row.append(&play_btn);
    controls_row.append(&next_btn);
    controls_row.append(&shuffle_btn);
    controls_row.append(&repeat_btn);
    controls_row.append(&add_now_btn);
    controls_row.append(&mute_btn);
    controls_row.append(&volume);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
    root.set_margin_top(8);
    root.set_margin_bottom(8);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.append(&progress_row);
    root.append(&controls_row);
    PlayerBarParts {
        root,
        bar: PlayerBar {
            elapsed,
            total,
            progress,
            now_title,
            now_sub,
            now_cover,
            prev_btn,
            play_btn,
            next_btn,
            shuffle_btn,
            repeat_btn,
            add_now_btn,
            mute_btn,
            volume,
        },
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

/// Les sept onglets (page « Lecteur » comprise), la pile qui les contient et son sélecteur.
struct Pages {
    col_view: Rc<ListView>,
    wish_view: Rc<ListView>,
    pl_view: Rc<PlaylistView>,
    offline_view: Rc<OfflineView>,
    explorer_view: Rc<ExplorerView>,
    feed_view: Rc<FeedView>,
    view_stack: adw::ViewStack,
    switcher_box: gtk::Box,
    /// Libellés du sélecteur : masqués par le point de rupture de la fenêtre (voir `build_window`).
    tab_labels: Vec<gtk::Label>,
}

/// Onglets : Lecteur | Flux | Collection | Souhaits | Playlists | Téléchargés | Explorer (leurs pages, la pile et le sélecteur centré).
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
    view_stack.add_titled_with_icon(&feed_view.root, Some(TAB_FEED), "Flux", feed_tab_icon());
    view_stack.add_titled_with_icon(&col_view.root, Some(TAB_COLLECTION), "Collection", collection_tab_icon());
    view_stack.add_titled_with_icon(&wish_view.root, Some(TAB_WISHLIST), "Souhaits", wish_icon(true));
    view_stack.add_titled_with_icon(&pl_view.root, Some(TAB_PLAYLISTS), "Playlists", playlists_tab_icon());
    view_stack.add_titled_with_icon(&offline_view.page, Some(TAB_OFFLINE), "Téléchargés", "folder-download-symbolic");
    view_stack.add_titled_with_icon(&explorer_view.page, Some(TAB_EXPLORER), "Explorer", "system-search-symbolic");
    // Flux, Collection et Souhaits exigent un compte : masqués tant que la session n'est pas validée (voir `set_account_tabs`).
    for child in [&feed_view.root, &col_view.root, &wish_view.root] {
        view_stack.page(child).set_visible(false);
    }
    let TabSwitcher { root: switcher, labels: tab_labels } = build_tab_switcher(&view_stack);
    let switcher_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    switcher_box.set_halign(gtk::Align::Center);
    switcher_box.set_margin_bottom(6);
    switcher_box.append(&switcher);
    Pages { col_view, wish_view, pl_view, offline_view, explorer_view, feed_view, view_stack, switcher_box, tab_labels }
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
        let QueuePage { page: player_page, list, album_header, queue_search, save_btn: queue_save_btn, clear_btn: queue_clear_btn } =
            build_queue_page();
        let Pages { col_view, wish_view, pl_view, offline_view, explorer_view, feed_view, view_stack, switcher_box, tab_labels } =
            build_pages(&player_page, search, &ev_tx, &covers, cfg);
        let toasts = adw::ToastOverlay::new();
        let loading_bar = build_loading_bar();
        let content = gtk::Overlay::new();
        content.set_child(Some(&view_stack));
        content.add_overlay(&loading_bar);
        toasts.set_child(Some(&content));
        let PlayerBarParts { root: player_root, bar } = build_player_bar(&view_stack);
        let (window, batch_banner) = build_window(app, &header, &switcher_box, &tab_labels, &toasts, &player_root);
        Ui {
            menu: Rc::new(menu),
            list,
            album_header: Rc::new(album_header),
            queue_search,
            queue_save_btn,
            queue_clear_btn,
            loading_bar,
            toasts,
            covers,
            state: Rc::new(State::default()),
            col_view,
            wish_view,
            pl_view,
            offline_view,
            explorer_view,
            feed_view,
            view_stack,
            bar: Rc::new(bar),
            window,
            tracks: Rc::new(RefCell::new(vec![])),
            rows: Rc::new(RefCell::new(vec![])),
            cur_pos: Rc::new(Cell::new(0.0)),
            now_idx: Rc::new(Cell::new(0)),
            start_tab_pending: Rc::new(Cell::new(true)),
            album_art: Rc::new(RefCell::new(None)),
            // URL de la page dont l'en-tête affiche actuellement les infos (album ou playlist).
            header_url: Rc::new(RefCell::new(String::new())),
            playing: Rc::new(Cell::new(false)),
            // Page album/morceau actuellement chargée (vide si playlist) : cible du « + » de l'en-tête.
            current_page_url: Rc::new(RefCell::new(String::new())),
            // Garde-fou « vue artiste » : une recherche avec le même nom que l'artiste affiché est ignorée.
            artist_guard: Rc::new(RefCell::new(String::new())),
            // Pré-téléchargement hors ligne déjà lancé cette session ?
            offline_prefetched: Rc::new(Cell::new(false)),
            discover_next_page: Rc::new(Cell::new(0)),
            search_gen: Rc::new(Cell::new(0)),
            downloading: Rc::new(Cell::new(false)),
            batch_banner,
            batch_stop: Arc::new(AtomicBool::new(false)),
            seeking: Rc::new(Cell::new(false)),
            tx: cmd_tx,
            ev_tx,
        }
    }
}
