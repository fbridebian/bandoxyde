//! Menus des lignes de Collection, Souhaits et Explorer : albums, artistes dont les albums sont connus, artistes de l'Explorer.

use super::{show_add_popover, with_artist_urls, Menu, MenuCtx};
use crate::prelude::*;

/// Entrées du menu d'un album ou d'un morceau.
pub(super) fn fill_album_menu(ctx: &MenuCtx, menu: &Menu<'_>, url: String, title: String) {
    let MenuCtx { ui, load_url, enqueue, .. } = ctx.clone();
    menu.item(
        "Lire",
        glib::clone!(
            #[strong]
            load_url,
            #[strong]
            url,
            move || load_url(url.clone())
        ),
    );
    menu.item(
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
    menu.add_to_local_playlist(vec![url.clone()], &url);
    if bandcamp::page_kind(&url).is_some() {
        // ♥ : ajoute aux souhaits Bandcamp, ou retire s'il y est déjà. Grisé pour un album déjà possédé.
        let wished = ui.pages.wish_view.has_url(&url);
        let owned = !wished && ui.pages.col_view.has_url(&url);
        let label = if wished { "Retirer des souhaits" } else { "Ajouter aux souhaits" };
        let b = menu.item(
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
    menu.item(
        "Télécharger (mp3)",
        glib::clone!(
            #[strong]
            ui,
            #[strong]
            url,
            move || download_page(&ui, url.clone())
        ),
    );
    menu.open_on_bandcamp(url);
}

/// Entrées du menu d'un artiste de Collection / Souhaits (albums déjà connus).
pub(super) fn fill_artist_menu(ctx: &MenuCtx, menu: &Menu<'_>, name: String, urls: Vec<String>) {
    let MenuCtx { ui, load_artist, enqueue, .. } = ctx.clone();
    menu.item(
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
    menu.item(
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
    menu.add_to_local_playlist(urls.clone(), &label);
    menu.item(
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
    menu.open_on_bandcamp(page);
}

/// Entrées du menu d'un artiste de l'Explorer : ses albums sont cherchés sur Bandcamp au moment de l'action (`with_artist_urls`).
pub(super) fn fill_remote_artist_menu(ctx: &MenuCtx, menu: &Menu<'_>, name: String, url: String) {
    let MenuCtx { ui, load_artist, enqueue, .. } = ctx.clone();
    let Ui { state, ev_tx, .. } = ui.clone();
    let more = menu.more.clone();
    menu.item(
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
    menu.item(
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
    menu.item(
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
    menu.item(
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
                let confirm = glib::clone!(
                    #[strong]
                    ui,
                    #[strong]
                    name,
                    move |urls: Vec<String>| confirm_artist_download(&ui, &name, urls)
                );
                with_artist_urls(name.clone(), url.clone(), ev_tx.clone(), confirm);
            }
        ),
    );
    let page = bandcamp::origin_of(&url);
    menu.open_on_bandcamp(page);
}
