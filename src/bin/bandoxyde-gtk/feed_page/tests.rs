use super::filter::story_matches;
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
        story_type: story_type.into(),
    }
}

#[test]
fn la_sous_ligne_dit_pourquoi_l_entree_est_la() {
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
fn recherche_lieu_et_tag_se_combinent_avec_le_filtre_de_type() {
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
fn filtres_lieu_et_tag_attendent_les_lecteurs_de_fond() {
    let m = FeedMeta::of(&story(StoryKind::Release, "Zoé", None, "nr"));
    let unknown = locs(None, None);
    assert!(story_matches(&m, &queries(FeedFilter::All, "", "", ""), &unknown));
    assert!(!story_matches(&m, &queries(FeedFilter::All, "", "paris", ""), &unknown));
    assert!(!story_matches(&m, &queries(FeedFilter::All, "", "", "drone"), &unknown));
}

#[test]
fn le_filtre_garde_les_bons_types() {
    assert!(FeedFilter::All.keeps(StoryKind::Other));
    assert!(FeedFilter::Releases.keeps(StoryKind::Release) && !FeedFilter::Releases.keeps(StoryKind::Suggestion));
    assert!(FeedFilter::Suggestions.keeps(StoryKind::Suggestion) && !FeedFilter::Suggestions.keeps(StoryKind::Other));
}
