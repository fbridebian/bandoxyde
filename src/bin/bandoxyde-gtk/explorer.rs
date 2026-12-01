//! Onglet Explorer : recherche globale, découverte par tag/lieu/période, albums d'un artiste.

use crate::prelude::*;

/// Genre d'une ligne de l'Explorer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum XKind {
    Album,
    Track,
    /// Un clic sur un artiste relance une recherche (ses sorties), au lieu de charger une page.
    Artist,
}

impl XKind {
    /// Genre d'un résultat de recherche (`discover::SearchHit::kind`). Tout genre inconnu se comporte comme un album,
    /// comme `discover::parse_search` qui prend 'a' à défaut de type.
    pub(crate) fn from_hit(kind: char) -> XKind {
        match kind {
            't' => XKind::Track,
            'b' => XKind::Artist,
            _ => XKind::Album,
        }
    }

    /// Valeur du paramètre `filter` de `discover::search` pour ne demander que ce genre au serveur.
    pub(crate) fn search_filter(self) -> &'static str {
        match self {
            XKind::Album => "a",
            XKind::Track => "t",
            XKind::Artist => "b",
        }
    }
}

/// Ligne affichée dans l'onglet Explorer (résultat de recherche ou item discover).
#[derive(Clone)]
pub(crate) struct XRow {
    pub(crate) title: String,
    pub(crate) sub: String,
    pub(crate) url: String,
    pub(crate) art: Option<String>,
    pub(crate) kind: XKind,
}

/// Action du bouton ▶ d'une ligne : (genre, adresse, titre). Posée après coup par `wire_explorer`.
pub(crate) type PlayRow = Rc<RefCell<Option<Rc<dyn Fn(XKind, String, String)>>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum XMode {
    Search,
    Discover,
}

/// Quand des filtres lieu/période sont actifs (côté client, le serveur ignore `l=`),
/// on balaie jusqu'à ce nombre de pages pour obtenir des résultats significatifs.
pub(crate) const MAX_AUTO_PAGES: u32 = 5;

/// ... ou jusqu'à ce nombre de lignes retenues par les filtres (le balayage s'arrête au premier des deux seuils).
pub(crate) const MAX_AUTO_ROWS: usize = 45;

/// Ligne Explorer à partir d'un item discover.
pub(crate) fn xrow_from_discover(it: &discover::DiscoverItem) -> XRow {
    let mut sub = it.artist.clone();
    for e in [&it.genre, &it.location].into_iter().flatten() {
        if !sub.is_empty() {
            sub.push_str(" · ");
        }
        sub.push_str(e);
    }
    if let Some(r) = &it.released {
        if !sub.is_empty() {
            sub.push_str(" · ");
        }
        sub.push_str(&r.french());
    }
    XRow {
        title: it.title.clone(),
        sub,
        url: it.url.clone(),
        art: it.art_url.clone(),
        kind: if it.url.contains("/track/") { XKind::Track } else { XKind::Album },
    }
}

/// Onglet « Explorer » : recherche globale Bandcamp + discover (tri/tag/lieu/période).
pub(crate) struct ExplorerView {
    pub(crate) page: gtk::ScrolledWindow,
    pub(crate) search: gtk::SearchEntry,
    pub(crate) filters: gtk::Box,
    pub(crate) sort: gtk::DropDown,
    pub(crate) time: gtk::DropDown,
    pub(crate) tag: gtk::Entry,
    pub(crate) loc: gtk::Entry,
    /// Suggestions de lieux sous le champ « Lieu » (recherche `geoname_search`) et leur liste courante.
    pub(crate) loc_pop: gtk::Popover,
    pub(crate) loc_list: gtk::ListBox,
    pub(crate) loc_places: Rc<RefCell<Vec<discover::Place>>>,
    /// Lieu choisi dans les suggestions (GeoNames ID, 0 = aucun : le texte seul filtre côté client).
    pub(crate) loc_id: Rc<Cell<u64>>,
    /// Vrai pendant qu'on écrit le texte du champ par programme (pas une saisie de la personne).
    pub(crate) loc_silent: Rc<Cell<bool>>,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) more_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    /// Bouton ⤓ de la ligne des filtres du discover : télécharge en mp3 les résultats affichés (voir `download_explorer_results`).
    pub(crate) dl_btn: gtk::Button,
    /// Ligne « Tout / Artistes / Albums / Morceaux » + son propre bouton ⤓ (`kind_dl_btn`, même action que `dl_btn`) : visible en
    /// recherche, où les filtres du discover (donc `dl_btn`) sont masqués.
    pub(crate) kind_row: gtk::Box,
    pub(crate) kind_dl_btn: gtk::Button,
    /// Tous les résultats ; `shown` en est la vue filtrée (type album / morceau en vue artiste).
    pub(crate) store: gtk::gio::ListStore,
    pub(crate) shown: gtk::FilterListModel,
    pub(crate) view: gtk::ListView,
    /// Barre « Tout / Artistes / Albums / Morceaux », visible pour une recherche (pas pour le discover).
    pub(crate) kind_bar: gtk::Box,
    /// Boutons de la barre, avec leur genre (`None` : tout).
    pub(crate) kind_btns: Vec<(Option<XKind>, gtk::ToggleButton)>,
    /// Genre choisi dans la barre (`None` : tout). En recherche, il part au serveur (voir `request_search`) ;
    /// dans la vue d'un artiste (liste complète déjà chargée), il filtre seulement l'affichage.
    pub(crate) kind_mode: Rc<Cell<Option<XKind>>>,
    /// Vrai quand la liste affichée est celle d'un artiste (albums + morceaux).
    pub(crate) artist_view: Rc<Cell<bool>>,
    pub(crate) kind_filter: gtk::CustomFilter,
    /// Action du bouton ▶ des lignes (lire l'album / le morceau, ou tous les albums d'un artiste).
    pub(crate) play_row: PlayRow,
    /// Menu contextuel des lignes (clic droit ou bouton ⋮), le même que celui de Collection / Souhaits.
    /// Posé après coup par `wire_explorer`.
    pub(crate) row_menu: RowMenu,
}

/// Cible du menu contextuel pour la ligne `item` : un album, un morceau ou un artiste (dont les albums sont cherchés
/// à l'action choisie, voir `RowTarget::RemoteArtist`). `None` sans adresse Bandcamp exploitable.
fn xtarget_of(item: &gtk::ListItem) -> Option<RowTarget> {
    let obj = item.item().and_downcast::<glib::BoxedAnyObject>()?;
    let r = obj.borrow::<XRow>();
    if !r.url.starts_with("https://") {
        return None;
    }
    Some(if r.kind == XKind::Artist {
        RowTarget::RemoteArtist { name: r.title.clone(), url: r.url.clone() }
    } else {
        RowTarget::Album { url: r.url.clone(), title: r.title.clone() }
    })
}

/// Libellé d'état des résultats de recherche / vue artiste, en tenant compte du filtre Albums / Morceaux.
pub(crate) fn search_status(store: &gtk::gio::ListStore, shown: &gtk::FilterListModel) -> String {
    let (n, shown) = (store.n_items(), shown.n_items());
    if shown == n {
        format!("{n} résultat(s)")
    } else {
        format!("{shown} sur {n} résultat(s)")
    }
}

/// Remplit et ouvre la liste de suggestions de lieux (la ferme si elle est vide).
pub(crate) fn fill_places(xv: &ExplorerView, places: Vec<discover::Place>) {
    while let Some(c) = xv.loc_list.first_child() {
        xv.loc_list.remove(&c);
    }
    for p in &places {
        let label =
            gtk::Label::builder().label(&p.fullname).xalign(0.0).margin_top(6).margin_bottom(6).margin_start(8).margin_end(8).build();
        xv.loc_list.append(&label);
        // Une ligne non focalisable : cliquer dessus ne retire pas le focus du champ.
        if let Some(row) = xv.loc_list.last_child() {
            row.set_focusable(false);
        }
    }
    if places.is_empty() {
        xv.loc_pop.popdown();
    } else {
        xv.loc_pop.popup();
    }
    *xv.loc_places.borrow_mut() = places;
}

/// Liste déroulante compacte (un `GtkDropDown`, pas un `AdwComboRow`) : plusieurs tiennent sur une seule ligne.
pub(crate) fn combo_of_labels(labels: &[&str]) -> gtk::DropDown {
    let model = gtk::StringList::new(labels);
    gtk::DropDown::builder().model(&model).hexpand(true).build()
}

/// Widgets de la zone de filtres du discover (tri / période, tag, lieu avec ses suggestions, relance).
struct FilterWidgets {
    filters: gtk::Box,
    sort: gtk::DropDown,
    time: gtk::DropDown,
    tag: gtk::Entry,
    loc: gtk::Entry,
    loc_pop: gtk::Popover,
    loc_list: gtk::ListBox,
    refresh_btn: gtk::Button,
    /// ⤓ : télécharger les résultats affichés ; sur la ligne de ↻, tout à droite.
    dl_btn: gtk::Button,
}

/// Bouton ⤓ des résultats de l'Explorer. Il prend l'espace libre de sa rangée et se cale à droite.
fn new_download_button() -> gtk::Button {
    let btn = gtk::Button::from_icon_name("folder-download-symbolic");
    btn.add_css_class("flat");
    btn.set_tooltip_text(Some("Télécharger en mp3 les albums et morceaux affichés (hors artistes), dans le dossier de téléchargement"));
    btn.set_hexpand(true);
    btn.set_halign(gtk::Align::End);
    btn
}

fn build_filter_widgets() -> FilterWidgets {
    let sort = combo_of_labels(&SORTS.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    sort.set_tooltip_text(Some("Tri"));
    sort.set_selected(1); // best-sellers
    let time = combo_of_labels(&TIME_WINDOWS.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    time.set_tooltip_text(Some("Période"));
    // Tri / période côte à côte sur une seule ligne, à largeur égale.
    let row1 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row1.set_homogeneous(true);
    row1.append(&sort);
    row1.append(&time);

    // Le texte d'exemple dit d'emblée que plusieurs tags sont possibles et comment les séparer.
    let tag = gtk::Entry::builder().placeholder_text("Tags : ambient, drone…").width_request(190).build();
    tag.set_tooltip_text(Some("Un ou plusieurs tags ou genres, séparés par des virgules (ex. dark ambient, drone)"));
    let loc = gtk::Entry::builder().placeholder_text("Lieu…").width_request(120).build();
    loc.set_tooltip_text(Some("Lieu : tape une ville et choisis une suggestion (Entrée = filtre sur le texte)"));
    let loc_list = gtk::ListBox::new();
    loc_list.set_selection_mode(gtk::SelectionMode::None);
    loc_list.set_activate_on_single_click(true);
    loc_list.set_width_request(240);
    // autohide désactivé : le champ garde le focus pendant la frappe.
    let loc_pop = gtk::Popover::builder().autohide(false).has_arrow(false).position(gtk::PositionType::Bottom).child(&loc_list).build();
    loc_pop.set_parent(&loc);
    loc.connect_destroy({
        let pop = loc_pop.clone();
        move |_| pop.unparent()
    });
    // Échap ferme les suggestions.
    let esc = gtk::EventControllerKey::new();
    esc.connect_key_pressed({
        let pop = loc_pop.clone();
        move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape && pop.is_visible() {
                pop.popdown();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    });
    loc.add_controller(esc);
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Relancer la recherche discover"));
    let dl_btn = new_download_button();
    let row2 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row2.append(&tag);
    row2.append(&loc);
    row2.append(&refresh_btn);
    row2.append(&dl_btn);
    let filters = gtk::Box::new(gtk::Orientation::Vertical, 6);
    filters.append(&row1);
    filters.append(&row2);
    FilterWidgets { filters, sort, time, tag, loc, loc_pop, loc_list, refresh_btn, dl_btn }
}

/// Barre « Tout / Artistes / Albums / Morceaux » (liée, masquée par défaut) et ses boutons, avec leur genre.
fn build_kind_bar() -> (gtk::Box, Vec<(Option<XKind>, gtk::ToggleButton)>) {
    let all_btn = gtk::ToggleButton::builder().label("Tout").active(true).build();
    let artists_btn = gtk::ToggleButton::with_label("Artistes");
    let albums_btn = gtk::ToggleButton::with_label("Albums");
    let tracks_btn = gtk::ToggleButton::with_label("Morceaux");
    artists_btn.set_group(Some(&all_btn));
    albums_btn.set_group(Some(&all_btn));
    tracks_btn.set_group(Some(&all_btn));
    let kind_bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    kind_bar.add_css_class("linked");
    kind_bar.set_halign(gtk::Align::Start);
    kind_bar.set_visible(false);
    kind_bar.append(&all_btn);
    kind_bar.append(&artists_btn);
    kind_bar.append(&albums_btn);
    kind_bar.append(&tracks_btn);
    let kind_btns =
        vec![(None, all_btn), (Some(XKind::Artist), artists_btn), (Some(XKind::Album), albums_btn), (Some(XKind::Track), tracks_btn)];
    (kind_bar, kind_btns)
}

/// Fabrique des lignes de résultats : pochette | titre + sous-titre | ▶ | ⋮, clic droit sur la ligne.
fn build_result_factory(covers: &Rc<CoverCache>, row_menu: &RowMenu, play_row: &PlayRow) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(glib::clone!(
        #[strong]
        row_menu,
        #[strong]
        play_row,
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            item.set_child(Some(&build_result_row(item, &row_menu, &play_row)));
        }
    ));
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            bind_result_row(item, &covers);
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
    factory
}

/// Ligne vide d'un résultat : pochette, titre et sous-titre, ▶, ⋮ et clic droit. `item` sert à relire la ligne au clic
/// (la ligne GTK est recyclée) ; `bind_result_row` la remplit.
fn build_result_row(item: &gtk::ListItem, row_menu: &RowMenu, play_row: &PlayRow) -> gtk::Box {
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
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(6);
    row.set_margin_bottom(6);
    row.set_margin_start(10);
    row.set_margin_end(12);
    row.append(&img);
    row.append(&txt);
    // ▶ : lit l'album / le morceau, ou tous les albums d'un artiste (comme dans Collection et Souhaits).
    // La ligne est relue au clic (la ligne GTK est recyclée).
    let play_btn = gtk::Button::from_icon_name("media-playback-start-symbolic");
    play_btn.add_css_class("flat");
    play_btn.set_valign(gtk::Align::Center);
    let weak = item.downgrade();
    play_btn.connect_clicked(glib::clone!(
        #[strong]
        play_row,
        move |_| {
            let Some(item) = weak.upgrade() else { return };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let (kind, url, title) = {
                let r = obj.borrow::<XRow>();
                (r.kind, r.url.clone(), r.title.clone())
            };
            let action = play_row.borrow().clone();
            if let (Some(f), true) = (action, url.starts_with("https://")) {
                f(kind, url, title);
            }
        }
    ));
    row.append(&play_btn);
    // ⋮ : menu contextuel (lire, ajouter à la file, playlist locale, télécharger, ouvrir sur Bandcamp ;
    // pour un artiste, tous ses albums).
    let more_btn = gtk::Button::from_icon_name("view-more-symbolic");
    more_btn.add_css_class("flat");
    more_btn.set_valign(gtk::Align::Center);
    more_btn.set_tooltip_text(Some("Actions (ou clic droit sur la ligne)"));
    let weak = item.downgrade();
    more_btn.connect_clicked(glib::clone!(
        #[strong]
        row_menu,
        move |b| {
            let Some(item) = weak.upgrade() else { return };
            let Some(target) = xtarget_of(&item) else { return };
            let menu = row_menu.borrow().clone();
            if let Some(f) = menu {
                f(b.upcast_ref::<gtk::Widget>(), None, b, target);
            }
        }
    ));
    row.append(&more_btn);
    // Clic droit n'importe où sur la ligne : même menu, ouvert au point cliqué.
    let right_click = gtk::GestureClick::builder().button(3).build();
    let weak = item.downgrade();
    right_click.connect_pressed(glib::clone!(
        #[strong]
        row_menu,
        #[strong]
        more_btn,
        move |g, _, x, y| {
            let Some(item) = weak.upgrade() else { return };
            let Some(target) = xtarget_of(&item) else { return };
            let Some(widget) = g.widget() else { return };
            let menu = row_menu.borrow().clone();
            if let Some(f) = menu {
                g.set_state(gtk::EventSequenceState::Claimed);
                f(&widget, Some((x as i32, y as i32)), &more_btn, target);
            }
        }
    ));
    row.add_controller(right_click);
    row
}

/// Remplit une ligne créée par `build_result_row` avec le résultat `item` (textes, ▶ / ⋮ selon que la page est lisible, pochette).
fn bind_result_row(item: &gtk::ListItem, covers: &CoverCache) {
    let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
    let Some(row_box) = item.child().and_downcast::<gtk::Box>() else { return };
    let Some(img) = row_box.first_child().and_downcast::<gtk::Image>() else { return };
    let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
    let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
    let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
    let r = obj.borrow::<XRow>();
    let Some(play_btn) = txt.next_sibling().and_downcast::<gtk::Button>() else { return };
    let playable = r.url.starts_with("https://");
    play_btn.set_visible(playable);
    play_btn.set_tooltip_text(Some(if r.kind == XKind::Artist { "Lire tous les albums de cet artiste" } else { "Lire" }));
    if let Some(more) = play_btn.next_sibling() {
        more.set_visible(playable); // menu pour les albums, morceaux et artistes
    }
    title.set_label(&r.title);
    sub.set_label(&r.sub);
    covers.show(&img, r.art.as_deref());
}

/// Construit l'onglet Explorer : recherche globale, filtres du discover (tri, tag, lieu, période), liste des résultats et statut.
/// `search` : le champ de recherche de l'en-tête de la fenêtre (voir `build_header` dans `ui.rs`), pas un champ de la page.
pub(crate) fn build_explorer_page(covers: Rc<CoverCache>, search: gtk::SearchEntry) -> Rc<ExplorerView> {
    let FilterWidgets { filters, sort, time, tag, loc, loc_pop, loc_list, refresh_btn, dl_btn } = build_filter_widgets();

    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    status.set_hexpand(true);
    let more_btn = gtk::Button::with_label("Charger plus");
    more_btn.add_css_class("flat");
    more_btn.set_halign(gtk::Align::Center);
    more_btn.set_visible(false);

    let row_menu: RowMenu = Rc::new(RefCell::new(None));
    let play_row: PlayRow = Rc::new(RefCell::new(None));
    // Liste de résultats (search ou discover, même modèle de lignes).
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    // Filtre par genre (`None` : tout).
    // Recherche : le genre est demandé au serveur ; vue d'un artiste : filtre local (pas de bouton « Artistes »).
    let kind_mode: Rc<Cell<Option<XKind>>> = Rc::new(Cell::new(None));
    let artist_view = Rc::new(Cell::new(false));
    let (kind_bar, kind_btns) = build_kind_bar();
    let kind_dl_btn = new_download_button();
    let kind_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    kind_row.append(&kind_bar);
    kind_row.append(&kind_dl_btn);
    kind_row.set_visible(false);
    let kind_filter = gtk::CustomFilter::new(glib::clone!(
        #[strong]
        kind_mode,
        #[strong]
        artist_view,
        move |o| {
            let Some(m) = kind_mode.get() else { return true };
            if !artist_view.get() {
                return true; // en recherche, le serveur a déjà filtré : rien à faire ici
            }
            o.downcast_ref::<glib::BoxedAnyObject>().map(|o| o.borrow::<XRow>().kind == m).unwrap_or(true)
        }
    ));
    let shown = gtk::FilterListModel::new(Some(store.clone()), Some(kind_filter.clone()));
    let selection = gtk::NoSelection::new(Some(shown.clone()));
    let factory = build_result_factory(&covers, &row_menu, &play_row);
    let view = gtk::ListView::new(Some(selection), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();

    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&filters);
    col.append(&kind_row);
    col.append(&status);
    col.append(&more_btn);
    col.append(&scrolled);
    let clamp =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();
    let page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();
    for (m, btn) in &kind_btns {
        let m = *m;
        btn.connect_toggled(glib::clone!(
            #[strong]
            kind_mode,
            #[strong]
            kind_filter,
            #[strong]
            status,
            #[strong]
            store,
            #[strong]
            shown,
            move |b| {
                if !b.is_active() {
                    return;
                }
                kind_mode.set(m);
                kind_filter.changed(gtk::FilterChange::Different);
                status.set_label(&search_status(&store, &shown));
            }
        ));
    }
    Rc::new(ExplorerView {
        page,
        search,
        filters,
        sort,
        time,
        tag,
        loc,
        loc_pop,
        loc_list,
        loc_places: Rc::new(RefCell::new(vec![])),
        loc_id: Rc::new(Cell::new(0)),
        loc_silent: Rc::new(Cell::new(false)),
        refresh_btn,
        more_btn,
        status,
        dl_btn,
        kind_row,
        kind_dl_btn,
        store,
        shown,
        view,
        kind_bar,
        kind_btns,
        kind_mode,
        artist_view,
        kind_filter,
        play_row,
        row_menu,
    })
}
