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
fn the_subline_says_why_the_entry_is_there() {
    assert_eq!(story_sub(&story(StoryKind::Release, "Noah", None, "nr")), "Noah · New release");
    assert_eq!(story_sub(&story(StoryKind::Suggestion, "Ana", Some("ambient"), "")), "Ana · Suggested in “ambient”");
    assert_eq!(story_sub(&story(StoryKind::Suggestion, "", None, "")), "Suggestion");
    assert_eq!(story_sub(&story(StoryKind::Other, "Bob", None, "np")), "Bob · Other activity (np)");
}

#[test]
fn the_status_counts_the_stories_of_each_kind() {
    let release = story(StoryKind::Release, "A", None, "nr");
    let suggestion = story(StoryKind::Suggestion, "B", Some("ambient"), "df");
    let other = story(StoryKind::Other, "C", None, "np");
    let many = |n: usize, s: &Story| vec![s.clone(); n];
    assert_eq!(kind_counts(&[]), "");
    assert_eq!(kind_counts(&many(1, &release)), "1 release");
    assert_eq!(kind_counts(&many(30, &release)), "30 releases");
    let mixed: Vec<Story> = [many(30, &release), many(12, &suggestion)].concat();
    assert_eq!(kind_counts(&mixed), "30 releases, 12 suggestions");
    let only_suggestions = many(2, &suggestion);
    assert_eq!(kind_counts(&only_suggestions), "2 suggestions", "a kind with no story is left out");
    let all: Vec<Story> = [many(1, &release), many(1, &suggestion), many(3, &other)].concat();
    assert_eq!(kind_counts(&all), "1 release, 1 suggestion, 3 other");
}

const URL: &str = "https://x.bandcamp.com/album/t";

/// Table with the location of `URL`'s artist and the tags of `URL`.
fn locs(place: Option<&str>, tags: Option<&str>) -> LocFilter {
    let key = locations::artist_key(URL).unwrap();
    let map = place.map(|p| (key, (p.to_string(), text::fold(p)))).into_iter().collect();
    let tags = tags.map(|t| (URL.to_string(), text::fold(t))).into_iter().collect();
    LocFilter::new(map, tags)
}

/// Filter queries (the text is passed through `fold`, as typing does).
fn queries(kind: FeedFilter, words: &str, place: &str, tag: &str) -> FeedQueries {
    let q = FeedQueries::new();
    q.kind.set(kind);
    *q.words.borrow_mut() = text::fold(words);
    *q.place.borrow_mut() = text::fold(place);
    *q.tag.borrow_mut() = text::fold(tag);
    q
}

#[test]
fn search_location_and_tag_combine_with_the_type_filter() {
    let m = FeedMeta::of(&story(StoryKind::Suggestion, "Zoé", Some("ambient"), "df"));
    let l = locs(Some("Paris, France"), Some("Ambient Drone"));
    assert!(story_matches(&m, &queries(FeedFilter::All, "", "", ""), &l));
    assert!(story_matches(&m, &queries(FeedFilter::Suggestions, "zoe ambient", "paris", "drone"), &l), "accents and category");
    assert!(!story_matches(&m, &queries(FeedFilter::Releases, "", "", ""), &l));
    assert!(!story_matches(&m, &queries(FeedFilter::All, "lune", "", ""), &l));
    assert!(!story_matches(&m, &queries(FeedFilter::All, "", "berlin", ""), &l));
    assert!(!story_matches(&m, &queries(FeedFilter::All, "", "", "jazz"), &l));
}

#[test]
fn location_and_tag_filters_wait_for_the_background_readers() {
    let m = FeedMeta::of(&story(StoryKind::Release, "Zoé", None, "nr"));
    let unknown = locs(None, None);
    assert!(story_matches(&m, &queries(FeedFilter::All, "", "", ""), &unknown));
    assert!(!story_matches(&m, &queries(FeedFilter::All, "", "paris", ""), &unknown));
    assert!(!story_matches(&m, &queries(FeedFilter::All, "", "", "drone"), &unknown));
}

#[test]
fn the_filter_keeps_the_right_types() {
    assert!(FeedFilter::All.keeps(StoryKind::Other));
    assert!(FeedFilter::Releases.keeps(StoryKind::Release) && !FeedFilter::Releases.keeps(StoryKind::Suggestion));
    assert!(FeedFilter::Suggestions.keeps(StoryKind::Suggestion) && !FeedFilter::Suggestions.keeps(StoryKind::Other));
}
