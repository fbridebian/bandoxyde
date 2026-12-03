//! Menus des lignes de Collection, Souhaits et Explorer : albums, artistes dont les albums sont connus, artistes de l'Explorer.

use super::{menu_item, open_in_browser, show_add_popover, with_artist_urls, MenuCtx};
use crate::prelude::*;

/// Entrées du menu d'un album ou d'un morceau.
pub(super) fn fill_album_menu(ctx: &MenuCtx, pop: &gtk::Popover, col: &gtk::Box, more: &gtk::Button, url: String, title: String) {
    let MenuCtx { ui, load_url, enqueue, .. } = ctx.clone();
    let Ui { state, ev_tx, window, .. } = ui.clone();
    menu_item(
        pop,
        col,
        "Lire",
        glib::clone!(
            #[strong]
            load_url,
            #[strong]
            url,
            move || load_url(url.clone())
        ),
    );
    menu_item(
        pop,
        col,
        "Ajouter à la file",
        glib::clone!(
            #[strong]
            enqueue,
            #[strong]
            url,
            #[strong]
            title,
            move || enqueue(title.clone(), vec![url.clone()])
        ),
    );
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
            url,
            move || show_add_popover(&more, vec![url.clone()], &url, &ev_tx, &state)
        ),
    );
    if bandcamp::page_kind(&url).is_some() {
        // ♥ : ajoute aux souhaits Bandcamp, ou retire s'il y est déjà. Grisé pour un album déjà possédé.
        let wished = ui.wish_view.has_url(&url);
        let owned = !wished && ui.col_view.has_url(&url);
        let label = if wished { "Retirer des souhaits" } else { "Ajouter aux souhaits" };
        let b = menu_item(
            pop,
            col,
            label,
            glib::clone!(
                #[strong]
                ui,
                #[strong]
                url,
                #[strong]
                title,
                move || {
                    toggle_wishlist(&ui, url.clone(), title.clone());
                }
            ),
        );
        if owned {
            b.set_sensitive(false);
            b.set_tooltip_text(Some("Déjà dans ta collection"));
        }
    }
    menu_item(
        pop,
        col,
        "Télécharger (mp3)",
        glib::clone!(
            #[strong]
            ui,
            #[strong]
            url,
            move || download_page(&ui, url.clone())
        ),
    );
    menu_item(
        pop,
        col,
        "Ouvrir sur Bandcamp",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            move || open_in_browser(&window, &url, &ev_tx)
        ),
    );
}

/// Entrées du menu d'un artiste de Collection / Souhaits (albums déjà connus).
pub(super) fn fill_artist_menu(ctx: &MenuCtx, pop: &gtk::Popover, col: &gtk::Box, more: &gtk::Button, name: String, urls: Vec<String>) {
    let MenuCtx { ui, load_artist, enqueue, .. } = ctx.clone();
    let Ui { state, ev_tx, window, .. } = ui.clone();
    menu_item(
        pop,
        col,
        "Lire tous les albums",
        glib::clone!(
            #[strong]
            load_artist,
            #[strong]
            name,
            #[strong]
            urls,
            move || load_artist(name.clone(), urls.clone())
        ),
    );
    menu_item(
        pop,
        col,
        "Ajouter à la file",
        glib::clone!(
            #[strong]
            enqueue,
            #[strong]
            name,
            #[strong]
            urls,
            move || enqueue(name.clone(), urls.clone())
        ),
    );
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
    menu_item(
        pop,
        col,
        "Télécharger tous les albums (mp3)",
        glib::clone!(
            #[strong]
            ui,
            #[strong]
            name,
            #[strong]
            urls,
            move || confirm_artist_download(&ui, &name, urls.clone())
        ),
    );
    let page = urls.first().map(|u| bandcamp::origin_of(u)).unwrap_or_default();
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

/// Entrées du menu d'un artiste de l'Explorer : ses albums sont cherchés sur Bandcamp au moment de l'action (`with_artist_urls`).
pub(super) fn fill_remote_artist_menu(ctx: &MenuCtx, pop: &gtk::Popover, col: &gtk::Box, more: &gtk::Button, name: String, url: String) {
    let MenuCtx { ui, load_artist, enqueue, .. } = ctx.clone();
    let Ui { state, ev_tx, window, .. } = ui.clone();
    menu_item(
        pop,
        col,
        "Lire tous les albums",
        glib::clone!(
            #[strong]
            load_artist,
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            url,
            move || {
                with_artist_urls(
                    name.clone(),
                    url.clone(),
                    ev_tx.clone(),
                    glib::clone!(
                        #[strong]
                        load_artist,
                        #[strong]
                        name,
                        move |urls| load_artist(name, urls)
                    ),
                );
            }
        ),
    );
    menu_item(
        pop,
        col,
        "Ajouter à la file",
        glib::clone!(
            #[strong]
            enqueue,
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            url,
            move || {
                with_artist_urls(
                    name.clone(),
                    url.clone(),
                    ev_tx.clone(),
                    glib::clone!(
                        #[strong]
                        enqueue,
                        #[strong]
                        name,
                        move |urls| enqueue(name, urls)
                    ),
                );
            }
        ),
    );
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
            name,
            #[strong]
            url,
            move || {
                let show = glib::clone!(
                    #[strong]
                    more,
                    #[strong]
                    ev_tx,
                    #[strong]
                    state,
                    #[strong]
                    name,
                    move |urls: Vec<String>| {
                        let label = format!("{} album(s) de {name}", urls.len());
                        show_add_popover(&more, urls, &label, &ev_tx, &state);
                    }
                );
                with_artist_urls(name.clone(), url.clone(), ev_tx.clone(), show);
            }
        ),
    );
    menu_item(
        pop,
        col,
        "Télécharger tous les albums (mp3)",
        glib::clone!(
            #[strong]
            ui,
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            url,
            move || {
                let (ui, artist) = (ui.clone(), name.clone());
                with_artist_urls(name.clone(), url.clone(), ev_tx.clone(), move |urls| confirm_artist_download(&ui, &artist, urls));
            }
        ),
    );
    let page = bandcamp::origin_of(&url);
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
