//! Tests of the local playlists (JSON file in a temporary folder; the network tests are `#[ignore]`).

use super::ops::{
    add_entries_in, add_entry_in, create_in, get_in, move_entry_in, move_playlist_in, remove_entry_in, remove_playlist_in, rename_in,
};
use super::resolve::{assemble, entry_from_url, load_as_album_in};
use super::*;
use crate::bandcamp::{Album, AlbumInfo, Release, Track};

/// One folder per test (`name`): tests run in parallel in the same process, so a shared folder would be wiped by another one.
fn temp_base(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bandoxyde-test-local-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

fn entry(url: &str) -> LocalEntry {
    LocalEntry {
        kind: bandcamp::page_kind(url).unwrap(),
        url: url.to_string(),
        title: "Title".into(),
        artist: "Artist".into(),
        art_url: None,
        album_url: None,
    }
}

#[test]
fn album_urls_prefers_a_tracks_album() {
    let album = entry("https://a.bandcamp.com/album/x");
    let in_album = LocalEntry { album_url: Some("https://a.bandcamp.com/album/x".into()), ..entry("https://a.bandcamp.com/track/t1") };
    let single = entry("https://b.bandcamp.com/track/s");
    let got = album_urls(&[album, in_album, single]);
    assert_eq!(got, ["https://a.bandcamp.com/album/x", "https://b.bandcamp.com/track/s"]);
}

/// Several threads add at the same time: no entry must be lost (locked read/modify/write cycle).
#[test]
fn concurrent_additions_lose_nothing() {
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
fn crud_round_trip() {
    let base = temp_base("crud");
    // Empty base at the start.
    assert!(load_in(&base).unwrap().playlists.is_empty());

    create_in(&base, "faves").unwrap();
    assert!(create_in(&base, "faves").is_err()); // duplicate refused
    assert!(create_in(&base, "  ").is_err()); // empty name refused

    // add without create_if_missing on an unknown playlist
    assert!(add_entry_in(&base, "nope", entry("https://a.bandcamp.com/album/x"), false).is_err());
    // with create_if_missing: the playlist is created on the fly
    assert!(add_entry_in(&base, "faves", entry("https://a.bandcamp.com/album/x"), true).unwrap());
    // same URL: no duplicate
    assert!(!add_entry_in(&base, "faves", entry("https://a.bandcamp.com/album/x"), true).unwrap());
    assert!(add_entry_in(&base, "faves", entry("https://a.bandcamp.com/track/y"), true).unwrap());

    let db = load_in(&base).unwrap();
    assert_eq!(db.playlists.len(), 1);
    assert_eq!(db.playlists[0].entries.len(), 2);
    assert_eq!(db.playlists[0].entries[1].kind, ItemKind::Track);

    // File in 0600.
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::metadata(db_path_in(&base)).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);

    // Removal by number (1-based) then by URL.
    assert!(remove_entry_in(&base, "faves", "#1").unwrap());
    assert!(remove_entry_in(&base, "faves", "https://a.bandcamp.com/track/y").unwrap());
    assert!(!remove_entry_in(&base, "faves", "https://a.bandcamp.com/track/zzz").unwrap());
    assert!(load_in(&base).unwrap().playlists[0].entries.is_empty());

    assert!(get_in(&base, "faves").unwrap().name == "faves");
    assert!(get_in(&base, "missing").is_err());

    // renaming
    rename_in(&base, "faves", "my favorites").unwrap();
    assert!(get_in(&base, "faves").is_err());
    assert_eq!(get_in(&base, "my favorites").unwrap().name, "my favorites");
    assert!(rename_in(&base, "my favorites", "my favorites").is_ok()); // identical = no-op
    assert!(rename_in(&base, "missing", "x").is_err());
    create_in(&base, "already-there").unwrap();
    assert!(rename_in(&base, "my favorites", "already-there").is_err()); // name taken

    assert!(remove_playlist_in(&base, "my favorites").unwrap());
    assert!(!remove_playlist_in(&base, "my favorites").unwrap());
    assert!(remove_playlist_in(&base, "already-there").unwrap());
    assert!(load_in(&base).unwrap().playlists.is_empty());

    // Reordering: entries of a playlist, then the playlists themselves.
    create_in(&base, "p1").unwrap();
    create_in(&base, "p2").unwrap();
    add_entry_in(&base, "p1", entry("https://a.bandcamp.com/album/a"), true).unwrap();
    add_entry_in(&base, "p1", entry("https://a.bandcamp.com/album/b"), true).unwrap();
    add_entry_in(&base, "p1", entry("https://a.bandcamp.com/album/c"), true).unwrap();
    // entry: up/down by number and by URL, limits
    assert_eq!(move_entry_in(&base, "p1", "3", MoveDir::Up).unwrap(), Some(1));
    assert_eq!(move_entry_in(&base, "p1", "https://a.bandcamp.com/album/c", MoveDir::Down).unwrap(), Some(2));
    assert_eq!(move_entry_in(&base, "p1", "1", MoveDir::Up).unwrap(), Some(0)); // top limit
    assert_eq!(move_entry_in(&base, "p1", "3", MoveDir::Down).unwrap(), Some(2)); // bottom limit
    assert!(move_entry_in(&base, "p1", "99", MoveDir::Up).unwrap().is_none());
    assert!(move_entry_in(&base, "missing", "1", MoveDir::Up).unwrap().is_none());
    let p1 = get_in(&base, "p1").unwrap();
    let urls: Vec<&str> = p1.entries.iter().map(|e| e.url.as_str()).collect();
    assert_eq!(urls, ["https://a.bandcamp.com/album/a", "https://a.bandcamp.com/album/b", "https://a.bandcamp.com/album/c"]);
    // playlists: p2 moves above p1
    assert_eq!(move_playlist_in(&base, "p2", MoveDir::Up).unwrap(), Some(0));
    assert_eq!(load_in(&base).unwrap().playlists[0].name, "p2");
    assert_eq!(move_playlist_in(&base, "p2", MoveDir::Up).unwrap(), Some(0)); // limit
    assert!(move_playlist_in(&base, "missing", MoveDir::Down).unwrap().is_none());
    remove_playlist_in(&base, "p1").unwrap();
    remove_playlist_in(&base, "p2").unwrap();

    // Unreadable file = error, never silently overwritten.
    fs::write(db_path_in(&base), b"not json").unwrap();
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
fn assembling_a_playlist() {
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
    assert_eq!(a.info.artist, "Local playlist");
    assert_eq!(a.tracks.len(), 3);
    assert_eq!(a.tracks[0].number, 1);
    assert_eq!(a.tracks[2].number, 3);
    // album_url propagated from the entry (the album's page, or the track's original album)
    assert_eq!(a.tracks[0].album_url.as_deref(), Some("https://a.bandcamp.com/album/x"));
    assert_eq!(a.tracks[2].album_url.as_deref(), Some("https://a.bandcamp.com/album/z"));
    assert_eq!(a.info.track_count, 3);
    assert!(a.info.meta_line().contains("3 tracks"));

    // A failed entry does not block the others, but is reported.
    let mixed = vec![(&pl.entries[0], Err(anyhow::anyhow!("network"))), (&pl.entries[1], Ok(album(vec![track("T3")])))];
    let a = assemble(&pl, &mixed).unwrap();
    assert_eq!(a.tracks.len(), 1);
    assert!(a.info.about.as_deref().unwrap_or("").contains("failed"));

    // All failed = error; empty playlist = error.
    let bad = vec![(&pl.entries[0], Err(anyhow::anyhow!("network")))];
    assert!(assemble(&pl, &bad).is_err());
    let empty = LocalPlaylist { name: "v".into(), entries: vec![], created_at: 0 };
    assert!(assemble(&empty, &[]).is_err());
}

#[test]
#[ignore = "network: cargo test -- --ignored"]
fn network_loading_a_local_playlist() {
    // Network required (ignored by default): parallel resolution of a local playlist.
    let base = temp_base("resolve");
    create_in(&base, "mix").unwrap();
    add_entry_in(&base, "mix", entry_from_url("https://noah390.bandcamp.com/track/lacunae", None).unwrap(), true).unwrap();
    add_entry_in(&base, "mix", entry_from_url("https://noah390.bandcamp.com/album/lacunae", None).unwrap(), true).unwrap();
    let a = load_as_album_in(&base, "mix", None).unwrap();
    assert!(a.tracks.len() >= 2);
    assert_eq!(a.info.title, "mix");
    assert!(a.tracks.iter().all(|t| t.album_url.is_some()));
    assert!(a.tracks.iter().all(|t| bandcamp::is_https(&t.stream_url)));
    let _ = fs::remove_dir_all(&base);
}

#[test]
#[ignore = "network: cargo test -- --ignored"]
fn network_entry_from_an_address() {
    // Network required (ignored by default): known track page (public).
    // Track attached to an album: album_url resolved as absolute.
    let e = entry_from_url("https://noah390.bandcamp.com/track/lacunae", None).unwrap();
    assert_eq!(e.kind, ItemKind::Track);
    assert_eq!(e.title, "Lacunae");
    assert_eq!(e.artist, "Noah");
    assert!(e.art_url.is_some());
    assert_eq!(e.album_url.as_deref(), Some("https://noah390.bandcamp.com/album/lacunae"));
    // Single (no album): album_url absent, the entry stays valid.
    let e = entry_from_url("https://zzward.bandcamp.com/track/forget-about-us", None).unwrap();
    assert_eq!(e.kind, ItemKind::Track);
    assert_eq!(e.title, "Forget About Us");
    assert_eq!(e.album_url, None);
    // A playlist URL is not a valid entry; outside bandcamp = refused.
    assert!(entry_from_url("https://bandcamp.com/dan2bit/playlist/red-hat-signers", None).is_err());
    assert!(entry_from_url("https://example.com/track/x", None).is_err());
}

/// The playlists file keeps an entry's kind spelled out (`"track"`, `"album"`): the format has not changed.
#[test]
fn json_format_of_the_entry_kind() {
    let json = r#"{"kind":"track","url":"https://a.bandcamp.com/track/t","title":"T","artist":"A"}"#;
    let e: LocalEntry = serde_json::from_str(json).unwrap();
    assert_eq!(e.kind, ItemKind::Track);
    assert!(serde_json::to_string(&e).unwrap().contains(r#""kind":"track""#));
    let album = LocalEntry { kind: ItemKind::Album, ..e };
    assert!(serde_json::to_string(&album).unwrap().contains(r#""kind":"album""#));
    // An unknown kind is refused, as with the old `EntryKind`.
    let bad = r#"{"kind":"artist","url":"u","title":"T","artist":"A"}"#;
    assert!(serde_json::from_str::<LocalEntry>(bad).is_err());
}

#[test]
fn same_page_with_a_query_a_fragment_or_a_trailing_slash_is_a_duplicate() {
    let base = temp_base("same_page");
    let plain = entry("https://a.bandcamp.com/album/x");
    let variant = |url: &str| LocalEntry { url: url.to_string(), ..plain.clone() };
    assert!(add_entry_in(&base, "mix", plain.clone(), true).unwrap());
    let variants =
        ["https://a.bandcamp.com/album/x?from=discover", "https://a.bandcamp.com/album/x#tracks", "https://a.bandcamp.com/album/x/"];
    for url in variants {
        assert!(!add_entry_in(&base, "mix", variant(url), true).unwrap(), "{url}");
    }
    // A stored address with a query also blocks the plain one, and the stored address is kept as it was given.
    let stored = "https://a.bandcamp.com/track/y?from=embed";
    assert!(add_entry_in(&base, "mix", variant(stored), true).unwrap());
    assert!(!add_entry_in(&base, "mix", entry("https://a.bandcamp.com/track/y"), true).unwrap());
    // Within one batch too, and a different page is still added.
    let batch = vec![variant("https://a.bandcamp.com/album/z"), variant("https://a.bandcamp.com/album/z?x=1")];
    let got = add_entries_in(&base, "mix", batch, true).unwrap();
    assert_eq!(got, (1, 1));
    let urls: Vec<String> = load_in(&base).unwrap().playlists[0].entries.iter().map(|e| e.url.clone()).collect();
    assert_eq!(urls, ["https://a.bandcamp.com/album/x", stored, "https://a.bandcamp.com/album/z"]);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn add_entries_writes_once_and_counts_duplicates() {
    let base = temp_base("batch");
    let a = entry("https://a.bandcamp.com/album/a");
    let b = entry("https://a.bandcamp.com/album/b");
    // The playlist is created on the fly; `a` is repeated inside the batch.
    let got = add_entries_in(&base, "mix", vec![a.clone(), b, a.clone()], true).unwrap();
    assert_eq!(got, (2, 1));
    assert_eq!(load_in(&base).unwrap().playlists[0].entries.len(), 2);
    // Everything is already there: nothing added, still a success.
    assert_eq!(add_entries_in(&base, "mix", vec![a], true).unwrap(), (0, 1));
    // Unknown playlist without `create_if_missing`: refused.
    assert!(add_entries_in(&base, "nope", vec![entry("https://a.bandcamp.com/album/c")], false).is_err());
    let _ = fs::remove_dir_all(&base);
}
