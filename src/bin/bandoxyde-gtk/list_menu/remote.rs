//! Menus of the Collection, Wishlist and Explorer rows: albums, artists whose albums are known, Explorer artists.

use super::{show_add_popover, with_artist_urls, Menu, MenuCtx};
use crate::prelude::*;

/// Entries of an album or track menu.
pub(super) fn fill_album_menu(ctx: &MenuCtx, menu: &Menu<'_>, url: String, title: String) {
    let MenuCtx { ui, load_url, enqueue, .. } = ctx.clone();
    menu.item(
        "Play",
        glib::clone!(
            #[strong]
            load_url,
            #[strong]
            url,
            move || load_url(url.clone())
        ),
    );
    menu.item(
        "Add to the queue",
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
        // ♥: adds to the Bandcamp wishlist, or removes if already there. Greyed out for an album already owned.
        let wished = ui.pages.wish_view.has_url(&url);
        let owned = !wished && ui.pages.col_view.has_url(&url);
        let label = if wished { "Remove from the wishlist" } else { "Add to the wishlist" };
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
            b.set_tooltip_text(Some("Already in your collection"));
        }
    }
    menu.item(
        "Download (mp3)",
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

/// Entries of the menu of a Collection / Wishlist artist (albums already known).
pub(super) fn fill_artist_menu(ctx: &MenuCtx, menu: &Menu<'_>, name: String, urls: Vec<String>) {
    let MenuCtx { ui, load_artist, enqueue, .. } = ctx.clone();
    menu.item(
        "Play all the albums",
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
        "Add to the queue",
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
    let label = format!("{} album(s) by {name}", urls.len());
    menu.add_to_local_playlist(urls.clone(), &label);
    menu.item(
        "Download all the albums (mp3)",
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

/// Entries of the menu of an Explorer artist: their albums are looked up on Bandcamp when the action runs (`with_artist_urls`).
pub(super) fn fill_remote_artist_menu(ctx: &MenuCtx, menu: &Menu<'_>, name: String, url: String) {
    let MenuCtx { ui, load_artist, enqueue, .. } = ctx.clone();
    let Ui { state, ev_tx, .. } = ui.clone();
    let more = menu.more.clone();
    menu.item(
        "Play all the albums",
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
        "Add to the queue",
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
        "Add to a local playlist…",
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
                        let label = format!("{} album(s) by {name}", urls.len());
                        show_add_popover(&more, urls, &label, &ev_tx, &state);
                    }
                );
                with_artist_urls(name.clone(), url.clone(), ev_tx.clone(), show);
            }
        ),
    );
    menu.item(
        "Download all the albums (mp3)",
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
