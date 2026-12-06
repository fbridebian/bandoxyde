//! Filtres de l'onglet Flux : la barre « Tout / Sorties / Suggestions » (`FeedFilter`), les requêtes lues à chaque évaluation
//! (`FeedQueries`), ce que le filtre sait de chaque histoire (`FeedMeta`, `MetaTable`) et le filtre du store (`build_filter`).
//! Aucun widget ici hormis `gtk::CustomFilter` ; la vue et ses lignes sont dans `mod.rs`.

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
    pub(super) fn keeps(self, kind: StoryKind) -> bool {
        match self {
            FeedFilter::All => true,
            FeedFilter::Releases => kind == StoryKind::Release,
            FeedFilter::Suggestions => kind == StoryKind::Suggestion,
        }
    }
}

/// Requêtes de filtre du Flux, lues à chaque évaluation du filtre (les trois textes sont déjà passés par `fold` ; vide = sans condition).
pub(super) struct FeedQueries {
    pub(super) kind: Cell<FeedFilter>,
    /// Recherche libre (titre, artiste, catégorie).
    pub(super) words: RefCell<String>,
    /// Lieu de l'artiste.
    pub(super) place: RefCell<String>,
    /// Tag de l'album.
    pub(super) tag: RefCell<String>,
}

impl FeedQueries {
    pub(super) fn new() -> Self {
        Self {
            kind: Cell::new(FeedFilter::All),
            words: RefCell::new(String::new()),
            place: RefCell::new(String::new()),
            tag: RefCell::new(String::new()),
        }
    }
}

/// Ce que les filtres savent d'une histoire, calculé une seule fois à son arrivée.
pub(super) struct FeedMeta {
    kind: StoryKind,
    /// Texte de recherche (titre, artiste, catégorie), passé par `fold`.
    hay: String,
    /// Adresse de la page de l'histoire : clé de ses tags.
    url: String,
    /// Clé de son artiste (`locations::artist_key`) : clé de son lieu ; `None` sans adresse exploitable.
    artist_key: Option<String>,
}

impl FeedMeta {
    pub(super) fn of(s: &Story) -> Self {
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
pub(super) type MetaTable = HashMap<String, Vec<(String, FeedMeta)>>;

/// Vrai si l'histoire passe le type, la recherche, le lieu et le tag demandés. Un lieu ou des tags pas encore lus ne correspondent pas
/// dès qu'un lieu ou un tag est demandé (comme dans Collection et Souhaits).
pub(super) fn story_matches(m: &FeedMeta, q: &FeedQueries, locs: &LocFilter) -> bool {
    q.kind.get().keeps(m.kind)
        && text::words_match(&m.hay, &q.words.borrow())
        && artist_location_matches(m.artist_key.as_deref(), &q.place.borrow(), locs)
        && url_tags_match(Some(m.url.as_str()), &q.tag.borrow(), locs)
}

/// Filtre du store : retrouve l'histoire de chaque ligne dans `meta`, puis `story_matches`. Une ligne inconnue de la table est gardée.
pub(super) fn build_filter(q: &Rc<FeedQueries>, meta: &Rc<RefCell<MetaTable>>, locs: &Rc<LocFilter>) -> gtk::CustomFilter {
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
