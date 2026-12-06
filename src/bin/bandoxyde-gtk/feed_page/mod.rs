//! Onglet Flux (lecture seule) : nouvelles sorties des artistes suivis et suggestions (« suggéré dans la catégorie … »), tirées du flux du
//! compte. Les lignes, leur ▶ et leur menu contextuel sont ceux de l'Explorer (`build_result_factory`) ; les histoires sont gardées en
//! mémoire (`FeedView::stories`) et le store, filtré comme celui de Collection / Souhaits (`gtk::FilterListModel`, qui garde la position
//! de défilement quand un tag ou un lieu vient d'être lu), ne montre que celles qui passent le filtre « Tout / Sorties / Suggestions »,
//! la recherche et les champs Tag et Lieu du bouton de filtres. Tags et lieux sont ceux de Collection et Souhaits (`LocFilter`, mêmes
//! lecteurs de fond, même cache sur disque).
//! Le flux est lu à la première ouverture de l'onglet (voir `wire_feed`), pas au démarrage : il ne coûte aucune requête tant qu'on ne le
//! consulte pas.

mod filter;
#[cfg(test)]
mod tests;

use crate::prelude::*;
pub(crate) use filter::FeedFilter;
use filter::{build_filter, FeedMeta, FeedQueries, MetaTable};

/// Onglet « Flux ».
pub(crate) struct FeedView {
    /// Racine de la page (l'onglet n'est affiché que connecté : voir `set_account_tabs`).
    pub(crate) root: adw::Clamp,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) more_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    /// Boutons du filtre, avec leur valeur.
    pub(crate) filter_btns: Vec<(FeedFilter, gtk::ToggleButton)>,
    /// Recherche libre dans les histoires lues (Ctrl+F et Échap : voir `wiring/shortcuts.rs`).
    pub(crate) search: gtk::SearchEntry,
    /// Champs du popover de filtres : lieu de l'artiste et tag de l'album (lus sur leurs pages, au besoin : voir `wire_feed`).
    pub(crate) loc: gtk::Entry,
    pub(crate) tag: gtk::Entry,
    /// Toutes les lignes (`ExplorerRow`, celles de l'Explorer), filtre ou non.
    store: gtk::gio::ListStore,
    filter: gtk::CustomFilter,
    /// Les lignes qui passent le filtre : celles que la liste affiche.
    filtered: gtk::FilterListModel,
    pub(crate) view: gtk::ListView,
    /// Action du bouton ▶ des lignes et menu contextuel : posés après coup par `wire_feed`.
    pub(crate) play_row: PlayRow,
    pub(crate) row_menu: RowMenu,
    /// Requêtes de filtre, lues par `filter`.
    q: Rc<FeedQueries>,
    /// Table des histoires du store, lue par `filter`.
    meta: Rc<RefCell<MetaTable>>,
    /// Lieux et tags lus (la table de Collection et Souhaits).
    locs: Rc<LocFilter>,
    /// Toutes les histoires lues, filtre ou non (sans doublon : même page et même nature).
    stories: RefCell<Vec<Story>>,
    /// `older_than` de la page suivante (`None` : plus rien à charger).
    next: Cell<Option<i64>>,
    /// Entrées du flux que l'analyse n'a pas su lire, depuis le début de la lecture (un nombre élevé signale un format changé).
    skipped: Cell<usize>,
    /// Une lecture est en cours (`set_loading`).
    pub(crate) loading: Cell<bool>,
    /// Une première page est arrivée : l'ouverture de l'onglet ne relance pas la lecture.
    pub(crate) loaded: Cell<bool>,
    /// Numéro de la lecture en vigueur : une réponse qui arrive après une déconnexion (`clear`) est écartée (`Event::Feed`).
    pub(crate) generation: Cell<u32>,
}

/// Texte qui dit pourquoi une histoire est dans le flux.
fn story_sub(s: &Story) -> String {
    let why = match (s.kind, s.category.as_deref()) {
        (StoryKind::Release, _) => "Nouvelle sortie".to_string(),
        (StoryKind::Suggestion, Some(c)) => format!("Suggéré dans « {c} »"),
        (StoryKind::Suggestion, None) => "Suggestion".to_string(),
        (StoryKind::Other, _) if s.story_type.is_empty() => "Autre activité".to_string(),
        (StoryKind::Other, _) => format!("Autre activité ({})", s.story_type),
    };
    if s.artist.is_empty() {
        why
    } else {
        format!("{} · {why}", s.artist)
    }
}

/// Ligne de l'Explorer pour une histoire.
fn row_of(s: &Story) -> ExplorerRow {
    ExplorerRow { title: s.title.clone(), sub: story_sub(s), url: s.url.clone(), art: s.art_url.clone(), kind: s.item }
}

fn wrap(rows: impl Iterator<Item = ExplorerRow>) -> Vec<glib::BoxedAnyObject> {
    rows.map(glib::BoxedAnyObject::new).collect()
}

impl FeedView {
    /// Adresse de la ligne affichée `pos` (clic sur une ligne).
    pub(crate) fn url_at(&self, pos: u32) -> Option<String> {
        let obj = self.filtered.item(pos).and_downcast::<glib::BoxedAnyObject>()?;
        let url = obj.borrow::<ExplorerRow>().url.clone();
        Some(url)
    }

    /// `older_than` de la page suivante, s'il y en a une.
    pub(crate) fn next_token(&self) -> Option<i64> {
        self.next.get()
    }

    /// Ligne du store pour l'histoire `s`, dont la table `meta` apprend ce que les filtres doivent savoir (à faire AVANT d'insérer la
    /// ligne dans le store : l'insertion évalue le filtre).
    fn register(&self, s: &Story) -> ExplorerRow {
        let row = row_of(s);
        self.meta.borrow_mut().entry(row.url.clone()).or_default().push((row.sub.clone(), FeedMeta::of(s)));
        row
    }

    /// Le type, la recherche, le lieu ou le tag a changé (de façon quelconque) : réévalue les lignes et remonte la liste.
    fn refilter(&self) {
        self.filter.changed(gtk::FilterChange::Different);
        if self.filtered.n_items() > 0 {
            self.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // résultats depuis le haut
        }
        self.update_status();
    }

    /// Change le filtre (Tout / Sorties / Suggestions).
    pub(crate) fn set_filter(&self, filter: FeedFilter) {
        self.q.kind.set(filter);
        self.refilter();
    }

    /// Un champ « Lieu » rempli ?
    pub(crate) fn loc_active(&self) -> bool {
        !self.q.place.borrow().is_empty()
    }

    /// Un champ « Tag » rempli ?
    pub(crate) fn tag_active(&self) -> bool {
        !self.q.tag.borrow().is_empty()
    }

    /// Clés des artistes des histoires lues (les lieux à lire pour le filtre « Lieu »), avec des doublons.
    pub(crate) fn artist_keys(&self) -> Vec<String> {
        self.stories.borrow().iter().filter_map(|s| locations::artist_key(&s.url)).collect()
    }

    /// Adresses des histoires lues (les tags à lire pour le filtre « Tag »).
    pub(crate) fn tag_urls(&self) -> Vec<String> {
        self.stories.borrow().iter().map(|s| s.url.clone()).collect()
    }

    /// Un lieu vient d'être lu (ou son échec noté) : il ne peut qu'ajouter des correspondances, seules les lignes écartées sont
    /// réévaluées (la position de défilement reste).
    pub(crate) fn loc_read(&self) {
        if self.loc_active() {
            self.filter.changed(gtk::FilterChange::LessStrict);
        }
        self.update_status();
    }

    /// Des tags viennent d'être lus (ou leur échec noté) : même principe que `loc_read`.
    pub(crate) fn tag_read(&self) {
        if self.tag_active() {
            self.filter.changed(gtk::FilterChange::LessStrict);
        }
        self.update_status();
    }

    /// Une lecture démarre (`true`) ou se termine (`false`) : boutons et texte d'état.
    pub(crate) fn set_loading(&self, loading: bool) {
        self.loading.set(loading);
        self.refresh_btn.set_sensitive(!loading);
        self.more_btn.set_sensitive(!loading);
        self.update_status();
    }

    /// Une page du flux est arrivée : `append` l'ajoute à la suite (« Charger plus »), sinon elle remplace tout.
    pub(crate) fn show_page(&self, page: FeedPage, append: bool) {
        self.loaded.set(true);
        let next = page.older_than.filter(|_| page.more_available);
        self.next.set(next);
        self.more_btn.set_visible(next.is_some());
        if append {
            self.skipped.set(self.skipped.get() + page.skipped);
        } else {
            self.skipped.set(page.skipped);
        }
        let mut known: HashSet<(String, StoryKind)> =
            if append { self.stories.borrow().iter().map(|s| (s.url.clone(), s.kind)).collect() } else { HashSet::new() };
        let fresh: Vec<Story> = page.stories.into_iter().filter(|s| known.insert((s.url.clone(), s.kind))).collect();
        if !append {
            self.stories.borrow_mut().clear();
            self.meta.borrow_mut().clear();
            self.store.remove_all();
        }
        let rows = wrap(fresh.iter().map(|s| self.register(s)));
        self.store.splice(self.store.n_items(), 0, &rows);
        self.stories.borrow_mut().extend(fresh);
        self.update_status();
    }

    /// Vide la page (déconnexion, autre compte) et écarte toute lecture en cours.
    pub(crate) fn clear(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.stories.borrow_mut().clear();
        self.meta.borrow_mut().clear();
        self.store.remove_all();
        self.next.set(None);
        self.skipped.set(0);
        self.loaded.set(false);
        self.more_btn.set_visible(false);
        self.set_loading(false);
    }

    /// (artistes dont le lieu est lu, artistes distincts) parmi les histoires : avancement de la lecture des lieux.
    fn location_progress(&self) -> (usize, usize) {
        let map = self.locs.map.borrow();
        let keys: HashSet<String> = self.artist_keys().into_iter().collect();
        (keys.iter().filter(|k| map.contains_key(k.as_str())).count(), keys.len())
    }

    /// (tags lus, pages illisibles, adresses distinctes) parmi les histoires : avancement de la lecture des tags.
    fn tag_progress(&self) -> (usize, usize, usize) {
        let (map, failed) = (self.locs.tags.borrow(), self.locs.tag_read.failed.borrow());
        let urls: HashSet<String> = self.tag_urls().into_iter().collect();
        let known = urls.iter().filter(|u| map.contains_key(u.as_str())).count();
        let unreadable = urls.iter().filter(|u| !map.contains_key(u.as_str()) && failed.contains(u.as_str())).count();
        (known, unreadable, urls.len())
    }

    /// Texte d'état : nombre d'histoires (affichées sur total), lecture en cours, lieux et tags lus, entrées non reconnues.
    pub(crate) fn update_status(&self) {
        let total = self.stories.borrow().len();
        let shown = self.filtered.n_items() as usize;
        let mut text = if total == 0 {
            if self.loading.get() {
                "Chargement du flux…".to_string()
            } else if self.loaded.get() {
                "Aucune histoire reconnue dans le flux.".to_string()
            } else {
                String::new()
            }
        } else if shown == total {
            format!("{total} histoire(s)")
        } else {
            format!("{shown} sur {total} histoire(s)")
        };
        if self.loading.get() && total > 0 {
            text.push_str(" · chargement…");
        }
        if total > 0 && self.loc_active() {
            let (known, all) = self.location_progress();
            if known < all {
                text.push_str(&format!(" · lieux lus : {known}/{all} artistes"));
            }
        }
        if total > 0 && self.tag_active() {
            let (known, unreadable, all) = self.tag_progress();
            if known < all {
                text.push_str(&if unreadable > 0 {
                    format!(" · tags lus : {known}/{all} ({unreadable} illisible(s))")
                } else {
                    format!(" · tags lus : {known}/{all}")
                });
            }
        }
        if self.skipped.get() > 0 {
            text.push_str(&format!(" · {} entrée(s) non reconnue(s), voir « bandoxyde feed --raw »", self.skipped.get()));
        }
        self.status.set_tooltip_text(Some(&text));
        self.status.set_label(&text);
    }
}

/// Construit la page : recherche, filtres (tag, lieu) et ↻ en haut, type et état, liste des histoires, « Charger plus ».
/// `locs` : lieux et tags de Collection et Souhaits, partagés.
pub(crate) fn build_feed_page(covers: Rc<CoverCache>, locs: Rc<LocFilter>) -> Rc<FeedView> {
    let row_menu: RowMenu = Rc::new(RefCell::new(None));
    let play_row: PlayRow = Rc::new(RefCell::new(None));
    // Modèle : store (toutes les histoires) → filtre (type, recherche, lieu, tag) → liste.
    let q = Rc::new(FeedQueries::new());
    let meta: Rc<RefCell<MetaTable>> = Rc::new(RefCell::new(HashMap::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = build_filter(&q, &meta, &locs);
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let factory = build_result_factory(&covers, &row_menu, &play_row);
    let view = gtk::ListView::new(Some(gtk::NoSelection::new(Some(filtered.clone()))), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);

    let all_btn = gtk::ToggleButton::builder().label("Tout").active(true).build();
    let releases_btn = gtk::ToggleButton::with_label("Sorties");
    let suggestions_btn = gtk::ToggleButton::with_label("Suggestions");
    releases_btn.set_group(Some(&all_btn));
    suggestions_btn.set_group(Some(&all_btn));
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("linked");
    bar.append(&all_btn);
    bar.append(&releases_btn);
    bar.append(&suggestions_btn);
    let filter_btns = vec![(FeedFilter::All, all_btn), (FeedFilter::Releases, releases_btn), (FeedFilter::Suggestions, suggestions_btn)];

    // Recherche, tag et lieu comme dans Collection et Souhaits : la barre garde la recherche + ↻, le bouton de filtres ouvre un popover.
    let (search, loc, tag) = build_filter_fields("Rechercher dans le flux…");
    let filter_box = build_filter_button(&tag, &loc, None);
    let refresh_btn = flat_icon_button("view-refresh-symbolic", "Relire le flux depuis Bandcamp");
    let status = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&filter_box);
    top.append(&refresh_btn);
    let kinds = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    kinds.append(&bar);
    kinds.append(&status);
    let more_btn = flat_label_button("Charger plus");
    more_btn.set_halign(gtk::Align::Center);
    more_btn.set_visible(false);
    let scrolled = list_frame(&view);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&kinds);
    col.append(&scrolled);
    col.append(&more_btn);
    let root = page_clamp(&col);
    let fv = Rc::new(FeedView {
        root,
        refresh_btn,
        more_btn,
        status,
        filter_btns,
        search,
        loc,
        tag,
        store,
        filter,
        filtered,
        view,
        play_row,
        row_menu,
        q,
        meta,
        locs,
        stories: RefCell::new(vec![]),
        next: Cell::new(None),
        skipped: Cell::new(0),
        loading: Cell::new(false),
        loaded: Cell::new(false),
        generation: Cell::new(0),
    });
    connect_signals(&fv);
    fv
}

/// Branche la recherche et les champs Lieu et Tag (même principe que `collection/view.rs`) : la requête est mise à jour tout de suite,
/// le refiltrage de Lieu et Tag attend la fin de la frappe (la lecture des lieux et tags manquants est lancée, avec le même
/// anti-rebond, par `wire_feed`).
fn connect_signals(fv: &Rc<FeedView>) {
    let fv = fv.clone();
    fv.search.connect_search_changed(glib::clone!(
        #[strong]
        fv,
        move |s| {
            *fv.q.words.borrow_mut() = text::fold(s.text().trim());
            fv.refilter();
        }
    ));
    let debounce = Debounce::default();
    fv.loc.connect_changed(glib::clone!(
        #[strong]
        fv,
        move |e| {
            *fv.q.place.borrow_mut() = text::fold(e.text().trim());
            let fv = fv.clone();
            debounce.call(FILTER_DEBOUNCE, move || fv.refilter());
        }
    ));
    let debounce = Debounce::default();
    fv.tag.connect_changed(glib::clone!(
        #[strong]
        fv,
        move |e| {
            *fv.q.tag.borrow_mut() = text::fold(e.text().trim());
            let fv = fv.clone();
            debounce.call(FILTER_DEBOUNCE, move || fv.refilter());
        }
    ));
}
