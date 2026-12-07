//! Onglet Explorer : recherche globale, découverte par tag/lieu/période, albums d'un artiste.

mod filter_widgets;
mod result_rows;

use crate::prelude::*;
use filter_widgets::{build_filter_widgets, build_kind_bar, new_download_button, FilterWidgets};
pub(crate) use result_rows::build_result_factory;

/// Ligne affichée dans l'onglet Explorer (résultat de recherche ou item discover).
#[derive(Clone)]
pub(crate) struct ExplorerRow {
    pub(crate) title: String,
    pub(crate) sub: String,
    pub(crate) url: String,
    pub(crate) art: Option<String>,
    pub(crate) kind: ItemKind,
}

/// Action du bouton ▶ d'une ligne : (genre, adresse, titre). Posée après coup par `wire_explorer`.
pub(crate) type PlayRow = Rc<RefCell<Option<Rc<dyn Fn(ItemKind, String, String)>>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExplorerMode {
    Search,
    Discover,
}

/// Quand un filtre côté client est actif (la période, ou un lieu tapé sans choisir de suggestion : un lieu choisi est filtré par le
/// serveur, `geoname_id`), on balaie jusqu'à ce nombre de pages pour obtenir des résultats significatifs.
pub(crate) const MAX_AUTO_PAGES: u32 = 5;

/// ... ou jusqu'à ce nombre de lignes retenues par les filtres (le balayage s'arrête au premier des deux seuils).
pub(crate) const MAX_AUTO_ROWS: usize = 45;

/// Ligne Explorer à partir d'un item discover.
pub(crate) fn xrow_from_discover(it: &discover::DiscoverItem) -> ExplorerRow {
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
    ExplorerRow {
        title: it.title.clone(),
        sub,
        url: it.url.clone(),
        art: it.art_url.clone(),
        // Genre d'après le chemin seul : l'adresse peut être celle du domaine personnel de l'artiste (`page_kind` la refuserait).
        kind: bandcamp::path_kind(&it.url).unwrap_or(ItemKind::Album),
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
    pub(crate) kind_btns: Vec<(Option<ItemKind>, gtk::ToggleButton)>,
    /// Genre choisi dans la barre (`None` : tout). En recherche, il part au serveur (voir `request_search`) ;
    /// dans la vue d'un artiste (liste complète déjà chargée), il filtre seulement l'affichage.
    pub(crate) kind_mode: Rc<Cell<Option<ItemKind>>>,
    /// Vrai quand la liste affichée est celle d'un artiste (albums + morceaux).
    pub(crate) artist_view: Rc<Cell<bool>>,
    pub(crate) kind_filter: gtk::CustomFilter,
    /// Action du bouton ▶ des lignes (lire l'album / le morceau, ou tous les albums d'un artiste).
    pub(crate) play_row: PlayRow,
    /// Menu contextuel des lignes (clic droit ou bouton ⋮), le même que celui de Collection / Souhaits.
    /// Posé après coup par `wire_explorer`.
    pub(crate) row_menu: RowMenu,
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
pub(crate) fn fill_places(explorer_view: &ExplorerView, places: Vec<discover::Place>) {
    while let Some(c) = explorer_view.loc_list.first_child() {
        explorer_view.loc_list.remove(&c);
    }
    for p in &places {
        let label =
            gtk::Label::builder().label(&p.fullname).xalign(0.0).margin_top(6).margin_bottom(6).margin_start(8).margin_end(8).build();
        explorer_view.loc_list.append(&label);
        // Une ligne non focalisable : cliquer dessus ne retire pas le focus du champ.
        if let Some(row) = explorer_view.loc_list.last_child() {
            row.set_focusable(false);
        }
    }
    if places.is_empty() {
        explorer_view.loc_pop.popdown();
    } else {
        explorer_view.loc_pop.popup();
    }
    *explorer_view.loc_places.borrow_mut() = places;
}

/// Construit l'onglet Explorer : recherche globale, filtres du discover (tri, tag, lieu, période), liste des résultats et statut.
/// `search` : le champ de recherche de l'en-tête de la fenêtre (voir `build_header` dans `ui/header.rs`), pas un champ de la page.
pub(crate) fn build_explorer_page(covers: Rc<CoverCache>, search: gtk::SearchEntry) -> Rc<ExplorerView> {
    let FilterWidgets { filters, sort, time, tag, loc, loc_pop, loc_list, refresh_btn, dl_btn } = build_filter_widgets();

    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    status.set_hexpand(true);
    let more_btn = flat_label_button("Charger plus");
    more_btn.set_halign(gtk::Align::Center);
    more_btn.set_visible(false);

    let row_menu: RowMenu = Rc::new(RefCell::new(None));
    let play_row: PlayRow = Rc::new(RefCell::new(None));
    // Liste de résultats (search ou discover, même modèle de lignes).
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    // Filtre par genre (`None` : tout).
    // Recherche : le genre est demandé au serveur ; vue d'un artiste : filtre local (pas de bouton « Artistes »).
    let kind_mode: Rc<Cell<Option<ItemKind>>> = Rc::new(Cell::new(None));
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
            o.downcast_ref::<glib::BoxedAnyObject>().map(|o| o.borrow::<ExplorerRow>().kind == m).unwrap_or(true)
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
    let clamp = page_clamp(&col);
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
