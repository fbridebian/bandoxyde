//! Onglet Flux (lecture seule) : nouvelles sorties des artistes suivis et suggestions (« suggéré dans la catégorie … »), tirées du flux du
//! compte. Les lignes, leur ▶ et leur menu contextuel sont ceux de l'Explorer (`build_result_factory`) ; les histoires sont gardées en
//! mémoire (`FeedView::stories`) et le filtre « Tout / Sorties / Suggestions » reconstruit simplement les lignes affichées.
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

/// Onglet « Flux ».
pub(crate) struct FeedView {
    /// « login » (connexion requise) ou « content ».
    pub(crate) root: gtk::Stack,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) more_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    /// Boutons du filtre, avec leur valeur.
    pub(crate) filter_btns: Vec<(FeedFilter, gtk::ToggleButton)>,
    /// Lignes affichées (`ExplorerRow`, celles de l'Explorer) : les histoires qui passent le filtre.
    pub(crate) store: gtk::gio::ListStore,
    pub(crate) view: gtk::ListView,
    /// Action du bouton ▶ des lignes et menu contextuel : posés après coup par `wire_feed`.
    pub(crate) play_row: PlayRow,
    pub(crate) row_menu: RowMenu,
    /// Toutes les histoires lues, filtre ou non (sans doublon : même page et même nature).
    stories: RefCell<Vec<Story>>,
    filter: Cell<FeedFilter>,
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
    /// Adresse de la ligne `pos` (clic sur une ligne).
    pub(crate) fn url_at(&self, pos: u32) -> Option<String> {
        let obj = self.store.item(pos).and_downcast::<glib::BoxedAnyObject>()?;
        let url = obj.borrow::<ExplorerRow>().url.clone();
        Some(url)
    }

    /// `older_than` de la page suivante, s'il y en a une.
    pub(crate) fn next_token(&self) -> Option<i64> {
        self.next.get()
    }

    /// Reconstruit les lignes affichées d'après le filtre courant.
    fn render(&self) {
        let filter = self.filter.get();
        let rows = wrap(self.stories.borrow().iter().filter(|s| filter.keeps(s.kind)).map(row_of));
        self.store.splice(0, self.store.n_items(), &rows);
    }

    /// Change le filtre (Tout / Sorties / Suggestions).
    pub(crate) fn set_filter(&self, filter: FeedFilter) {
        self.filter.set(filter);
        self.render();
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
        if append {
            let filter = self.filter.get();
            let rows = wrap(fresh.iter().filter(|s| filter.keeps(s.kind)).map(row_of));
            self.store.splice(self.store.n_items(), 0, &rows);
            self.stories.borrow_mut().extend(fresh);
        } else {
            *self.stories.borrow_mut() = fresh;
            self.render();
        }
        self.update_status();
    }

    /// Vide la page (déconnexion, autre compte) et écarte toute lecture en cours.
    pub(crate) fn clear(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.stories.borrow_mut().clear();
        self.store.remove_all();
        self.next.set(None);
        self.skipped.set(0);
        self.loaded.set(false);
        self.more_btn.set_visible(false);
        self.set_loading(false);
    }

    /// Texte d'état : nombre d'histoires (affichées sur total), lecture en cours, entrées non reconnues.
    pub(crate) fn update_status(&self) {
        let total = self.stories.borrow().len();
        let shown = self.store.n_items() as usize;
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
        if self.skipped.get() > 0 {
            text.push_str(&format!(" · {} entrée(s) non reconnue(s), voir « bandoxyde feed --raw »", self.skipped.get()));
        }
        self.status.set_tooltip_text(Some(&text));
        self.status.set_label(&text);
    }
}

/// Construit la page : filtre et ↻ en haut, état, liste des histoires, « Charger plus », et la page « connexion requise »
/// (`on_login` est appelé par son bouton).
pub(crate) fn build_feed_page(covers: Rc<CoverCache>, on_login: impl Fn() + 'static) -> Rc<FeedView> {
    let login_page = build_login_page("Connecte-toi à Bandcamp pour afficher ton flux : nouvelles sorties et suggestions.", on_login);
    let row_menu: RowMenu = Rc::new(RefCell::new(None));
    let play_row: PlayRow = Rc::new(RefCell::new(None));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let factory = build_result_factory(&covers, &row_menu, &play_row);
    let view = gtk::ListView::new(Some(gtk::NoSelection::new(Some(store.clone()))), Some(factory));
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

    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Relire le flux depuis Bandcamp"));
    let status = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    top.append(&bar);
    top.append(&status);
    top.append(&refresh_btn);
    let more_btn = gtk::Button::with_label("Charger plus");
    more_btn.add_css_class("flat");
    more_btn.set_halign(gtk::Align::Center);
    more_btn.set_visible(false);
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();
    scrolled.add_css_class("card");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&scrolled);
    col.append(&more_btn);
    let clamp =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();

    let root = gtk::Stack::new();
    root.add_named(&login_page, Some("login"));
    root.add_named(&clamp, Some("content"));
    root.set_visible_child_name("login");
    Rc::new(FeedView {
        root,
        refresh_btn,
        more_btn,
        status,
        filter_btns,
        store,
        view,
        play_row,
        row_menu,
        stories: RefCell::new(vec![]),
        filter: Cell::new(FeedFilter::All),
        next: Cell::new(None),
        skipped: Cell::new(0),
        loading: Cell::new(false),
        loaded: Cell::new(false),
        generation: Cell::new(0),
    })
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

    #[test]
    fn the_filter_keeps_the_right_kinds() {
        assert!(FeedFilter::All.keeps(StoryKind::Other));
        assert!(FeedFilter::Releases.keeps(StoryKind::Release) && !FeedFilter::Releases.keeps(StoryKind::Suggestion));
        assert!(FeedFilter::Suggestions.keeps(StoryKind::Suggestion) && !FeedFilter::Suggestions.keeps(StoryKind::Other));
    }
}
