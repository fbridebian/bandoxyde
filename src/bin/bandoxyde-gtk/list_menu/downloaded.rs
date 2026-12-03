//! Menus des lignes de l'onglet Téléchargés : albums et artistes déjà sur le disque (lecture sans réseau, dossier, suppression).

use super::{menu_item, open_in_browser, show_add_popover};
use crate::prelude::*;
use std::path::PathBuf;

/// Entrées du menu d'un album téléchargé : lire et ajouter à la file (depuis le disque), playlist locale, retélécharger (si des pistes
/// manquent), ouvrir le dossier, ouvrir sur Bandcamp (adresse de la page, d'après l'index) et supprimer du disque.
pub(super) fn fill_offline_album_menu(ui: &Ui, pop: &gtk::Popover, col: &gtk::Box, more: &gtk::Button, album: offline::OfflineAlbum) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui { state, ev_tx, window, .. } = ui.clone();
    let partial = album.is_partial();
    let offline::OfflineAlbum { page_url, dir, title, artist, .. } = album;
    menu_item(
        pop,
        col,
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
    menu_item(
        pop,
        col,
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
        menu_item(
            pop,
            col,
            "Ajouter à une playlist locale…",
            glib::clone!(
                #[strong]
                more,
                #[strong]
                ev_tx,
                #[strong]
                state,
                #[strong]
                page_url,
                move || show_add_popover(&more, vec![page_url.clone()], &label, &ev_tx, &state)
            ),
        );
    }
    if partial {
        menu_item(
            pop,
            col,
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
    menu_item(
        pop,
        col,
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
        menu_item(
            pop,
            col,
            "Ouvrir sur Bandcamp",
            glib::clone!(
                #[strong]
                window,
                #[strong]
                ev_tx,
                #[strong]
                page_url,
                move || open_in_browser(&window, &page_url, &ev_tx)
            ),
        );
    }
    col.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    menu_item(
        pop,
        col,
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
pub(super) fn fill_offline_artist_menu(
    ui: &Ui,
    pop: &gtk::Popover,
    col: &gtk::Box,
    more: &gtk::Button,
    name: String,
    albums: Vec<offline::OfflineAlbum>,
) {
    let Ui { state, ev_tx, window, .. } = ui.clone();
    let dirs: Vec<PathBuf> = albums.iter().map(|a| a.dir.clone()).collect();
    let urls: Vec<String> = albums.iter().map(|a| a.page_url.clone()).filter(|u| bandcamp::page_kind(u).is_some()).collect();
    menu_item(
        pop,
        col,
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
    menu_item(
        pop,
        col,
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
        menu_item(
            pop,
            col,
            "Ajouter à une playlist locale…",
            glib::clone!(
                #[strong]
                more,
                #[strong]
                ev_tx,
                #[strong]
                state,
                #[strong]
                urls,
                move || show_add_popover(&more, urls.clone(), &label, &ev_tx, &state)
            ),
        );
    }
    // Dossier de l'artiste : le parent de ses albums (le premier si les albums sont répartis dans plusieurs dossiers).
    if let Some(parent) = dirs.first().and_then(|d| d.parent()).map(PathBuf::from) {
        menu_item(
            pop,
            col,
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
        menu_item(
            pop,
            col,
            "Ouvrir sur Bandcamp",
            glib::clone!(
                #[strong]
                window,
                #[strong]
                ev_tx,
                move || open_in_browser(&window, &page, &ev_tx)
            ),
        );
    }
    col.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    menu_item(
        pop,
        col,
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
