//! Tests de `offline` (sans réseau, hors `reseau_*`) : noms sûrs, index partagé, relecture depuis le disque, liste des albums,
//! remplacement atomique et suppression.

use super::albums::is_safe_relative;
use super::download::{sibling_for, swap_into_place};
use super::index::{load_index_for_update, save_index};
use super::paths::{MAX_ALBUM_JSON_BYTES, MAX_NAME_BYTES};
use super::*;
use crate::bandcamp::{self, Album, AlbumInfo, Release, Track};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[test]
fn noms_assainis() {
    assert_eq!(sanitize("AC/DC: Live?"), "AC_DC_ Live_");
    assert_eq!(sanitize("  .."), "sans-nom");
    assert_eq!(sanitize("ok"), "ok");
    assert!(sanitize(&"a".repeat(200)).chars().count() <= 80);
}

/// Dossier propre à un test, vidé au départ : chaque test donne son propre `name`, car les tests du fichier tournent en parallèle
/// (un dossier partagé que l'un vide serait effacé sous les pieds des autres).
fn own_temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bandoxyde-test-offline-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

#[test]
fn dossier_de_telechargement_cree_absolu_et_accessible_en_ecriture() {
    let base = own_temp_dir("prepare-ok");
    let dir = prepare_download_dir(&base.join("a").join("b")).unwrap();
    assert!(dir.is_absolute() && dir.is_dir());
    // Le fichier témoin est supprimé : le dossier reste vide.
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    // Un second appel sur un dossier existant réussit.
    assert_eq!(prepare_download_dir(&dir).unwrap(), dir);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn dossier_de_telechargement_refuse_chemin_vide_et_fichier() {
    assert!(prepare_download_dir(Path::new("")).is_err());
    let base = own_temp_dir("prepare-refus");
    fs::create_dir_all(&base).unwrap();
    let file = base.join("fichier");
    fs::write(&file, b"x").unwrap();
    assert!(prepare_download_dir(&file).is_err());
    assert!(prepare_download_dir(&file.join("sous")).is_err());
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
            about: Some("Un album calme.".into()),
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
fn index_aller_retour_et_album_depuis_un_dossier() {
    let root = own_temp_dir("index-roundtrip");
    let album = sample_album("https://noah390.bandcamp.com/album/lacunae");
    let dir = album_dir_for(&album.info, &root);
    fs::create_dir_all(&dir).unwrap();
    // Simule un téléchargement : fichiers + album.json + pochette.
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

    // L'index relu depuis le disque retrouve le dossier.
    assert!(is_downloaded("https://noah390.bandcamp.com/album/lacunae", &root));
    assert!(!is_downloaded("https://x.bandcamp.com/album/autre", &root));
    assert_eq!(downloaded_dir("https://noah390.bandcamp.com/album/lacunae", &root), Some(dir.clone()));
    assert_eq!(downloaded_dir("https://x.bandcamp.com/album/autre", &root), None);
    let loaded = try_load_album("https://noah390.bandcamp.com/album/lacunae", &root).unwrap();
    assert_eq!(loaded.info.title, "Lacunae");
    assert_eq!(loaded.info.release, Some(Release { day: 1, month: 2, year: 2023 }));
    assert_eq!(loaded.tracks.len(), 2);
    assert!(loaded.tracks[0].local_file.as_ref().unwrap().is_absolute());
    assert!(loaded.tracks[0].local_file.as_ref().unwrap().exists());
    assert!(bandcamp::is_https(&loaded.tracks[0].stream_url)); // conservée mais inutilisée
    assert_eq!(loaded.tracks[0].quality, "local");
    // Pochette locale en file://.
    assert!(loaded.info.art_url.as_deref().unwrap().starts_with("file://"));
    assert!(loaded.tracks[0].art_url.as_deref().unwrap().starts_with("file://"));
    // Repli à la lecture : une piste « réseau » (sans local_file) retrouve son fichier sur disque.
    let roots = vec![root.clone()];
    let mut net = album.tracks[1].clone(); // pas de local_file, album_url None, url = page du morceau
    assert!(net.local_file.is_none());
    let p = find_local_track(&net, &roots).expect("repli par titre d'album");
    assert!(p.exists() && p.to_string_lossy().contains("02 - "));
    net.title = "Autre titre".into();
    assert!(find_local_track(&net, &roots).is_none()); // titre inconnu, album identifié par son titre seulement
    net.album_url = Some("https://noah390.bandcamp.com/album/lacunae".into());
    assert!(find_local_track(&net, &roots).is_some()); // par adresse d'album : repli par numéro
    net.album = "Ailleurs".into();
    net.album_url = None;
    assert!(find_local_track(&net, &roots).is_none());
    // Plusieurs albums réunis en une file.
    let both = combine_albums("Noah", vec![loaded.clone(), loaded.clone()]).unwrap();
    assert_eq!(both.tracks.len(), 4);
    assert_eq!(both.tracks.iter().map(|t| t.number).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
    assert!(both.info.url.is_empty() && both.info.title == "Noah" && both.info.track_count == 4);
    // Chaque piste garde la page de son album : l'en-tête peut suivre l'album en cours de lecture.
    assert!(both.tracks.iter().all(|t| t.album_url.as_deref() == Some(loaded.info.url.as_str())));
    assert!(combine_albums("x", vec![]).is_none());
    // Liste des albums téléchargés (onglet Local).
    let listed = list_albums(&roots);
    assert_eq!(listed.len(), 1);
    assert_eq!((listed[0].artist.as_str(), listed[0].title.as_str(), listed[0].tracks), ("Noah", "Lacunae", 2));
    assert!(listed[0].cover_url.as_deref().unwrap().ends_with("/cover.jpg"));
    // Dossier sans album.json = None, pas de panic.
    assert!(try_load_album("https://noah390.bandcamp.com/album/lacunae", &root).is_some());
    let empty = root.join("x");
    fs::create_dir_all(&empty).unwrap();
    assert!(album_from_dir(&empty).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "réseau : cargo test -- --ignored"]
fn reseau_telechargement_et_lecture_hors_ligne() {
    // Réseau requis (ignoré par défaut) : télécharge un single (~3 Mo) puis relit depuis le disque.
    let root = own_temp_dir("live-download");
    let url = "https://noah390.bandcamp.com/track/lacunae";
    let album = bandcamp::fetch_album_auth(url, None).unwrap();
    let dir = download_album(&album, &root).unwrap().dir;
    assert!(dir.join("album.json").exists());
    assert!(is_downloaded(url, &root));
    assert!(is_downloaded("https://noah390.bandcamp.com/album/lacunae", &root)); // page de l'album aussi indexée
    let loaded = try_load_album(url, &root).unwrap();
    assert_eq!(loaded.tracks.len(), 1);
    let p = loaded.tracks[0].local_file.clone().unwrap();
    assert!(p.exists());
    assert!(fs::metadata(&p).unwrap().len() > 100_000); // vrai mp3
    let _ = fs::remove_dir_all(&root);
}

/// Dossier temporaire propre à chaque test (les tests s'exécutent en parallèle).
fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bandoxyde-offline-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn info(url: &str, artist: &str, title: &str) -> AlbumInfo {
    AlbumInfo { url: url.into(), artist: artist.into(), title: title.into(), ..Default::default() }
}

/// Simule un album déjà téléchargé dans `dir` (album.json + une piste).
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
fn index_partage_suit_le_fichier() {
    let root = tmp("shared-index");
    assert!(shared_index(&root).albums.is_empty()); // pas de fichier : index vide
    let entry = IndexEntry { dir: root.join("a"), title: "T".into(), artist: "A".into(), at: 1, tracks: 1, expected: 0 };
    let mut idx = Index::default();
    idx.albums.insert("u1".into(), entry.clone());
    save_index(&root, &idx).unwrap();
    assert!(shared_index(&root).albums.contains_key("u1")); // écriture vue tout de suite
    assert!(Arc::ptr_eq(&shared_index(&root), &shared_index(&root)), "pas de relecture tant que le fichier ne change pas");
    idx.albums.insert("u2".into(), entry);
    save_index(&root, &idx).unwrap();
    assert!(shared_index(&root).albums.contains_key("u2"));
    fs::remove_file(root.join("index.json")).unwrap();
    assert!(shared_index(&root).albums.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn pages_telechargees_liste_chaque_page_indexee_avec_son_dossier() {
    let root = tmp("downloaded-pages");
    let roots = vec![root.clone()];
    assert!(downloaded_pages(&roots).is_empty()); // pas d'index : rien
    let entry = |dir: &str| IndexEntry { dir: root.join(dir), title: "T".into(), artist: "A".into(), at: 1, tracks: 1, expected: 0 };
    let mut idx = Index::default();
    idx.albums.insert("album".into(), entry("a"));
    idx.albums.insert("morceau".into(), entry("a")); // le même dossier, via la page d'un morceau
    idx.albums.insert("autre".into(), entry("b"));
    save_index(&root, &idx).unwrap();
    let pages = downloaded_pages(&roots);
    assert_eq!(pages.len(), 3);
    let page = |dir: &str| Some(DownloadedPage { root: root.clone(), dir: root.join(dir) });
    assert_eq!(pages.get("album").cloned(), page("a"));
    assert_eq!(pages.get("morceau").cloned(), page("a"));
    assert_eq!(pages.get("autre").cloned(), page("b"));
    assert_eq!(pages.get("absente"), None);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn pages_telechargees_couvre_chaque_racine_et_la_premiere_l_emporte() {
    let (new_root, old_root) = (tmp("pages-new"), tmp("pages-old"));
    let entry =
        |root: &Path, dir: &str| IndexEntry { dir: root.join(dir), title: "T".into(), artist: "A".into(), at: 1, tracks: 1, expected: 2 };
    let mut old = Index::default();
    old.albums.insert("ancien".into(), entry(&old_root, "x"));
    old.albums.insert("commun".into(), entry(&old_root, "y"));
    save_index(&old_root, &old).unwrap();
    let mut new = Index::default();
    new.albums.insert("commun".into(), entry(&new_root, "z"));
    save_index(&new_root, &new).unwrap();
    let pages = downloaded_pages(&[new_root.clone(), old_root.clone()]);
    assert_eq!(pages.len(), 2);
    // Un album resté dans l'ancien dossier est retrouvé, avec SA racine (c'est là qu'un retéléchargement doit écrire).
    assert_eq!(pages.get("ancien"), Some(&DownloadedPage { root: old_root.clone(), dir: old_root.join("x") }));
    // Présent dans les deux : la racine passée en premier l'emporte.
    assert_eq!(pages.get("commun"), Some(&DownloadedPage { root: new_root.clone(), dir: new_root.join("z") }));
    let _ = fs::remove_dir_all(&new_root);
    let _ = fs::remove_dir_all(&old_root);
}

#[test]
fn album_telecharge_retrouve_dans_la_premiere_racine_qui_le_contient() {
    let (new_root, old_root) = (tmp("load-roots-new"), tmp("load-roots-old"));
    let (ancien, commun) = ("https://a.bandcamp.com/album/ancien", "https://a.bandcamp.com/album/commun");
    let entry = |dir: &Path| IndexEntry { dir: dir.to_path_buf(), title: "T".into(), artist: "A".into(), at: 1, tracks: 1, expected: 0 };
    let (dir_ancien, dir_commun_ancien, dir_commun_nouveau) = (old_root.join("x"), old_root.join("y"), new_root.join("z"));
    fake_downloaded(&dir_ancien, ancien, "A", "Ancien");
    fake_downloaded(&dir_commun_ancien, commun, "A", "Commun (ancien dossier)");
    fake_downloaded(&dir_commun_nouveau, commun, "A", "Commun (nouveau dossier)");
    let mut old = Index::default();
    old.albums.insert(ancien.into(), entry(&dir_ancien));
    old.albums.insert(commun.into(), entry(&dir_commun_ancien));
    save_index(&old_root, &old).unwrap();
    let mut new = Index::default();
    new.albums.insert(commun.into(), entry(&dir_commun_nouveau));
    save_index(&new_root, &new).unwrap();

    let roots = vec![new_root.clone(), old_root.clone()];
    // Un album resté dans l'ancien dossier est retrouvé, avec la racine qui l'a fourni.
    let (album, root) = try_load_album_in_roots(ancien, &roots).unwrap();
    assert_eq!(album.info.title, "Ancien");
    assert_eq!(root, old_root.as_path());
    // Présent dans les deux racines : la première l'emporte.
    let (album, root) = try_load_album_in_roots(commun, &roots).unwrap();
    assert_eq!(album.info.title, "Commun (nouveau dossier)");
    assert_eq!(root, new_root.as_path());
    // Absent partout, ou aucune racine : rien.
    assert!(try_load_album_in_roots("https://a.bandcamp.com/album/absent", &roots).is_none());
    assert!(try_load_album_in_roots(ancien, &[]).is_none());
    let _ = fs::remove_dir_all(&new_root);
    let _ = fs::remove_dir_all(&old_root);
}

#[test]
fn find_local_track_avec_plusieurs_cles_d_index_par_album() {
    let root = tmp("several-keys");
    let dir = root.join("Noah").join("Lacunae");
    fake_downloaded(&dir, "https://noah390.bandcamp.com/album/lacunae", "Noah", "Lacunae");
    let entry = IndexEntry { dir: dir.clone(), title: "Lacunae".into(), artist: "Noah".into(), at: 1, tracks: 1, expected: 0 };
    let mut idx = Index::default();
    // Le même dossier sous plusieurs clés : page de l'album et pages de morceaux.
    for key in [
        "https://noah390.bandcamp.com/album/lacunae",
        "https://noah390.bandcamp.com/track/lacunae",
        "https://noah390.bandcamp.com/track/autre",
    ] {
        idx.albums.insert(key.into(), entry.clone());
    }
    let roots = vec![root.clone()];
    // Titre inconnu : la piste est retrouvée par son numéro grâce à l'adresse de SA page, quel que soit l'ordre
    // dans lequel la table d'index est parcourue (clé « par titre » vue avant ou après la clé « par adresse »).
    let mut net = sample_album("https://noah390.bandcamp.com/album/lacunae").tracks[0].clone();
    net.title = "Titre inconnu".into();
    net.url = Some("https://noah390.bandcamp.com/track/lacunae".into());
    for _ in 0..20 {
        // Chaque relecture de l'index construit une table à l'ordre d'itération différent.
        save_index(&root, &idx).unwrap();
        assert!(find_local_track(&net, &roots).is_some());
    }
    // Ni titre, ni page, ni album connus : rien.
    net.url = None;
    net.album = "Ailleurs".into();
    assert!(find_local_track(&net, &roots).is_none());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn find_local_track_par_titre_d_album_sans_casse_ni_espaces_via_la_table_inverse() {
    let root = tmp("by-title");
    let dir = root.join("Noah").join("Lacunae");
    fake_downloaded(&dir, "https://noah390.bandcamp.com/album/lacunae", "Noah", "Lacunae");
    let entry = IndexEntry { dir: dir.clone(), title: "  LACUNAE ".into(), artist: "Noah".into(), at: 1, tracks: 1, expected: 0 };
    let mut idx = Index::default();
    idx.albums.insert("https://noah390.bandcamp.com/album/lacunae".into(), entry);
    save_index(&root, &idx).unwrap();
    let roots = vec![root.clone()];
    // Aucune adresse de page connue : seul le titre d'album de la piste, comparé rogné et sans casse, retrouve le dossier.
    let mut net = sample_album("https://noah390.bandcamp.com/album/lacunae").tracks[0].clone();
    net.url = None;
    net.album_url = None;
    net.album = " lacunae".into();
    assert!(find_local_track(&net, &roots).is_some());
    // La table inverse est dérivée : `shared_index` la remplit, `index.json` ne la contient pas.
    assert_eq!(shared_index(&root).by_title.get("lacunae"), Some(&vec![dir.clone()]));
    assert!(!fs::read_to_string(root.join("index.json")).unwrap().contains("by_title"));
    // Autre titre d'album, ou titre vide : rien.
    net.album = "Ailleurs".into();
    assert!(find_local_track(&net, &roots).is_none());
    net.album = String::new();
    assert!(find_local_track(&net, &roots).is_none());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn list_albums_prefere_la_page_d_album() {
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
        // Chaque relecture construit une table à l'ordre d'itération différent.
        save_index(&root, &idx).unwrap();
        let listed = list_albums(std::slice::from_ref(&root));
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].page_url, "https://noah390.bandcamp.com/album/lacunae");
    }
    // Sans page d'album connue : la première par ordre alphabétique, toujours la même.
    idx.albums.remove("https://noah390.bandcamp.com/album/lacunae");
    for _ in 0..20 {
        save_index(&root, &idx).unwrap();
        assert_eq!(list_albums(std::slice::from_ref(&root))[0].page_url, "https://noah390.bandcamp.com/track/aaa");
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn noms_plafonnes_en_octets_pas_en_caracteres() {
    // 80 émojis = 320 octets : dépasserait les 255 octets d'un nom de fichier.
    let long = "🎵".repeat(80);
    let s = sanitize(&long);
    assert!(s.len() <= MAX_NAME_BYTES, "{} octets", s.len());
    assert!(!s.is_empty() && s.chars().all(|c| c == '🎵'), "aucun caractère coupé en deux");
    // Même chose avec des caractères sur 3 octets.
    assert!(sanitize(&"酒".repeat(80)).len() <= MAX_NAME_BYTES);
    // Le nom de fichier complet, avec son préfixe, son extension et le suffixe du fichier temporaire, tient.
    let file = format!("{:02} - {}.mp3", 12, s);
    assert!(file.len() + 8 <= 255, "{} octets", file.len());
    // Les noms ordinaires ne changent pas.
    assert_eq!(sanitize("Resurrection Song"), "Resurrection Song");
}

#[test]
fn albums_differents_ne_partagent_jamais_un_dossier() {
    let root = tmp("collision");
    let a = info("https://x.bandcamp.com/album/a", "AC/DC", "Live");
    let b = info("https://y.bandcamp.com/album/b", "AC:DC", "Live"); // même nom une fois nettoyé
    let dir_a = album_dir_for(&a, &root);
    assert_eq!(dir_a, album_dir_for(&b, &root), "libre : même chemin");
    fake_downloaded(&dir_a, &a.url, "AC/DC", "Live");
    // L'album A retrouve SON dossier ; l'album B reçoit un autre dossier.
    assert_eq!(album_dir_for(&a, &root), dir_a);
    let dir_b = album_dir_for(&b, &root);
    assert_ne!(dir_b, dir_a);
    assert!(dir_b.file_name().unwrap().to_string_lossy().ends_with("(2)"));
    fake_downloaded(&dir_b, &b.url, "AC:DC", "Live");
    assert_eq!(album_dir_for(&b, &root), dir_b, "B retrouve aussi son dossier");
    // Un dossier existant sans album.json (étranger) n'est jamais réutilisé.
    let foreign = root.join("Inconnu").join("Disque");
    fs::create_dir_all(&foreign).unwrap();
    fs::write(foreign.join("note.txt"), b"mine").unwrap();
    let c = info("https://z.bandcamp.com/album/c", "Inconnu", "Disque");
    assert_ne!(album_dir_for(&c, &root), foreign);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn permutation_ne_remplace_l_ancien_album_que_si_le_nouveau_est_en_place() {
    let root = tmp("swap");
    let dir = root.join("Artiste").join("Album");
    let staging = sibling_for(&dir, "part");
    fake_downloaded(&dir, "https://x.bandcamp.com/album/a", "Artiste", "Album");
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("nouveau.txt"), b"neuf").unwrap();
    swap_into_place(&staging, &dir).unwrap();
    assert!(dir.join("nouveau.txt").exists(), "le nouvel album est en place");
    assert!(!dir.join("album.json").exists(), "l'ancien contenu a été remplacé");
    assert!(!staging.exists() && !sibling_for(&dir, "old").exists(), "pas de reste");

    // Échec de la mise en place (le dossier temporaire n'existe pas) : l'ancien album est intact.
    fake_downloaded(&root.join("B").join("Album"), "https://y.bandcamp.com/album/b", "B", "Album");
    let missing = sibling_for(&root.join("B").join("Album"), "part");
    assert!(swap_into_place(&missing, &root.join("B").join("Album")).is_err());
    assert!(root.join("B").join("Album").join("album.json").exists(), "l'ancien album est conservé");
    assert!(root.join("B").join("Album").join("01 - x.mp3").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn dossiers_temporaire_et_de_secours_jamais_confondus_avec_un_album() {
    let root = tmp("siblings");
    // L'album « Foo » écrit dans `.Foo.part` et sauvegarde dans `.Foo.old` ; « Foo.part » et « Foo.old » sont d'autres albums.
    let foo = album_dir_for(&info("https://x.bandcamp.com/album/foo", "Artiste", "Foo"), &root);
    for (title, suffix) in [("Foo.part", "part"), ("Foo.old", "old")] {
        let other = album_dir_for(&info("https://x.bandcamp.com/album/autre", "Artiste", title), &root);
        assert_ne!(sibling_for(&foo, suffix), other, "« {title} » ne doit pas être le dossier temporaire de « Foo »");
        // Quel que soit le titre, aucun dossier d'album ne commence par un point : le nom réservé est hors de portée.
        assert!(!other.file_name().unwrap().to_string_lossy().starts_with('.'));
    }
    assert!(sibling_for(&foo, "part").file_name().unwrap().to_string_lossy().starts_with('.'));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn album_json_ne_peut_pas_pointer_hors_de_son_dossier() {
    let root = tmp("paths");
    let dir = root.join("A").join("B");
    fake_downloaded(&dir, "https://x.bandcamp.com/album/a", "A", "B");
    // album.json modifié à la main : un chemin absolu et un chemin avec `..`.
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
    assert_eq!(loaded.tracks.len(), 1, "seule la piste légitime est gardée");
    assert!(loaded.tracks[0].local_file.as_ref().unwrap().starts_with(&dir));
    assert!(is_safe_relative(Path::new("01 - Titre.mp3")));
    assert!(!is_safe_relative(Path::new("/etc/passwd")));
    assert!(!is_safe_relative(Path::new("../x")));
    assert!(!is_safe_relative(Path::new("a/../../x")));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn album_json_demesure_est_refuse_sans_etre_charge() {
    let root = tmp("album-json-plafond");
    let dir = root.join("A").join("B");
    fake_downloaded(&dir, "https://x.bandcamp.com/album/a", "A", "B");
    assert!(album_from_dir(&dir).is_ok());
    // Plus gros que le plafond (fichier creux : presque rien n'est écrit sur le disque) : refusé, pas lu en entier en mémoire.
    fs::File::options().write(true).open(dir.join("album.json")).unwrap().set_len(MAX_ALBUM_JSON_BYTES + 1).unwrap();
    let e = album_from_dir(&dir).unwrap_err();
    assert!(format!("{e:#}").contains("trop volumineux"), "{e:#}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn delete_album_retire_dossier_et_entrees_d_index() {
    let root = std::env::temp_dir().join(format!("bandoxyde-test-del-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let dir = root.join("Artiste").join("Album");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("album.json"), "{}").unwrap();
    fs::write(dir.join("01 - A.mp3"), "x").unwrap();
    let mut idx = Index::default();
    let entry = || IndexEntry { dir: dir.clone(), title: "Album".into(), artist: "Artiste".into(), at: 0, tracks: 1, expected: 0 };
    idx.albums.insert("https://a.bandcamp.com/album/x".into(), entry());
    idx.albums.insert("https://a.bandcamp.com/track/y".into(), entry());
    save_index(&root, &idx).unwrap();
    delete_album(&dir, std::slice::from_ref(&root)).unwrap();
    assert!(!dir.exists());
    assert!(load_index(&root).albums.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn delete_album_refuse_hors_racines_et_non_albums() {
    let base = std::env::temp_dir().join(format!("bandoxyde-test-refuse-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("root");
    let outside = base.join("ailleurs");
    let plain = root.join("pas-un-album");
    for d in [&outside, &plain] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(outside.join("album.json"), "{}").unwrap();
    assert!(delete_album(&outside, std::slice::from_ref(&root)).is_err());
    assert!(outside.exists());
    assert!(delete_album(&plain, std::slice::from_ref(&root)).is_err());
    assert!(delete_album(&root, std::slice::from_ref(&root)).is_err()); // la racine elle-même
    assert!(plain.exists());
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn delete_albums_retire_tout_et_le_dossier_d_artiste_vide() {
    let base = std::env::temp_dir().join(format!("bandoxyde-test-delmany-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("root");
    let dirs: Vec<PathBuf> = ["A1", "A2"].iter().map(|n| root.join("Artiste").join(n)).collect();
    for d in &dirs {
        fs::create_dir_all(d).unwrap();
        fs::write(d.join("album.json"), "{}").unwrap();
    }
    let bad = root.join("Artiste").join("pas-un-album");
    fs::create_dir_all(&bad).unwrap();
    let mut all = dirs.clone();
    all.push(bad.clone());
    let (n, errors) = delete_albums(&all, std::slice::from_ref(&root));
    assert_eq!((n, errors.len()), (2, 1));
    assert!(dirs.iter().all(|d| !d.exists()));
    assert!(bad.exists() && root.join("Artiste").exists(), "le dossier non vide est conservé");
    fs::remove_dir(&bad).unwrap();
    let (n, errors) = delete_albums(&[], std::slice::from_ref(&root));
    assert_eq!((n, errors.len()), (0, 0));
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn index_corrompu_mis_de_cote_avant_reecriture() {
    let root = std::env::temp_dir().join(format!("bandoxyde-test-corrupt-index-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    // Absent : index vide, rien n'est créé.
    assert!(load_index_for_update(&root).unwrap().albums.is_empty());
    // Illisible : le contenu est conservé à côté, l'index repart vide.
    fs::write(root.join("index.json"), b"{ pas du json").unwrap();
    assert!(load_index_for_update(&root).unwrap().albums.is_empty());
    assert!(!root.join("index.json").exists());
    let aside: Vec<_> = fs::read_dir(&root).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
    assert_eq!(aside.len(), 1);
    assert!(aside[0].file_name().unwrap().to_string_lossy().starts_with("index.json.corrupt-"));
    assert_eq!(fs::read(&aside[0]).unwrap(), b"{ pas du json");
    // Valide : relu tel quel.
    let mut idx = Index::default();
    idx.albums.insert("u".into(), IndexEntry { dir: root.join("d"), title: "T".into(), artist: "A".into(), at: 1, tracks: 1, expected: 0 });
    save_index(&root, &idx).unwrap();
    assert_eq!(load_index_for_update(&root).unwrap().albums.len(), 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn annulation_du_telechargement_reconnaissable() {
    let e = anyhow::Error::new(DownloadCancelled);
    assert!(e.downcast_ref::<DownloadCancelled>().is_some());
    assert_eq!(e.to_string(), "téléchargement annulé");
}

#[test]
fn list_albums_donne_taille_et_telechargements_partiels() {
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
    // Une piste obtenue sur trois annoncées : incomplet. Taille et date viennent du disque et de l'index.
    let a = listed(entry(1, 3));
    assert!(a.is_partial());
    assert_eq!((a.tracks, a.expected, a.bytes, a.at), (1, 3, on_disk, 7));
    // Complet, ou nombre attendu inconnu : jamais signalé.
    assert!(!listed(entry(1, 1)).is_partial());
    assert!(!listed(entry(1, 0)).is_partial());
    // Un `index.json` écrit avant l'ajout de `expected` se relit : le nombre attendu est alors inconnu.
    let old: Index = serde_json::from_str(r#"{"albums":{"u":{"dir":"/x","title":"T","artist":"A","at":1,"tracks":2}}}"#).unwrap();
    assert_eq!(old.albums["u"].expected, 0);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sort_albums_par_nom_ou_par_telechargement_le_plus_recent() {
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
    // De A à Z : accents et casse ignorés, « Emilie » et « Émilie » ne font qu'un artiste (leurs albums se suivent).
    sort_albums(&mut v, false);
    assert_eq!(names(&v), ["alpha A", "Emilie A", "Émilie Z", "Zed A", "Zed B"]);
    // Dernier téléchargé : l'artiste du téléchargement le plus récent d'abord, ses albums du plus récent au plus ancien.
    sort_albums(&mut v, true);
    assert_eq!(names(&v), ["Émilie Z", "Emilie A", "Zed A", "Zed B", "alpha A"]);
}
