//! Menus des lignes de l'onglet Téléchargés : albums et artistes déjà sur le disque (lecture sans réseau, dossier, suppression).

use super::Menu;
use crate::prelude::*;
use std::path::PathBuf;

/// Entrées du menu d'un album téléchargé : lire et ajouter à la file (depuis le disque), playlist locale, retélécharger (si des pistes
/// manquent), ouvrir le dossier, ouvrir sur Bandcamp (adresse de la page, d'après l'index) et supprimer du disque.
pub(super) fn fill_offline_album_menu(menu: &Menu<'_>, album: offline::OfflineAlbum) {
    let ui = menu.ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui { ev_tx, window, .. } = ui.clone();
    let partial = album.is_partial();
    let offline::OfflineAlbum { page_url, dir, title, artist, .. } = album;
    menu.item(
        "Lire",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            title,
            #[strong]
            dir,
            move || play_dirs(&ev_tx, title.clone(), vec![dir.clone()])
        ),
    );
    menu.item(
        "Ajouter à la file",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            title,
            #[strong]
            dir,
            move || enqueue_dirs(&ev_tx, title.clone(), vec![dir.clone()])
        ),
    );
    if bandcamp::page_kind(&page_url).is_some() {
        let label = format!("{artist} – {title}");
        menu.add_to_local_playlist(vec![page_url.clone()], &label);
    }
    if partial {
        menu.item(
            "Retélécharger",
            glib::clone!(
                #[strong]
                ui,
                #[strong]
                page_url,
                move || download_page(&ui, page_url.clone())
            ),
        );
    }
    menu.item(
        "Ouvrir le dossier",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            #[strong]
            dir,
            move || open_folder(Some(window.upcast_ref::<gtk::Window>()), &ev_tx, &dir)
        ),
    );
    if page_url.starts_with("https://") {
        menu.open_on_bandcamp(page_url);
    }
    menu.separator();
    menu.item(
        "Supprimer du disque…",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            move || confirm_delete_album(window.upcast_ref::<gtk::Window>(), &ev_tx, &title, &dir)
        ),
    );
}

/// Entrées du menu d'un artiste de l'onglet Téléchargés (tous ses albums téléchargés) : lire, ajouter à la file, playlist locale,
/// ouvrir son dossier, ouvrir sur Bandcamp et tout supprimer du disque.
pub(super) fn fill_offline_artist_menu(menu: &Menu<'_>, name: String, albums: Vec<offline::OfflineAlbum>) {
    let Ui { ev_tx, window, .. } = menu.ui.clone();
    let dirs: Vec<PathBuf> = albums.iter().map(|a| a.dir.clone()).collect();
    let urls: Vec<String> = albums.iter().map(|a| a.page_url.clone()).filter(|u| bandcamp::page_kind(u).is_some()).collect();
    menu.item(
        "Lire tous les albums",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            dirs,
            move || play_dirs(&ev_tx, name.clone(), dirs.clone())
        ),
    );
    menu.item(
        "Ajouter à la file",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            dirs,
            move || enqueue_dirs(&ev_tx, name.clone(), dirs.clone())
        ),
    );
    if !urls.is_empty() {
        let label = format!("{} album(s) de {name}", urls.len());
        menu.add_to_local_playlist(urls, &label);
    }
    // Dossier de l'artiste : le parent de ses albums (le premier si les albums sont répartis dans plusieurs dossiers).
    if let Some(parent) = dirs.first().and_then(|d| d.parent()).map(PathBuf::from) {
        menu.item(
            "Ouvrir le dossier de l'artiste",
            glib::clone!(
                #[strong]
                window,
                #[strong]
                ev_tx,
                move || open_folder(Some(window.upcast_ref::<gtk::Window>()), &ev_tx, &parent)
            ),
        );
    }
    if let Some(first) = albums.iter().map(|a| a.page_url.as_str()).find(|u| u.starts_with("https://")) {
        let page = bandcamp::origin_of(first);
        menu.open_on_bandcamp(page);
    }
    menu.separator();
    menu.item(
        "Supprimer tous les albums…",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            move || confirm_delete_artist(window.upcast_ref::<gtk::Window>(), &ev_tx, &name, &dirs)
        ),
    );
}
