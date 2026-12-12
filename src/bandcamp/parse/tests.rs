use super::*;

#[test]
fn cover_address_built_from_an_identifier() {
    use serde_json::json;
    assert_eq!(art_url_from_id(&json!(123)).as_deref(), Some("https://f4.bcbits.com/img/a123_9.jpg"));
    assert_eq!(art_url_from_id(&json!("456")).as_deref(), Some("https://f4.bcbits.com/img/a456_9.jpg"));
    assert_eq!(art_url(&json!(7), ART_SIZE_FULL).as_deref(), Some("https://f4.bcbits.com/img/a7_16.jpg"));
    for bad in [json!(""), json!("x/../y"), json!("12a"), json!(null), json!(true)] {
        assert_eq!(art_url_from_id(&bad), None, "{bad}");
    }
}

#[test]
fn unique_page_addresses_without_duplicates_or_noise() {
    let urls = [
        "https://a.bandcamp.com/album/x",
        "https://a.bandcamp.com/album/x/",
        "https://a.bandcamp.com/album/x?from=embed",
        "",
        "https://b.bandcamp.com/track/y#t",
    ];
    let got = unique_page_urls(urls.iter().map(|s| s.to_string()));
    assert_eq!(got, ["https://a.bandcamp.com/album/x", "https://b.bandcamp.com/track/y"]);
}

#[test]
fn page_key_drops_query_fragment_and_trailing_slash() {
    assert_eq!(page_key("https://a.bandcamp.com/album/x"), "https://a.bandcamp.com/album/x");
    assert_eq!(page_key("https://a.bandcamp.com/album/x/"), "https://a.bandcamp.com/album/x");
    assert_eq!(page_key("https://a.bandcamp.com/album/x?from=embed#t"), "https://a.bandcamp.com/album/x");
    assert_eq!(page_key(""), "");
}

fn parse_tracks(html: &str) -> Result<Vec<Track>> {
    parse_album(html, "").map(|a| a.tracks)
}

#[test]
fn parsing_a_typical_page() {
    let html = r#"<html><head><script type="text/javascript"
        data-tralbum="{&quot;artist&quot;:&quot;Test Band&quot;,&quot;current&quot;:{&quot;title&quot;:&quot;My Album&quot;},
        &quot;trackinfo&quot;:[
          {&quot;title&quot;:&quot;One&quot;,&quot;track_num&quot;:1,&quot;duration&quot;:61.5,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t.bcbits.com/a&quot;}},
          {&quot;title&quot;:&quot;Two (purchase only)&quot;,&quot;track_num&quot;:2,&quot;duration&quot;:90.0,&quot;file&quot;:null}
        ]}"></script></head></html>"#;
    let t = parse_tracks(html).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].title, "One");
    assert_eq!(t[0].artist, "Test Band");
    assert_eq!(t[0].album, "My Album");
    assert_eq!(t[0].stream_url, "https://t.bcbits.com/a");
}

#[test]
fn best_quality_preferred() {
    let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;T&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t/128&quot;,&quot;mp3-v0&quot;:&quot;https://t/v0&quot;}}]}"></script>"#;
    let t = parse_tracks(html).unwrap();
    assert_eq!((t[0].quality.as_str(), t[0].stream_url.as_str()), ("mp3-v0", "https://t/v0"));
}

#[test]
fn non_https_streams_dropped() {
    // The best quality is over http://: fall back to the next one, over https.
    let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;T&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t/128&quot;,&quot;mp3-v0&quot;:&quot;http://192.168.0.1/v0&quot;}}]}"></script>"#;
    let t = parse_tracks(html).unwrap();
    assert_eq!((t[0].quality.as_str(), t[0].stream_url.as_str()), ("mp3-128", "https://t/128"));
    // No https stream: the track is not playable, the page has no track left.
    let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;T&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;http://t/128&quot;}},{&quot;title&quot;:&quot;U&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;file:///etc/passwd&quot;}}]}"></script>"#;
    assert!(parse_tracks(html).is_err());
}

const ALBUM_PAGE: &str = r#"<html><head>
    <meta property="og:image" content="https://f4.bcbits.com/img/a123_10.jpg">
    <script type="application/ld+json">{"@type":"MusicAlbum","datePublished":"08 Mar 2024 00:00:00 GMT",
      "image":"https://f4.bcbits.com/img/a999_5.jpg","keywords":["ambient","drone"," experimental "]}</script>
    <script data-tralbum="{&quot;artist&quot;:&quot;Noah&quot;,&quot;art_id&quot;:456,&quot;album_url&quot;:&quot;/album/lacunae&quot;,
      &quot;current&quot;:{&quot;title&quot;:&quot;Lacunae&quot;,&quot;release_date&quot;:&quot;01 Feb 2023 00:00:00 GMT&quot;,
        &quot;about&quot;:&quot;A quiet album.&quot;,&quot;credits&quot;:null,&quot;art_id&quot;:123},
      &quot;trackinfo&quot;:[
        {&quot;title&quot;:&quot;One&quot;,&quot;track_num&quot;:1,&quot;duration&quot;:120.0,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t/a&quot;}},
        {&quot;title&quot;:&quot;Deux&quot;,&quot;track_num&quot;:2,&quot;duration&quot;:1000.0,&quot;file&quot;:null}]}"></script></head></html>"#;

#[test]
fn tralbum_json_reads_the_attribute_once_for_all_callers() {
    let v: serde_json::Value = tralbum_json(ALBUM_PAGE).unwrap();
    assert_eq!(v["artist"], "Noah");
    let absent = tralbum_json::<serde_json::Value>("<html></html>").unwrap_err();
    assert!(format!("{absent:#}").contains("not found"));
    let broken = tralbum_json::<serde_json::Value>(r#"<script data-tralbum="{oups"></script>"#).unwrap_err();
    assert!(format!("{broken:#}").contains("invalid data-tralbum JSON"));
}

#[test]
fn full_album_info() {
    let a = parse_album(ALBUM_PAGE, "https://noah390.bandcamp.com/album/lacunae").unwrap();
    let i = &a.info;
    assert_eq!((i.title.as_str(), i.artist.as_str()), ("Lacunae", "Noah"));
    assert_eq!(i.release, Some(Release { day: 1, month: 2, year: 2023 })); // current.release_date prioritaire
    assert_eq!(i.tags, vec!["ambient", "drone", "experimental"]);
    assert_eq!(i.about.as_deref(), Some("A quiet album."));
    assert_eq!(i.credits, None);
    assert_eq!(i.art_url.as_deref(), Some("https://f4.bcbits.com/img/a123_10.jpg")); // og:image prioritaire
    assert_eq!(i.page_album_url.as_deref(), Some("https://noah390.bandcamp.com/album/lacunae")); // rendu absolu
    assert_eq!(i.track_count, 2); // including the non-playable track
    assert_eq!(a.tracks.len(), 1);
    assert_eq!(i.meta_line(), "February 1, 2023 · 2 tracks · 19 min");
}

#[test]
fn degraded_album_info_without_error() {
    // No meta, no ld+json, fields of unexpected types: reading must remain possible.
    let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;current&quot;:{&quot;title&quot;:&quot;T&quot;,&quot;release_date&quot;:12345,&quot;about&quot;:[1],&quot;art_id&quot;:&quot;77&quot;},
      &quot;trackinfo&quot;:[{&quot;title&quot;:&quot;x&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t/u&quot;}}]}"></script>"#;
    let a = parse_album(html, "").unwrap();
    assert_eq!(a.info.release, None);
    assert_eq!(a.info.about, None);
    assert!(a.info.tags.is_empty());
    assert_eq!(a.info.art_url.as_deref(), Some("https://f4.bcbits.com/img/a77_16.jpg")); // falls back to art_id
    assert_eq!(a.info.meta_line(), "1 track");
}

#[test]
fn long_date_without_panic_if_month_invalid() {
    // A hand-edited disk cache must never crash the UI.
    assert_eq!(Release { day: 1, month: 0, year: 2024 }.long_date(), "? 1, 2024");
    assert_eq!(Release { day: 5, month: 13, year: 2024 }.long_date(), "? 5, 2024");
    assert_eq!(Release { day: 8, month: 3, year: 2024 }.long_date(), "March 8, 2024");
}

#[test]
fn parsing_the_release_date() {
    assert_eq!(parse_release("08 Mar 2024 00:00:00 GMT"), Some(Release { day: 8, month: 3, year: 2024 }));
    assert_eq!(parse_release("2021-12-31T00:00:00Z"), Some(Release { day: 31, month: 12, year: 2021 }));
    assert_eq!(parse_release("31 Dec 2021").unwrap().long_date(), "December 31, 2021");
    assert_eq!(parse_release("gibberish"), None);
    assert_eq!(parse_release("45 Mar 2024 00:00:00 GMT"), None);
    assert_eq!(parse_release("éé"), None); // no panic on UTF-8
}

#[test]
fn description_lists_names_only() {
    let d = describe_keys(ALBUM_PAGE);
    assert!(d.contains("release_date") && d.contains("keywords") && d.contains("og:image: yes"));
    assert!(!d.contains("Lacunae") && !d.contains("Noah")); // never values
}

#[test]
fn missing_data_gives_an_error() {
    assert!(parse_tracks("<html></html>").is_err());
}
