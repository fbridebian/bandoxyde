use super::*;

#[test]
fn adresses_de_page_uniques_sans_doublons_ni_bruit() {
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

fn parse_tracks(html: &str) -> Result<Vec<Track>> {
    parse_album(html, "").map(|a| a.tracks)
}

#[test]
fn analyse_d_une_page_type() {
    let html = r#"<html><head><script type="text/javascript"
        data-tralbum="{&quot;artist&quot;:&quot;Test Band&quot;,&quot;current&quot;:{&quot;title&quot;:&quot;Mon Album&quot;},
        &quot;trackinfo&quot;:[
          {&quot;title&quot;:&quot;Un&quot;,&quot;track_num&quot;:1,&quot;duration&quot;:61.5,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t.bcbits.com/a&quot;}},
          {&quot;title&quot;:&quot;Deux (achat seul)&quot;,&quot;track_num&quot;:2,&quot;duration&quot;:90.0,&quot;file&quot;:null}
        ]}"></script></head></html>"#;
    let t = parse_tracks(html).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].title, "Un");
    assert_eq!(t[0].artist, "Test Band");
    assert_eq!(t[0].album, "Mon Album");
    assert_eq!(t[0].stream_url, "https://t.bcbits.com/a");
}

#[test]
fn meilleure_qualite_preferee() {
    let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;T&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t/128&quot;,&quot;mp3-v0&quot;:&quot;https://t/v0&quot;}}]}"></script>"#;
    let t = parse_tracks(html).unwrap();
    assert_eq!((t[0].quality.as_str(), t[0].stream_url.as_str()), ("mp3-v0", "https://t/v0"));
}

#[test]
fn flux_non_https_ecartes() {
    // La meilleure qualité est en http:// : on retombe sur la suivante, en https.
    let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;T&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t/128&quot;,&quot;mp3-v0&quot;:&quot;http://192.168.0.1/v0&quot;}}]}"></script>"#;
    let t = parse_tracks(html).unwrap();
    assert_eq!((t[0].quality.as_str(), t[0].stream_url.as_str()), ("mp3-128", "https://t/128"));
    // Aucun flux en https : le morceau n'est pas écoutable, la page n'a plus de piste.
    let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;T&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;http://t/128&quot;}},{&quot;title&quot;:&quot;U&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;file:///etc/passwd&quot;}}]}"></script>"#;
    assert!(parse_tracks(html).is_err());
}

const ALBUM_PAGE: &str = r#"<html><head>
    <meta property="og:image" content="https://f4.bcbits.com/img/a123_10.jpg">
    <script type="application/ld+json">{"@type":"MusicAlbum","datePublished":"08 Mar 2024 00:00:00 GMT",
      "image":"https://f4.bcbits.com/img/a999_5.jpg","keywords":["ambient","drone"," experimental "]}</script>
    <script data-tralbum="{&quot;artist&quot;:&quot;Noah&quot;,&quot;art_id&quot;:456,&quot;album_url&quot;:&quot;/album/lacunae&quot;,
      &quot;current&quot;:{&quot;title&quot;:&quot;Lacunae&quot;,&quot;release_date&quot;:&quot;01 Feb 2023 00:00:00 GMT&quot;,
        &quot;about&quot;:&quot;Un album calme.&quot;,&quot;credits&quot;:null,&quot;art_id&quot;:123},
      &quot;trackinfo&quot;:[
        {&quot;title&quot;:&quot;Un&quot;,&quot;track_num&quot;:1,&quot;duration&quot;:120.0,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t/a&quot;}},
        {&quot;title&quot;:&quot;Deux&quot;,&quot;track_num&quot;:2,&quot;duration&quot;:1000.0,&quot;file&quot;:null}]}"></script></head></html>"#;

#[test]
fn tralbum_json_lit_l_attribut_une_fois_pour_tous_les_appelants() {
    let v: serde_json::Value = tralbum_json(ALBUM_PAGE).unwrap();
    assert_eq!(v["artist"], "Noah");
    let absent = tralbum_json::<serde_json::Value>("<html></html>").unwrap_err();
    assert!(format!("{absent:#}").contains("introuvables"));
    let broken = tralbum_json::<serde_json::Value>(r#"<script data-tralbum="{oups"></script>"#).unwrap_err();
    assert!(format!("{broken:#}").contains("JSON data-tralbum invalide"));
}

#[test]
fn infos_d_album_completes() {
    let a = parse_album(ALBUM_PAGE, "https://noah390.bandcamp.com/album/lacunae").unwrap();
    let i = &a.info;
    assert_eq!((i.title.as_str(), i.artist.as_str()), ("Lacunae", "Noah"));
    assert_eq!(i.release, Some(Release { day: 1, month: 2, year: 2023 })); // current.release_date prioritaire
    assert_eq!(i.tags, vec!["ambient", "drone", "experimental"]);
    assert_eq!(i.about.as_deref(), Some("Un album calme."));
    assert_eq!(i.credits, None);
    assert_eq!(i.art_url.as_deref(), Some("https://f4.bcbits.com/img/a123_10.jpg")); // og:image prioritaire
    assert_eq!(i.page_album_url.as_deref(), Some("https://noah390.bandcamp.com/album/lacunae")); // rendu absolu
    assert_eq!(i.track_count, 2); // y compris le morceau non écoutable
    assert_eq!(a.tracks.len(), 1);
    assert_eq!(i.meta_line(), "1er février 2023 · 2 pistes · 19 min");
}

#[test]
fn infos_d_album_degradees_sans_erreur() {
    // Aucune méta, aucun ld+json, champs de types inattendus : la lecture doit rester possible.
    let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;current&quot;:{&quot;title&quot;:&quot;T&quot;,&quot;release_date&quot;:12345,&quot;about&quot;:[1],&quot;art_id&quot;:&quot;77&quot;},
      &quot;trackinfo&quot;:[{&quot;title&quot;:&quot;x&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t/u&quot;}}]}"></script>"#;
    let a = parse_album(html, "").unwrap();
    assert_eq!(a.info.release, None);
    assert_eq!(a.info.about, None);
    assert!(a.info.tags.is_empty());
    assert_eq!(a.info.art_url.as_deref(), Some("https://f4.bcbits.com/img/a77_16.jpg")); // repli sur art_id
    assert_eq!(a.info.meta_line(), "1 piste");
}

#[test]
fn date_en_francais_sans_panique_si_mois_invalide() {
    // Un cache disque édité à la main ne doit jamais faire planter l'UI.
    assert_eq!(Release { day: 1, month: 0, year: 2024 }.french(), "1er ? 2024");
    assert_eq!(Release { day: 5, month: 13, year: 2024 }.french(), "5 ? 2024");
    assert_eq!(Release { day: 8, month: 3, year: 2024 }.french(), "8 mars 2024");
}

#[test]
fn analyse_de_la_date_de_sortie() {
    assert_eq!(parse_release("08 Mar 2024 00:00:00 GMT"), Some(Release { day: 8, month: 3, year: 2024 }));
    assert_eq!(parse_release("2021-12-31T00:00:00Z"), Some(Release { day: 31, month: 12, year: 2021 }));
    assert_eq!(parse_release("31 Dec 2021").unwrap().french(), "31 décembre 2021");
    assert_eq!(parse_release("n'importe quoi"), None);
    assert_eq!(parse_release("45 Mar 2024 00:00:00 GMT"), None);
    assert_eq!(parse_release("éé"), None); // pas de panique sur de l'UTF-8
}

#[test]
fn description_ne_liste_que_les_noms() {
    let d = describe_keys(ALBUM_PAGE);
    assert!(d.contains("release_date") && d.contains("keywords") && d.contains("og:image : oui"));
    assert!(!d.contains("Lacunae") && !d.contains("Noah")); // jamais de valeurs
}

#[test]
fn donnees_absentes_donnent_une_erreur() {
    assert!(parse_tracks("<html></html>").is_err());
}
