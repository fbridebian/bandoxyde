//! Onglet Flux (lecture seule) : nouvelles sorties des artistes suivis et suggestions (« suggéré dans la catégorie … »), tirées du flux du
//! compte. Les lignes, leur ▶ et leur menu contextuel sont ceux de l'Explorer (`build_result_factory`) ; les histoires sont gardées en
//! mémoire (`FeedView::stories`) et le store, filtré comme celui de Collection / Souhaits (`gtk::FilterListModel`, qui garde la position
//! de défilement quand un tag ou un lieu vient d'être lu), ne montre que celles qui passent le filtre « Tout / Sorties / Suggestions »,
//! la recherche et les champs Tag et Lieu du bouton de filtres. Tags et lieux sont ceux de Collection et Souhaits (`LocFilter`, mêmes
//! lecteurs de fond, même cache sur disque).
//! Le flux est lu à la première ouverture de l'onglet (voir `wire_feed`), pas au démarrage : il ne coûte aucune requête tant qu'on ne le
//! consulte pas.

use crate::prelude::*;

/// Filtre de la barre « Tout / Sorties / Suggestions ».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeedFilter {
    All,
    Releases,
    Suggestions,
}

impl FeedFilter {
    /// Une histoire de cette nature passe-t-elle le filtre ?
    fn keeps(self, kind: StoryKind) -> bool {
        match self {
            FeedFilter::All => true,
            FeedFilter::Releases => kind == StoryKind::Release,
            FeedFilter::Suggestions => kind == StoryKind::Suggestion,
        }
    }
}

/// Requêtes de filtre du Flux, lues à chaque évaluation du filtre (les trois textes sont déjà passés par `fold` ; vide = sans condition).
struct FeedQueries {
    kind: Cell<FeedFilter>,
    /// Recherche libre (titre, artiste, catégorie).
    words: RefCell<String>,
    /// Lieu de l'artiste.
    place: RefCell<String>,
    /// Tag de l'album.
    tag: RefCell<String>,
}

impl FeedQueries {
    fn new() -> Self {
        Self {
            kind: Cell::new(FeedFilter::All),
            words: RefCell::new(String::new()),
            place: RefCell::new(String::new()),
            tag: RefCell::new(String::new()),
        }
    }
}

/// Ce que les filtres savent d'une histoire, calculé une seule fois à son arrivée.
struct FeedMeta {
    kind: StoryKind,
    /// Texte de recherche (titre, artiste, catégorie), passé par `fold`.
    hay: String,
    /// Adresse de la page de l'histoire : clé de ses tags.
    url: String,
    /// Clé de son artiste (`locations::artist_key`) : clé de son lieu ; `None` sans adresse exploitable.
    artist_key: Option<String>,
}

impl FeedMeta {
    fn of(s: &Story) -> Self {
        let category = s.category.as_deref().unwrap_or_default();
        Self {
            kind: s.kind,
            hay: text::fold(&format!("{} {} {category}", s.title, s.artist)),
            url: s.url.clone(),
            artist_key: locations::artist_key(&s.url),
        }
    }
}

/// `FeedMeta` des lignes du store : adresse de la ligne → (texte de sa ligne d'explication, `FeedMeta`). Deux lignes de même adresse
/// (sortie et suggestion du même album) se distinguent par leur explication (`story_sub`).
type MetaTable = HashMap<String, Vec<(String, FeedMeta)>>;

/// Vrai si l'histoire passe le type, la recherche, le lieu et le tag demandés. Un lieu ou des tags pas encore lus ne correspondent pas
/// dès qu'un lieu ou un tag est demandé (comme dans Collection et Souhaits).
fn story_matches(m: &FeedMeta, q: &FeedQueries, locs: &LocFilter) -> bool {
    q.kind.get().keeps(m.kind)
        && text::words_match(&m.hay, &q.words.borrow())
        && artist_location_matches(m.artist_key.as_deref(), &q.place.borrow(), locs)
        && url_tags_match(Some(m.url.as_str()), &q.tag.borrow(), locs)
}

/// Filtre du store : retrouve l'histoire de chaque ligne dans `meta`, puis `story_matches`. Une ligne inconnue de la table est gardée.
fn build_filter(q: &Rc<FeedQueries>, meta: &Rc<RefCell<MetaTable>>, locs: &Rc<LocFilter>) -> gtk::CustomFilter {
    gtk::CustomFilter::new(glib::clone!(
        #[strong]
        q,
        #[strong]
        meta,
        #[strong]
        locs,
        move |obj| {
            let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
            let row = o.borrow::<ExplorerRow>();
            let table = meta.borrow();
            let Some(m) = table.get(row.url.as_str()).and_then(|v| v.iter().find(|e| e.0 == row.sub)).map(|e| &e.1) else {
                return true;
            };
            story_matches(m, &q, &locs)
        }
    ))
}

/// Onglet « Flux ».
pub(crate) struct FeedView {
    /// « login » (connexion requise) ou « content ».
    pub(crate) root: gtk::Stack,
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

/// Construit la page : recherche, filtres (tag, lieu) et ↻ en haut, type et état, liste des histoires, « Charger plus », et la page
/// « connexion requise » (`on_login` est appelé par son bouton). `locs` : lieux et tags de Collection et Souhaits, partagés.
pub(crate) fn build_feed_page(covers: Rc<CoverCache>, locs: Rc<LocFilter>, on_login: impl Fn() + 'static) -> Rc<FeedView> {
    let login_page = build_login_page("Connecte-toi à Bandcamp pour afficher ton flux : nouvelles sorties et suggestions.", on_login);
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
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans le flux…").hexpand(true).build();
    let loc = gtk::Entry::builder().placeholder_text("Lieu…").hexpand(true).build();
    loc.set_tooltip_text(Some(
        "Filtrer par lieu de l'artiste (ex. « France », « Berlin »). Les lieux sont lus sur la page de chaque artiste.",
    ));
    let tag = gtk::Entry::builder().placeholder_text("Tag…").hexpand(true).build();
    tag.set_tooltip_text(Some("Filtrer par tag de l'album (ex. « ambient », « jazz »). Les tags sont lus sur la page de chaque album : c'est long la première fois."));
    let filter_box = build_filter_button(&tag, &loc, None);
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Relire le flux depuis Bandcamp"));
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
    let more_btn = gtk::Button::with_label("Charger plus");
    more_btn.add_css_class("flat");
    more_btn.set_halign(gtk::Align::Center);
    more_btn.set_visible(false);
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();
    scrolled.add_css_class("card");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&kinds);
    col.append(&scrolled);
    col.append(&more_btn);
    let clamp =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();

    let root = gtk::Stack::new();
    root.add_named(&login_page, Some("login"));
    root.add_named(&clamp, Some("content"));
    root.set_visible_child_name("login");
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

#[cfg(test)]
mod tests {
    use super::*;

    fn story(kind: StoryKind, artist: &str, category: Option<&str>, story_type: &str) -> Story {
        Story {
            kind,
            title: "T".into(),
            artist: artist.into(),
            url: "https://x.bandcamp.com/album/t".into(),
            item: ItemKind::Album,
            art_url: None,
            category: category.map(str::to_string),
            date: None,
            story_type: story_type.into(),
        }
    }

    #[test]
    fn the_sub_line_says_why_a_story_is_there() {
        assert_eq!(story_sub(&story(StoryKind::Release, "Noah", None, "nr")), "Noah · Nouvelle sortie");
        assert_eq!(story_sub(&story(StoryKind::Suggestion, "Ana", Some("ambient"), "")), "Ana · Suggéré dans « ambient »");
        assert_eq!(story_sub(&story(StoryKind::Suggestion, "", None, "")), "Suggestion");
        assert_eq!(story_sub(&story(StoryKind::Other, "Bob", None, "np")), "Bob · Autre activité (np)");
    }

    const URL: &str = "https://x.bandcamp.com/album/t";

    /// Table avec le lieu de l'artiste de `URL` et les tags de `URL`.
    fn locs(place: Option<&str>, tags: Option<&str>) -> LocFilter {
        let key = locations::artist_key(URL).unwrap();
        let map = place.map(|p| (key, (p.to_string(), text::fold(p)))).into_iter().collect();
        let tags = tags.map(|t| (URL.to_string(), text::fold(t))).into_iter().collect();
        LocFilter::new(map, tags)
    }

    /// Requêtes de filtre (le texte est passé par `fold`, comme le fait la saisie).
    fn queries(kind: FeedFilter, words: &str, place: &str, tag: &str) -> FeedQueries {
        let q = FeedQueries::new();
        q.kind.set(kind);
        *q.words.borrow_mut() = text::fold(words);
        *q.place.borrow_mut() = text::fold(place);
        *q.tag.borrow_mut() = text::fold(tag);
        q
    }

    #[test]
    fn search_place_and_tag_combine_with_the_kind_filter() {
        let m = FeedMeta::of(&story(StoryKind::Suggestion, "Zoé", Some("ambient"), "df"));
        let l = locs(Some("Paris, France"), Some("Ambient Drone"));
        assert!(story_matches(&m, &queries(FeedFilter::All, "", "", ""), &l));
        assert!(story_matches(&m, &queries(FeedFilter::Suggestions, "zoe ambient", "paris", "drone"), &l), "accents et catégorie");
        assert!(!story_matches(&m, &queries(FeedFilter::Releases, "", "", ""), &l));
        assert!(!story_matches(&m, &queries(FeedFilter::All, "lune", "", ""), &l));
        assert!(!story_matches(&m, &queries(FeedFilter::All, "", "berlin", ""), &l));
        assert!(!story_matches(&m, &queries(FeedFilter::All, "", "", "jazz"), &l));
    }

    #[test]
    fn place_and_tag_filters_wait_for_the_background_readers() {
        let m = FeedMeta::of(&story(StoryKind::Release, "Zoé", None, "nr"));
        let unknown = locs(None, None);
        assert!(story_matches(&m, &queries(FeedFilter::All, "", "", ""), &unknown));
        assert!(!story_matches(&m, &queries(FeedFilter::All, "", "paris", ""), &unknown));
        assert!(!story_matches(&m, &queries(FeedFilter::All, "", "", "drone"), &unknown));
    }

    #[test]
    fn the_filter_keeps_the_right_kinds() {
        assert!(FeedFilter::All.keeps(StoryKind::Other));
        assert!(FeedFilter::Releases.keeps(StoryKind::Release) && !FeedFilter::Releases.keeps(StoryKind::Suggestion));
        assert!(FeedFilter::Suggestions.keeps(StoryKind::Suggestion) && !FeedFilter::Suggestions.keeps(StoryKind::Other));
    }
}
