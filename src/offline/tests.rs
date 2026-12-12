//! Tests of `offline` (no network, outside `network_*`): safe names, shared index, re-reading from disk, album list,
//! atomic replacement and deletion.

use super::albums::is_safe_relative;
use super::download::{index_album, sibling_for, swap_into_place};
use super::index::{load_index_for_update, save_index};
use super::paths::{MAX_ALBUM_JSON_BYTES, MAX_NAME_BYTES};
use super::*;
use crate::bandcamp::{self, Album, AlbumInfo, Release, Track};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[test]
fn sanitized_names() {
    assert_eq!(sanitize("AC/DC: Live?"), "AC_DC_ Live_");
    assert_eq!(sanitize("  .."), "unnamed");
    assert_eq!(sanitize("ok"), "ok");
    assert!(sanitize(&"a".repeat(200)).chars().count() <= 80);
}

/// Folder specific to a test, emptied at the start: each test gives its own `name`, because the file's tests run in parallel
/// (a shared folder that one test empties would be wiped from under the others).
fn own_temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bandoxyde-test-offline-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

#[test]
fn download_folder_created_absolute_and_writable() {
    let base = own_temp_dir("prepare-ok");
    let dir = prepare_download_dir(&base.join("a").join("b")).unwrap();
    assert!(dir.is_absolute() && dir.is_dir());
    // The sentinel file is deleted: the folder stays empty.
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    // A second call on an existing folder succeeds.
    assert_eq!(prepare_download_dir(&dir).unwrap(), dir);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn download_folder_refuses_empty_path_and_file() {
    assert!(prepare_download_dir(Path::new("")).is_err());
    let base = own_temp_dir("prepare-refusal");
    fs::create_dir_all(&base).unwrap();
    let file = base.join("file");
    fs::write(&file, b"x").unwrap();
    assert!(prepare_download_dir(&file).is_err());
    assert!(prepare_download_dir(&file.join("sub")).is_err());
    let _ = fs::remove_dir_all(&base);
}

fn sample_album(page_url: &str) -> Album {
    let mk = |n: u32, title: &str| Track {
        number: n,
        title: title.into(),
        artist: "Noah".into(),
        album: "Lacunae".into(),
        duration_secs: 60.0,
        stream_url: format!("https://t4.bcbits.com/stream/x/{n}"),
        quality: "mp3-128".into(),
        url: Some(format!("https://noah390.bandcamp.com/track/{}", title.to_lowercase())),
        art_url: Some("https://f4.bcbits.com/img/a1_9.jpg".into()),
        album_url: None,
        local_file: None,
    };
    Album {
        info: AlbumInfo {
            url: page_url.into(),
            title: "Lacunae".into(),
            artist: "Noah".into(),
            release: Some(Release { day: 1, month: 2, year: 2023 }),
            tags: vec!["ambient".into()],
            about: Some("A quiet album.".into()),
            credits: None,
            art_url: Some("https://f4.bcbits.com/img/a1_10.jpg".into()),
            page_album_url: Some("https://noah390.bandcamp.com/album/lacunae".into()),
            track_count: 2,
            duration_secs: 120.0,
        },
        tracks: vec![mk(1, "Lacunae"), mk(2, "Drifting")],
    }
}

#[test]
fn index_round_trip_and_album_from_a_folder() {
    let root = own_temp_dir("index-roundtrip");
    let album = sample_album("https://noah390.bandcamp.com/album/lacunae");
    let dir = album_dir_for(&album.info, &root);
    fs::create_dir_all(&dir).unwrap();
    // Simulates a download: files + album.json + cover.
    let mut saved = album.clone();
    for t in &mut saved.tracks {
        let f = format!("{:02} - {}.mp3", t.number, t.title);
        fs::write(dir.join(&f), b"ID3fake").unwrap();
        t.local_file = Some(PathBuf::from(f));
        t.quality = "local".into();
    }
    fs::write(dir.join("album.json"), serde_json::to_vec_pretty(&saved).unwrap()).unwrap();
    fs::write(dir.join("cover.jpg"), b"jpeg").unwrap();
    let mut idx = Index::default();
    idx.albums.insert(
        album.info.url.clone(),
        IndexEntry { dir: dir.clone(), title: "Lacunae".into(), artist: "Noah".into(), at: 1, tracks: 2, expected: 0 },
    );
    save_index(&root, &idx).unwrap();

    // The index re-read from disk finds the folder.
    assert!(is_downloaded("https://noah390.bandcamp.com/album/lacunae", &root));
    assert!(!is_downloaded("https://x.bandcamp.com/album/other", &root));
    assert_eq!(downloaded_dir("https://noah390.bandcamp.com/album/lacunae", &root), Some(dir.clone()));
    assert_eq!(downloaded_dir("https://x.bandcamp.com/album/other", &root), None);
    let loaded = try_load_album("https://noah390.bandcamp.com/album/lacunae", &root).unwrap();
    assert_eq!(loaded.info.title, "Lacunae");
    assert_eq!(loaded.info.release, Some(Release { day: 1, month: 2, year: 2023 }));
    assert_eq!(loaded.tracks.len(), 2);
    assert!(loaded.tracks[0].local_file.as_ref().unwrap().is_absolute());
    assert!(loaded.tracks[0].local_file.as_ref().unwrap().exists());
    assert!(bandcamp::is_https(&loaded.tracks[0].stream_url)); // kept but unused
    assert_eq!(loaded.tracks[0].quality, "local");
    // Local cover as file://.
    assert!(loaded.info.art_url.as_deref().unwrap().starts_with("file://"));
    assert!(loaded.tracks[0].art_url.as_deref().unwrap().starts_with("file://"));
    // Fallback at read time: a “network” track (without local_file) finds its file on disk.
    let roots = vec![root.clone()];
    let mut net = album.tracks[1].clone(); // no local_file, album_url None, url = track page
    assert!(net.local_file.is_none());
    let p = find_local_track(&net, &roots).expect("fallback by album title");
    assert!(p.exists() && p.to_string_lossy().contains("02 - "));
    net.title = "Other title".into();
    assert!(find_local_track(&net, &roots).is_none()); // unknown title, album identified by its title only
    net.album_url = Some("https://noah390.bandcamp.com/album/lacunae".into());
    assert!(find_local_track(&net, &roots).is_some()); // by album address: fallback by number
    net.album = "Ailleurs".into();
    net.album_url = None;
    assert!(find_local_track(&net, &roots).is_none());
    // Several albums merged into one queue.
    let both = combine_albums("Noah", vec![loaded.clone(), loaded.clone()]).unwrap();
    assert_eq!(both.tracks.len(), 4);
    assert_eq!(both.tracks.iter().map(|t| t.number).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
    assert!(both.info.url.is_empty() && both.info.title == "Noah" && both.info.track_count == 4);
    // Each track keeps its album's page: the header can follow the album being played.
    assert!(both.tracks.iter().all(|t| t.album_url.as_deref() == Some(loaded.info.url.as_str())));
    assert!(combine_albums("x", vec![]).is_none());
    // List of downloaded albums (Downloads tab).
    let listed = list_albums(&roots);
    assert_eq!(listed.len(), 1);
    assert_eq!((listed[0].artist.as_str(), listed[0].title.as_str(), listed[0].tracks), ("Noah", "Lacunae", 2));
    assert!(listed[0].cover_url.as_deref().unwrap().ends_with("/cover.jpg"));
    // Folder without album.json = None, no panic.
    assert!(try_load_album("https://noah390.bandcamp.com/album/lacunae", &root).is_some());
    let empty = root.join("x");
    fs::create_dir_all(&empty).unwrap();
    assert!(album_from_dir(&empty).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "network: cargo test -- --ignored"]
fn network_download_and_offline_playback() {
    // Network required (ignored by default): downloads a single (~3 MB) then re-reads from disk.
    let root = own_temp_dir("live-download");
    let url = "https://noah390.bandcamp.com/track/lacunae";
    let album = bandcamp::fetch_album_auth(url, None).unwrap();
    let dir = download_album(&album, &root).unwrap().dir;
    assert!(dir.join("album.json").exists());
    assert!(is_downloaded(url, &root));
    assert!(is_downloaded("https://noah390.bandcamp.com/album/lacunae", &root)); // album page also indexed
    let loaded = try_load_album(url, &root).unwrap();
    assert_eq!(loaded.tracks.len(), 1);
    let p = loaded.tracks[0].local_file.clone().unwrap();
    assert!(p.exists());
    assert!(fs::metadata(&p).unwrap().len() > 100_000); // vrai mp3
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn index_album_records_the_pages_and_reports_a_failure_instead_of_raising_it() {
    let base = own_temp_dir("index-album");
    let root = base.join("music");
    let dir = root.join("Noah").join("Lacunae");
    let url = "https://noah390.bandcamp.com/track/lacunae";
    let album = sample_album(url);
    assert_eq!(index_album(&root, &dir, &album, &album.tracks, 2), None);
    let idx = load_index_for_update(&root).unwrap();
    let entry = idx.albums.get(url).expect("the album's page is indexed");
    assert_eq!((entry.dir.as_path(), entry.tracks, entry.expected), (dir.as_path(), 2, album.tracks.len()));
    for t in album.tracks.iter().filter_map(|t| t.url.as_ref()) {
        assert!(idx.albums.contains_key(t), "{t}");
    }

    // The download folder is a regular file: the index cannot be read or written. The cause comes back, nothing panics.
    let file_root = base.join("not-a-folder");
    fs::write(&file_root, b"x").unwrap();
    let cause = index_album(&file_root, &dir, &album, &album.tracks, 2).expect("the failure is reported");
    assert!(!cause.is_empty());
    let _ = fs::remove_dir_all(&base);
}

/// Temporary folder specific to each test (tests run in parallel).
fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bandoxyde-offline-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn info(url: &str, artist: &str, title: &str) -> AlbumInfo {
    AlbumInfo { url: url.into(), artist: artist.into(), title: title.into(), ..Default::default() }
}

/// Simulates an album already downloaded in `dir` (album.json + one track).
fn fake_downloaded(dir: &Path, url: &str, artist: &str, title: &str) {
    fs::create_dir_all(dir).unwrap();
    let mut a = sample_album(url);
    a.info = info(url, artist, title);
    a.info.page_album_url = None;
    a.tracks.truncate(1);
    a.tracks[0].local_file = Some(PathBuf::from("01 - x.mp3"));
    fs::write(dir.join("01 - x.mp3"), b"ID3").unwrap();
    fs::write(dir.join("album.json"), serde_json::to_vec_pretty(&a).unwrap()).unwrap();
}

#[test]
fn shared_index_follows_the_file() {
    let root = tmp("shared-index");
    assert!(shared_index(&root).albums.is_empty()); // no file: empty index
    let entry = IndexEntry { dir: root.join("a"), title: "T".into(), artist: "A".into(), at: 1, tracks: 1, expected: 0 };
    let mut idx = Index::default();
    idx.albums.insert("u1".into(), entry.clone());
    save_index(&root, &idx).unwrap();
    assert!(shared_index(&root).albums.contains_key("u1")); // write seen immediately
    assert!(Arc::ptr_eq(&shared_index(&root), &shared_index(&root)), "no re-read as long as the file does not change");
    idx.albums.insert("u2".into(), entry);
    save_index(&root, &idx).unwrap();
    assert!(shared_index(&root).albums.contains_key("u2"));
    fs::remove_file(root.join("index.json")).unwrap();
    assert!(shared_index(&root).albums.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn downloaded_pages_lists_each_indexed_page_with_its_folder() {
    let root = tmp("downloaded-pages");
    let roots = vec![root.clone()];
    assert!(downloaded_pages(&roots).is_empty()); // no index: nothing
    let entry = |dir: &str| IndexEntry { dir: root.join(dir), title: "T".into(), artist: "A".into(), at: 1, tracks: 1, expected: 0 };
    let mut idx = Index::default();
    idx.albums.insert("album".into(), entry("a"));
    idx.albums.insert("track".into(), entry("a")); // the same folder, via a track page
    idx.albums.insert("other".into(), entry("b"));
    save_index(&root, &idx).unwrap();
    let pages = downloaded_pages(&roots);
    assert_eq!(pages.len(), 3);
    let page = |dir: &str| Some(DownloadedPage { root: root.clone(), dir: root.join(dir) });
    assert_eq!(pages.get("album").cloned(), page("a"));
    assert_eq!(pages.get("track").cloned(), page("a"));
    assert_eq!(pages.get("other").cloned(), page("b"));
    assert_eq!(pages.get("missing"), None);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn downloaded_pages_covers_each_root_and_the_first_wins() {
    let (new_root, old_root) = (tmp("pages-new"), tmp("pages-old"));
    let entry =
        |root: &Path, dir: &str| IndexEntry { dir: root.join(dir), title: "T".into(), artist: "A".into(), at: 1, tracks: 1, expected: 2 };
    let mut old = Index::default();
    old.albums.insert("old".into(), entry(&old_root, "x"));
    old.albums.insert("common".into(), entry(&old_root, "y"));
    save_index(&old_root, &old).unwrap();
    let mut new = Index::default();
    new.albums.insert("common".into(), entry(&new_root, "z"));
    save_index(&new_root, &new).unwrap();
    let pages = downloaded_pages(&[new_root.clone(), old_root.clone()]);
    assert_eq!(pages.len(), 2);
    // An album left in the old folder is found, with ITS root (that is where a re-download must write).
    assert_eq!(pages.get("old"), Some(&DownloadedPage { root: old_root.clone(), dir: old_root.join("x") }));
    // Present in both: the root passed first wins.
    assert_eq!(pages.get("common"), Some(&DownloadedPage { root: new_root.clone(), dir: new_root.join("z") }));
    let _ = fs::remove_dir_all(&new_root);
    let _ = fs::remove_dir_all(&old_root);
}

#[test]
fn downloaded_album_found_in_the_first_root_that_contains_it() {
    let (new_root, old_root) = (tmp("load-roots-new"), tmp("load-roots-old"));
    let (old_url, common) = ("https://a.bandcamp.com/album/old", "https://a.bandcamp.com/album/common");
    let entry = |dir: &Path| IndexEntry { dir: dir.to_path_buf(), title: "T".into(), artist: "A".into(), at: 1, tracks: 1, expected: 0 };
    let (dir_old, dir_common_old, dir_common_new) = (old_root.join("x"), old_root.join("y"), new_root.join("z"));
    fake_downloaded(&dir_old, old_url, "A", "Old");
    fake_downloaded(&dir_common_old, common, "A", "Common (old folder)");
    fake_downloaded(&dir_common_new, common, "A", "Common (new folder)");
    let mut old = Index::default();
    old.albums.insert(old_url.into(), entry(&dir_old));
    old.albums.insert(common.into(), entry(&dir_common_old));
    save_index(&old_root, &old).unwrap();
    let mut new = Index::default();
    new.albums.insert(common.into(), entry(&dir_common_new));
    save_index(&new_root, &new).unwrap();

    let roots = vec![new_root.clone(), old_root.clone()];
    // An album left in the old folder is found, with the root that provided it.
    let (album, root) = try_load_album_in_roots(old_url, &roots).unwrap();
    assert_eq!(album.info.title, "Old");
    assert_eq!(root, old_root.as_path());
    // Present in both roots: the first one wins.
    let (album, root) = try_load_album_in_roots(common, &roots).unwrap();
    assert_eq!(album.info.title, "Common (new folder)");
    assert_eq!(root, new_root.as_path());
    // Absent everywhere, or no root: nothing.
    assert!(try_load_album_in_roots("https://a.bandcamp.com/album/absent", &roots).is_none());
    assert!(try_load_album_in_roots(old_url, &[]).is_none());
    let _ = fs::remove_dir_all(&new_root);
    let _ = fs::remove_dir_all(&old_root);
}

#[test]
fn find_local_track_with_several_index_keys_per_album() {
    let root = tmp("several-keys");
    let dir = root.join("Noah").join("Lacunae");
    fake_downloaded(&dir, "https://noah390.bandcamp.com/album/lacunae", "Noah", "Lacunae");
    let entry = IndexEntry { dir: dir.clone(), title: "Lacunae".into(), artist: "Noah".into(), at: 1, tracks: 1, expected: 0 };
    let mut idx = Index::default();
    // The same folder under several keys: album page and track pages.
    for key in [
        "https://noah390.bandcamp.com/album/lacunae",
        "https://noah390.bandcamp.com/track/lacunae",
        "https://noah390.bandcamp.com/track/other",
    ] {
        idx.albums.insert(key.into(), entry.clone());
    }
    let roots = vec![root.clone()];
    // Unknown title: the track is found by its number thanks to the address of ITS page, whatever the order
    // in which the index table is traversed (“by title” key seen before or after the “by address” key).
    let mut net = sample_album("https://noah390.bandcamp.com/album/lacunae").tracks[0].clone();
    net.title = "Unknown title".into();
    net.url = Some("https://noah390.bandcamp.com/track/lacunae".into());
    for _ in 0..20 {
        // Each re-read of the index builds a table with a different iteration order.
        save_index(&root, &idx).unwrap();
        assert!(find_local_track(&net, &roots).is_some());
    }
    // Neither title, nor page, nor album known: nothing.
    net.url = None;
    net.album = "Ailleurs".into();
    assert!(find_local_track(&net, &roots).is_none());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn find_local_track_by_album_title_ignoring_case_and_spaces_via_the_reverse_table() {
    let root = tmp("by-title");
    let dir = root.join("Noah").join("Lacunae");
    fake_downloaded(&dir, "https://noah390.bandcamp.com/album/lacunae", "Noah", "Lacunae");
    let entry = IndexEntry { dir: dir.clone(), title: "  LACUNAE ".into(), artist: "Noah".into(), at: 1, tracks: 1, expected: 0 };
    let mut idx = Index::default();
    idx.albums.insert("https://noah390.bandcamp.com/album/lacunae".into(), entry);
    save_index(&root, &idx).unwrap();
    let roots = vec![root.clone()];
    // No known page address: only the track's album title, compared trimmed and case-insensitively, finds the folder.
    let mut net = sample_album("https://noah390.bandcamp.com/album/lacunae").tracks[0].clone();
    net.url = None;
    net.album_url = None;
    net.album = " lacunae".into();
    assert!(find_local_track(&net, &roots).is_some());
    // The reverse table is derived: `shared_index` fills it, `index.json` does not contain it.
    assert_eq!(shared_index(&root).by_title.get("lacunae"), Some(&vec![dir.clone()]));
    assert!(!fs::read_to_string(root.join("index.json")).unwrap().contains("by_title"));
    // Other album title, or empty title: nothing.
    net.album = "Ailleurs".into();
    assert!(find_local_track(&net, &roots).is_none());
    net.album = String::new();
    assert!(find_local_track(&net, &roots).is_none());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn list_albums_prefers_the_album_page() {
    let root = tmp("list-page-url");
    let dir = root.join("Noah").join("Lacunae");
    fake_downloaded(&dir, "https://noah390.bandcamp.com/album/lacunae", "Noah", "Lacunae");
    let entry = IndexEntry { dir: dir.clone(), title: "Lacunae".into(), artist: "Noah".into(), at: 1, tracks: 1, expected: 0 };
    let mut idx = Index::default();
    for key in
        ["https://noah390.bandcamp.com/track/zzz", "https://noah390.bandcamp.com/album/lacunae", "https://noah390.bandcamp.com/track/aaa"]
    {
        idx.albums.insert(key.into(), entry.clone());
    }
    for _ in 0..20 {
        // Each re-read builds a table with a different iteration order.
        save_index(&root, &idx).unwrap();
        let listed = list_albums(std::slice::from_ref(&root));
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].page_url, "https://noah390.bandcamp.com/album/lacunae");
    }
    // Without a known album page: the first one in alphabetical order, always the same.
    idx.albums.remove("https://noah390.bandcamp.com/album/lacunae");
    for _ in 0..20 {
        save_index(&root, &idx).unwrap();
        assert_eq!(list_albums(std::slice::from_ref(&root))[0].page_url, "https://noah390.bandcamp.com/track/aaa");
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn names_capped_in_bytes_not_characters() {
    // 80 emojis = 320 bytes: would exceed the 255 bytes of a file name.
    let long = "🎵".repeat(80);
    let s = sanitize(&long);
    assert!(s.len() <= MAX_NAME_BYTES, "{} bytes", s.len());
    assert!(!s.is_empty() && s.chars().all(|c| c == '🎵'), "no character cut in two");
    // Same with 3-byte characters.
    assert!(sanitize(&"酒".repeat(80)).len() <= MAX_NAME_BYTES);
    // The full file name, with its prefix, its extension and the temporary file's suffix, fits.
    let file = format!("{:02} - {}.mp3", 12, s);
    assert!(file.len() + 8 <= 255, "{} bytes", file.len());
    // Ordinary names do not change.
    assert_eq!(sanitize("Resurrection Song"), "Resurrection Song");
}

#[test]
fn different_albums_never_share_a_folder() {
    let root = tmp("collision");
    let a = info("https://x.bandcamp.com/album/a", "AC/DC", "Live");
    let b = info("https://y.bandcamp.com/album/b", "AC:DC", "Live"); // same name once cleaned
    let dir_a = album_dir_for(&a, &root);
    assert_eq!(dir_a, album_dir_for(&b, &root), "free: same path");
    fake_downloaded(&dir_a, &a.url, "AC/DC", "Live");
    // Album A finds ITS folder; album B gets another folder.
    assert_eq!(album_dir_for(&a, &root), dir_a);
    let dir_b = album_dir_for(&b, &root);
    assert_ne!(dir_b, dir_a);
    assert!(dir_b.file_name().unwrap().to_string_lossy().ends_with("(2)"));
    fake_downloaded(&dir_b, &b.url, "AC:DC", "Live");
    assert_eq!(album_dir_for(&b, &root), dir_b, "B also finds its folder");
    // An existing folder without album.json (foreign) is never reused.
    let foreign = root.join("Unknown").join("Disc");
    fs::create_dir_all(&foreign).unwrap();
    fs::write(foreign.join("note.txt"), b"mine").unwrap();
    let c = info("https://z.bandcamp.com/album/c", "Unknown", "Disc");
    assert_ne!(album_dir_for(&c, &root), foreign);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn swap_replaces_the_old_album_only_if_the_new_one_is_in_place() {
    let root = tmp("swap");
    let dir = root.join("Artist").join("Album");
    let staging = sibling_for(&dir, "part");
    fake_downloaded(&dir, "https://x.bandcamp.com/album/a", "Artist", "Album");
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("new.txt"), b"new").unwrap();
    swap_into_place(&staging, &dir).unwrap();
    assert!(dir.join("new.txt").exists(), "the new album is in place");
    assert!(!dir.join("album.json").exists(), "the old content has been replaced");
    assert!(!staging.exists() && !sibling_for(&dir, "old").exists(), "nothing left over");

    // Failure of the placement (the temporary folder does not exist): the old album is intact.
    fake_downloaded(&root.join("B").join("Album"), "https://y.bandcamp.com/album/b", "B", "Album");
    let missing = sibling_for(&root.join("B").join("Album"), "part");
    assert!(swap_into_place(&missing, &root.join("B").join("Album")).is_err());
    assert!(root.join("B").join("Album").join("album.json").exists(), "the old album is kept");
    assert!(root.join("B").join("Album").join("01 - x.mp3").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn temporary_and_backup_folders_never_mistaken_for_an_album() {
    let root = tmp("siblings");
    // Album “Foo” writes to `.Foo.part` and backs up to `.Foo.old`; “Foo.part” and “Foo.old” are other albums.
    let foo = album_dir_for(&info("https://x.bandcamp.com/album/foo", "Artist", "Foo"), &root);
    for (title, suffix) in [("Foo.part", "part"), ("Foo.old", "old")] {
        let other = album_dir_for(&info("https://x.bandcamp.com/album/other", "Artist", title), &root);
        assert_ne!(sibling_for(&foo, suffix), other, "“{title}” must not be the temporary folder of “Foo”");
        // Whatever the title, no album folder starts with a dot: the reserved name is out of reach.
        assert!(!other.file_name().unwrap().to_string_lossy().starts_with('.'));
    }
    assert!(sibling_for(&foo, "part").file_name().unwrap().to_string_lossy().starts_with('.'));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn album_json_cannot_point_outside_its_folder() {
    let root = tmp("paths");
    let dir = root.join("A").join("B");
    fake_downloaded(&dir, "https://x.bandcamp.com/album/a", "A", "B");
    // album.json edited by hand: an absolute path and a path with `..`.
    let secret = root.join("secret.mp3");
    fs::write(&secret, b"ID3").unwrap();
    let mut a: Album = serde_json::from_slice(&fs::read(dir.join("album.json")).unwrap()).unwrap();
    let mut abs = a.tracks[0].clone();
    abs.local_file = Some(secret.clone());
    let mut up = a.tracks[0].clone();
    up.local_file = Some(PathBuf::from("../../secret.mp3"));
    a.tracks.push(abs);
    a.tracks.push(up);
    fs::write(dir.join("album.json"), serde_json::to_vec(&a).unwrap()).unwrap();
    let loaded = album_from_dir(&dir).unwrap();
    assert_eq!(loaded.tracks.len(), 1, "only the legitimate track is kept");
    assert!(loaded.tracks[0].local_file.as_ref().unwrap().starts_with(&dir));
    assert!(is_safe_relative(Path::new("01 - Title.mp3")));
    assert!(!is_safe_relative(Path::new("/etc/passwd")));
    assert!(!is_safe_relative(Path::new("../x")));
    assert!(!is_safe_relative(Path::new("a/../../x")));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn oversized_album_json_is_refused_without_being_loaded() {
    let root = tmp("album-json-plafond");
    let dir = root.join("A").join("B");
    fake_downloaded(&dir, "https://x.bandcamp.com/album/a", "A", "B");
    assert!(album_from_dir(&dir).is_ok());
    // Bigger than the cap (sparse file: almost nothing is written to disk): refused, not read entirely into memory.
    fs::File::options().write(true).open(dir.join("album.json")).unwrap().set_len(MAX_ALBUM_JSON_BYTES + 1).unwrap();
    let e = album_from_dir(&dir).unwrap_err();
    assert!(format!("{e:#}").contains("too large"), "{e:#}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn delete_album_removes_folder_and_index_entries() {
    let root = std::env::temp_dir().join(format!("bandoxyde-test-del-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let dir = root.join("Artist").join("Album");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("album.json"), "{}").unwrap();
    fs::write(dir.join("01 - A.mp3"), "x").unwrap();
    let mut idx = Index::default();
    let entry = || IndexEntry { dir: dir.clone(), title: "Album".into(), artist: "Artist".into(), at: 0, tracks: 1, expected: 0 };
    idx.albums.insert("https://a.bandcamp.com/album/x".into(), entry());
    idx.albums.insert("https://a.bandcamp.com/track/y".into(), entry());
    save_index(&root, &idx).unwrap();
    delete_album(&dir, std::slice::from_ref(&root)).unwrap();
    assert!(!dir.exists());
    assert!(load_index(&root).albums.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn delete_album_refuses_outside_roots_and_non_albums() {
    let base = std::env::temp_dir().join(format!("bandoxyde-test-refuse-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("root");
    let outside = base.join("ailleurs");
    let plain = root.join("not-an-album");
    for d in [&outside, &plain] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(outside.join("album.json"), "{}").unwrap();
    assert!(delete_album(&outside, std::slice::from_ref(&root)).is_err());
    assert!(outside.exists());
    assert!(delete_album(&plain, std::slice::from_ref(&root)).is_err());
    assert!(delete_album(&root, std::slice::from_ref(&root)).is_err()); // the root itself
    assert!(plain.exists());
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn delete_albums_removes_everything_and_the_empty_artist_folder() {
    let base = std::env::temp_dir().join(format!("bandoxyde-test-delmany-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("root");
    let dirs: Vec<PathBuf> = ["A1", "A2"].iter().map(|n| root.join("Artist").join(n)).collect();
    for d in &dirs {
        fs::create_dir_all(d).unwrap();
        fs::write(d.join("album.json"), "{}").unwrap();
    }
    let bad = root.join("Artist").join("not-an-album");
    fs::create_dir_all(&bad).unwrap();
    let mut all = dirs.clone();
    all.push(bad.clone());
    let (n, errors) = delete_albums(&all, std::slice::from_ref(&root));
    assert_eq!((n, errors.len()), (2, 1));
    assert!(dirs.iter().all(|d| !d.exists()));
    assert!(bad.exists() && root.join("Artist").exists(), "the non-empty folder is kept");
    fs::remove_dir(&bad).unwrap();
    let (n, errors) = delete_albums(&[], std::slice::from_ref(&root));
    assert_eq!((n, errors.len()), (0, 0));
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn corrupt_index_set_aside_before_rewriting() {
    let root = std::env::temp_dir().join(format!("bandoxyde-test-corrupt-index-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    // Missing: empty index, nothing is created.
    assert!(load_index_for_update(&root).unwrap().albums.is_empty());
    // Unreadable: the content is kept alongside, the index starts empty again.
    fs::write(root.join("index.json"), b"{ not json").unwrap();
    assert!(load_index_for_update(&root).unwrap().albums.is_empty());
    assert!(!root.join("index.json").exists());
    let aside: Vec<_> = fs::read_dir(&root).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
    assert_eq!(aside.len(), 1);
    assert!(aside[0].file_name().unwrap().to_string_lossy().starts_with("index.json.corrupt-"));
    assert_eq!(fs::read(&aside[0]).unwrap(), b"{ not json");
    // Valid: re-read as is.
    let mut idx = Index::default();
    idx.albums.insert("u".into(), IndexEntry { dir: root.join("d"), title: "T".into(), artist: "A".into(), at: 1, tracks: 1, expected: 0 });
    save_index(&root, &idx).unwrap();
    assert_eq!(load_index_for_update(&root).unwrap().albums.len(), 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn index_that_is_not_an_ordinary_file_is_neither_read_nor_replaced() {
    let root = own_temp_dir("index-not-a-file");
    fs::create_dir_all(root.join("index.json")).unwrap(); // a folder where the file should be
    assert!(load_index(&root).albums.is_empty());
    assert!(load_index_for_update(&root).is_err());
    assert!(root.join("index.json").is_dir(), "refused, not set aside");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn download_cancellation_recognizable() {
    let e = anyhow::Error::new(DownloadCancelled);
    assert!(e.downcast_ref::<DownloadCancelled>().is_some());
    assert_eq!(e.to_string(), "download cancelled");
}

#[test]
fn list_albums_gives_size_and_partial_downloads() {
    let root = tmp("list-size-partial");
    let dir = root.join("Noah").join("Lacunae");
    let page = "https://noah390.bandcamp.com/album/lacunae";
    fake_downloaded(&dir, page, "Noah", "Lacunae");
    let on_disk: u64 = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum();
    assert!(on_disk > 0);
    let entry = |tracks, expected| IndexEntry { dir: dir.clone(), title: "Lacunae".into(), artist: "Noah".into(), at: 7, tracks, expected };
    let listed = |e: IndexEntry| {
        let mut idx = Index::default();
        idx.albums.insert(page.into(), e);
        save_index(&root, &idx).unwrap();
        list_albums(std::slice::from_ref(&root)).remove(0)
    };
    // One track obtained out of three announced: incomplete. Size and date come from the disk and the index.
    let a = listed(entry(1, 3));
    assert!(a.is_partial());
    assert_eq!((a.tracks, a.expected, a.bytes, a.at), (1, 3, on_disk, 7));
    // Complete, or expected count unknown: never flagged.
    assert!(!listed(entry(1, 1)).is_partial());
    assert!(!listed(entry(1, 0)).is_partial());
    // An `index.json` written before `expected` was added is re-read fine: the expected count is then unknown.
    let old: Index = serde_json::from_str(r#"{"albums":{"u":{"dir":"/x","title":"T","artist":"A","at":1,"tracks":2}}}"#).unwrap();
    assert_eq!(old.albums["u"].expected, 0);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sort_albums_by_name_or_by_most_recent_download() {
    let mk = |artist: &str, title: &str, at: u64| OfflineAlbum {
        page_url: String::new(),
        dir: PathBuf::from(format!("/m/{artist}/{title}")),
        title: title.into(),
        artist: artist.into(),
        tracks: 1,
        expected: 0,
        bytes: 0,
        at,
        cover_url: None,
    };
    let names = |v: &[OfflineAlbum]| v.iter().map(|a| format!("{} {}", a.artist, a.title)).collect::<Vec<_>>();
    let mut v = vec![mk("Zed", "B", 5), mk("Émilie", "Z", 9), mk("alpha", "A", 1), mk("Zed", "A", 8), mk("Emilie", "A", 2)];
    // A to Z: accents and case ignored, “Emilie” and “Émilie” are a single artist (their albums follow each other).
    sort_albums(&mut v, false);
    assert_eq!(names(&v), ["alpha A", "Emilie A", "Émilie Z", "Zed A", "Zed B"]);
    // Last downloaded: the artist of the most recent download first, their albums from newest to oldest.
    sort_albums(&mut v, true);
    assert_eq!(names(&v), ["Émilie Z", "Emilie A", "Zed A", "Zed B", "alpha A"]);
}
