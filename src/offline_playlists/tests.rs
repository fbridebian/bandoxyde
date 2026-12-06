//! Tests des playlists locales (fichier JSON dans un dossier temporaire ; les tests réseau sont `#[ignore]`).

use super::ops::{add_entry_in, create_in, get_in, move_entry_in, move_playlist_in, remove_entry_in, remove_playlist_in, rename_in};
use super::resolve::{assemble, entry_from_url, load_as_album_in};
use super::*;
use crate::bandcamp::{Album, AlbumInfo, Release, Track};

fn temp_base() -> PathBuf {
    let d = std::env::temp_dir().join(format!("bandoxyde-test-local-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

fn entry(url: &str) -> LocalEntry {
    LocalEntry {
        kind: bandcamp::page_kind(url).unwrap(),
        url: url.to_string(),
        title: "Titre".into(),
        artist: "Artiste".into(),
        art_url: None,
        album_url: None,
    }
}

#[test]
fn album_urls_prefere_l_album_d_une_piste() {
    let album = entry("https://a.bandcamp.com/album/x");
    let in_album = LocalEntry { album_url: Some("https://a.bandcamp.com/album/x".into()), ..entry("https://a.bandcamp.com/track/t1") };
    let single = entry("https://b.bandcamp.com/track/s");
    let got = album_urls(&[album, in_album, single]);
    assert_eq!(got, ["https://a.bandcamp.com/album/x", "https://b.bandcamp.com/track/s"]);
}

/// Plusieurs threads ajoutent en même temps : aucune entrée ne doit se perdre (cycle lire/modifier/écrire verrouillé).
#[test]
fn ajouts_concurrents_ne_perdent_rien() {
    let base = std::env::temp_dir().join(format!("bandoxyde-test-local-concurrent-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    create_in(&base, "p").unwrap();
    std::thread::scope(|s| {
        for i in 0..16 {
            let base = &base;
            s.spawn(move || {
                add_entry_in(base, "p", entry(&format!("https://a.bandcamp.com/album/x{i}")), true).unwrap();
            });
        }
    });
    assert_eq!(load_in(&base).unwrap().playlists[0].entries.len(), 16);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn crud_aller_retour() {
    let base = temp_base();
    // Base vide au départ.
    assert!(load_in(&base).unwrap().playlists.is_empty());

    create_in(&base, "faves").unwrap();
    assert!(create_in(&base, "faves").is_err()); // doublon refusé
    assert!(create_in(&base, "  ").is_err()); // nom vide refusé

    // add sans create_if_missing sur une playlist inconnue
    assert!(add_entry_in(&base, "nope", entry("https://a.bandcamp.com/album/x"), false).is_err());
    // avec create_if_missing : la playlist est créée à la volée
    assert!(add_entry_in(&base, "faves", entry("https://a.bandcamp.com/album/x"), true).unwrap());
    // même URL : pas de doublon
    assert!(!add_entry_in(&base, "faves", entry("https://a.bandcamp.com/album/x"), true).unwrap());
    assert!(add_entry_in(&base, "faves", entry("https://a.bandcamp.com/track/y"), true).unwrap());

    let db = load_in(&base).unwrap();
    assert_eq!(db.playlists.len(), 1);
    assert_eq!(db.playlists[0].entries.len(), 2);
    assert_eq!(db.playlists[0].entries[1].kind, ItemKind::Track);

    // Fichier en 0600.
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::metadata(db_path_in(&base)).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);

    // Suppression par numéro (1-based) puis par URL.
    assert!(remove_entry_in(&base, "faves", "#1").unwrap());
    assert!(remove_entry_in(&base, "faves", "https://a.bandcamp.com/track/y").unwrap());
    assert!(!remove_entry_in(&base, "faves", "https://a.bandcamp.com/track/zzz").unwrap());
    assert!(load_in(&base).unwrap().playlists[0].entries.is_empty());

    assert!(get_in(&base, "faves").unwrap().name == "faves");
    assert!(get_in(&base, "absente").is_err());

    // renommage
    rename_in(&base, "faves", "mes favoris").unwrap();
    assert!(get_in(&base, "faves").is_err());
    assert_eq!(get_in(&base, "mes favoris").unwrap().name, "mes favoris");
    assert!(rename_in(&base, "mes favoris", "mes favoris").is_ok()); // identique = no-op
    assert!(rename_in(&base, "absente", "x").is_err());
    create_in(&base, "deja-la").unwrap();
    assert!(rename_in(&base, "mes favoris", "deja-la").is_err()); // nom pris

    assert!(remove_playlist_in(&base, "mes favoris").unwrap());
    assert!(!remove_playlist_in(&base, "mes favoris").unwrap());
    assert!(remove_playlist_in(&base, "deja-la").unwrap());
    assert!(load_in(&base).unwrap().playlists.is_empty());

    // Réordonnancement : entrées d'une playlist, puis playlists elles-mêmes.
    create_in(&base, "p1").unwrap();
    create_in(&base, "p2").unwrap();
    add_entry_in(&base, "p1", entry("https://a.bandcamp.com/album/a"), true).unwrap();
    add_entry_in(&base, "p1", entry("https://a.bandcamp.com/album/b"), true).unwrap();
    add_entry_in(&base, "p1", entry("https://a.bandcamp.com/album/c"), true).unwrap();
    // entrée : haut/bas par n° et par URL, butées
    assert_eq!(move_entry_in(&base, "p1", "3", MoveDir::Up).unwrap(), Some(1));
    assert_eq!(move_entry_in(&base, "p1", "https://a.bandcamp.com/album/c", MoveDir::Down).unwrap(), Some(2));
    assert_eq!(move_entry_in(&base, "p1", "1", MoveDir::Up).unwrap(), Some(0)); // butée haut
    assert_eq!(move_entry_in(&base, "p1", "3", MoveDir::Down).unwrap(), Some(2)); // butée bas
    assert!(move_entry_in(&base, "p1", "99", MoveDir::Up).unwrap().is_none());
    assert!(move_entry_in(&base, "absente", "1", MoveDir::Up).unwrap().is_none());
    let p1 = get_in(&base, "p1").unwrap();
    let urls: Vec<&str> = p1.entries.iter().map(|e| e.url.as_str()).collect();
    assert_eq!(urls, ["https://a.bandcamp.com/album/a", "https://a.bandcamp.com/album/b", "https://a.bandcamp.com/album/c"]);
    // playlists : p2 monte au-dessus de p1
    assert_eq!(move_playlist_in(&base, "p2", MoveDir::Up).unwrap(), Some(0));
    assert_eq!(load_in(&base).unwrap().playlists[0].name, "p2");
    assert_eq!(move_playlist_in(&base, "p2", MoveDir::Up).unwrap(), Some(0)); // butée
    assert!(move_playlist_in(&base, "absente", MoveDir::Down).unwrap().is_none());
    remove_playlist_in(&base, "p1").unwrap();
    remove_playlist_in(&base, "p2").unwrap();

    // Fichier illisible = erreur, jamais écrasé silencieusement.
    fs::write(db_path_in(&base), b"pas du json").unwrap();
    assert!(load_in(&base).is_err());
    let _ = fs::remove_dir_all(&base);
}

fn track(title: &str) -> Track {
    Track {
        number: 0,
        title: title.into(),
        artist: "A".into(),
        album: "Al".into(),
        duration_secs: 60.0,
        stream_url: "https://t4.bcbits.com/stream/x".into(),
        quality: "mp3-128".into(),
        url: None,
        art_url: Some("https://f4.bcbits.com/img/a1_9.jpg".into()),
        album_url: None,
        local_file: None,
    }
}

fn album(tracks: Vec<Track>) -> Album {
    Album {
        info: AlbumInfo {
            url: "https://a.bandcamp.com/album/x".into(),
            title: "Al".into(),
            artist: "A".into(),
            release: Some(Release { day: 1, month: 2, year: 2023 }),
            tags: vec![],
            about: None,
            credits: None,
            art_url: Some("https://f4.bcbits.com/img/a1_10.jpg".into()),
            page_album_url: None,
            track_count: tracks.len(),
            duration_secs: 60.0 * tracks.len() as f64,
        },
        tracks,
    }
}

#[test]
fn assemblage_d_une_playlist() {
    let pl = LocalPlaylist {
        name: "mix".into(),
        entries: vec![
            LocalEntry {
                kind: ItemKind::Album,
                url: "https://a.bandcamp.com/album/x".into(),
                title: "Al".into(),
                artist: "A".into(),
                art_url: None,
                album_url: None,
            },
            LocalEntry {
                kind: ItemKind::Track,
                url: "https://a.bandcamp.com/track/y".into(),
                title: "T2".into(),
                artist: "B".into(),
                art_url: None,
                album_url: Some("https://a.bandcamp.com/album/z".into()),
            },
        ],
        created_at: 0,
    };
    let resolved = vec![(&pl.entries[0], Ok(album(vec![track("T1"), track("T2")]))), (&pl.entries[1], Ok(album(vec![track("T3")])))];
    let a = assemble(&pl, &resolved).unwrap();
    assert_eq!(a.info.title, "mix");
    assert_eq!(a.info.artist, "Playlist locale");
    assert_eq!(a.tracks.len(), 3);
    assert_eq!(a.tracks[0].number, 1);
    assert_eq!(a.tracks[2].number, 3);
    // album_url propagé depuis l'entrée (page de l'album, ou album d'origine du morceau)
    assert_eq!(a.tracks[0].album_url.as_deref(), Some("https://a.bandcamp.com/album/x"));
    assert_eq!(a.tracks[2].album_url.as_deref(), Some("https://a.bandcamp.com/album/z"));
    assert_eq!(a.info.track_count, 3);
    assert!(a.info.meta_line().contains("3 pistes"));

    // Une entrée en échec ne bloque pas les autres, mais est signalée.
    let mixed = vec![(&pl.entries[0], Err(anyhow::anyhow!("réseau"))), (&pl.entries[1], Ok(album(vec![track("T3")])))];
    let a = assemble(&pl, &mixed).unwrap();
    assert_eq!(a.tracks.len(), 1);
    assert!(a.info.about.as_deref().unwrap_or("").contains("en échec"));

    // Tout en échec = erreur ; playlist vide = erreur.
    let bad = vec![(&pl.entries[0], Err(anyhow::anyhow!("réseau")))];
    assert!(assemble(&pl, &bad).is_err());
    let empty = LocalPlaylist { name: "v".into(), entries: vec![], created_at: 0 };
    assert!(assemble(&empty, &[]).is_err());
}

#[test]
#[ignore = "réseau : cargo test -- --ignored"]
fn reseau_chargement_d_une_playlist_locale() {
    // Réseau requis (ignoré par défaut) : résolution parallèle d'une playlist locale.
    let base = temp_base();
    create_in(&base, "mix").unwrap();
    add_entry_in(&base, "mix", entry_from_url("https://noah390.bandcamp.com/track/lacunae", None).unwrap(), true).unwrap();
    add_entry_in(&base, "mix", entry_from_url("https://noah390.bandcamp.com/album/lacunae", None).unwrap(), true).unwrap();
    let a = load_as_album_in(&base, "mix", None).unwrap();
    assert!(a.tracks.len() >= 2);
    assert_eq!(a.info.title, "mix");
    assert!(a.tracks.iter().all(|t| t.album_url.is_some()));
    assert!(a.tracks.iter().all(|t| t.stream_url.starts_with("https://")));
    let _ = fs::remove_dir_all(&base);
}

#[test]
#[ignore = "réseau : cargo test -- --ignored"]
fn reseau_entree_depuis_une_adresse() {
    // Réseau requis (ignoré par défaut) : page de morceau connue (publique).
    // Morceau rattaché à un album : album_url résolu en absolu.
    let e = entry_from_url("https://noah390.bandcamp.com/track/lacunae", None).unwrap();
    assert_eq!(e.kind, ItemKind::Track);
    assert_eq!(e.title, "Lacunae");
    assert_eq!(e.artist, "Noah");
    assert!(e.art_url.is_some());
    assert_eq!(e.album_url.as_deref(), Some("https://noah390.bandcamp.com/album/lacunae"));
    // Single (pas d'album) : album_url absent, l'entrée reste valide.
    let e = entry_from_url("https://zzward.bandcamp.com/track/forget-about-us", None).unwrap();
    assert_eq!(e.kind, ItemKind::Track);
    assert_eq!(e.title, "Forget About Us");
    assert_eq!(e.album_url, None);
    // Une URL de playlist n'est pas une entrée valide ; hors bandcamp = refusé.
    assert!(entry_from_url("https://bandcamp.com/dan2bit/playlist/red-hat-signers", None).is_err());
    assert!(entry_from_url("https://example.com/track/x", None).is_err());
}

/// Le fichier des playlists garde le genre d'une entrée en toutes lettres (`"track"`, `"album"`) : le format n'a pas changé.
#[test]
fn format_json_du_genre_d_entree() {
    let json = r#"{"kind":"track","url":"https://a.bandcamp.com/track/t","title":"T","artist":"A"}"#;
    let e: LocalEntry = serde_json::from_str(json).unwrap();
    assert_eq!(e.kind, ItemKind::Track);
    assert!(serde_json::to_string(&e).unwrap().contains(r#""kind":"track""#));
    let album = LocalEntry { kind: ItemKind::Album, ..e };
    assert!(serde_json::to_string(&album).unwrap().contains(r#""kind":"album""#));
    // Un genre inconnu est refusé, comme avec l'ancien `EntryKind`.
    let bad = r#"{"kind":"artist","url":"u","title":"T","artist":"A"}"#;
    assert!(serde_json::from_str::<LocalEntry>(bad).is_err());
}
