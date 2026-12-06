//! Onglet Playlists, construction de la page : modèle (filtre, arbre dépliable), barre du haut, sélecteur de sources, état et liste.

use super::rows::{build_node_factory, build_row_actions};
use super::{update_playlist_status, PlChildren, PlNode, PlaylistDownloader, PlaylistView, TrackLoader};
use crate::prelude::*;

/// Construit l'onglet Playlists : recherche, sélecteur de sources, création d'une playlist locale, liste dépliable.
/// `on_login` : bouton « Se connecter », visible quand aucun compte n'est connecté. `cfg` : la configuration lue une seule fois au
/// démarrage (`main`) ; la page ne lit pas `config.json` (fil GTK).
pub(crate) fn build_playlist_page(
    covers: Rc<CoverCache>,
    on_login: impl Fn() + 'static,
    cfg: &bandoxyde::config::Config,
) -> Rc<PlaylistView> {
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
            *pv.query.borrow_mut() = text::fold(s.text().trim());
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

/// Filtre : la recherche et les sources affichées ne portent que sur les playlists, les pistes et entrées suivent leur playlist.
fn build_filter(query: &Rc<RefCell<String>>, show_local: &Rc<Cell<bool>>, show_online: &Rc<Cell<bool>>) -> gtk::CustomFilter {
    // Paramètres reçus par référence : on les possède avant la fermeture (`glib::clone!` clonerait la référence, voir `CLAUDE.md`).
    let (query, show_local, show_online) = (query.clone(), show_local.clone(), show_online.clone());
    gtk::CustomFilter::new(move |obj| {
        let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
        let node = o.borrow::<PlNode>();
        match &*node {
            PlNode::Playlist(p) => show_online.get() && text::words_match(&p.hay, &query.borrow()),
            PlNode::Local(l) => show_local.get() && text::words_match(&l.hay, &query.borrow()),
            _ => true,
        }
    })
}

/// Arbre playlists → pistes ou entrées. Un dépliage crée (une fois) les lignes filles de la playlist : pour une playlist du compte,
/// d'abord « Chargement… », dont l'affichage lance la lecture de ses pistes ; pour une playlist locale, ses entrées. `create_func`
/// sert aussi à savoir si une ligne a des enfants : elle ne doit donc rien lancer elle-même.
fn build_tree_model(filtered: &gtk::FilterListModel, children: &PlChildren, local_children: &PlChildren) -> gtk::TreeListModel {
    // Paramètres reçus par référence : on les possède avant la fermeture (`glib::clone!` clonerait la référence, voir `CLAUDE.md`).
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
    let refresh_btn = flat_icon_button("view-refresh-symbolic", "Recharger la liste des playlists du compte depuis Bandcamp");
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
    let scrolled = list_frame(view);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&filter_row);
    col.append(&scrolled);
    let content = page_clamp(&col);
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
