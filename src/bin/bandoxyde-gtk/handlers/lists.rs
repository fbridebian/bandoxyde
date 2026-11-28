//! Collection, Souhaits, playlists du compte et lecteurs de fond des lieux et des tags.

use crate::prelude::*;

/// Lecteurs de fond : lieux d'artistes et tags d'albums (résultats, fins de lecture, reprise des clés en attente).
pub(super) fn on_bg_reads(ui: &Ui, ev: Event) {
    let Ui { toasts, col_view, wish_view, ev_tx, .. } = ui;
    match ev {
        Event::Location(origin, result) => {
            let locs = &col_view.locs; // même table pour Collection et Souhaits
            match result {
                Ok(loc) => {
                    let raw = loc.unwrap_or_default();
                    let folded = library::fold(&raw);
                    locs.map.borrow_mut().insert(origin, (raw, folded));
                }
                Err(_) => {
                    locs.loc_read.failed.borrow_mut().insert(origin);
                }
            }
            for lv in [col_view, wish_view] {
                if !lv.loc_query.borrow().is_empty() {
                    // Un lieu lu ne peut qu'ajouter des correspondances (inconnu = hors filtre) : seuls les éléments
                    // écartés sont réévalués.
                    lv.filter.changed(gtk::FilterChange::LessStrict);
                }
                update_status(lv);
            }
        }
        Event::Tags(url, result) => {
            let locs = &col_view.locs;
            match result {
                Ok(t) => {
                    locs.tags.borrow_mut().insert(url, fold_tags(&t));
                }
                Err(_) => {
                    locs.tag_read.failed.borrow_mut().insert(url);
                }
            }
            for lv in [col_view, wish_view] {
                if !lv.tag_query.borrow().is_empty() {
                    // Même principe que pour les lieux : des tags lus ne font qu'ajouter des correspondances.
                    lv.filter.changed(gtk::FilterChange::LessStrict);
                }
                update_status(lv);
            }
        }
        Event::TagsDone { aborted, last_error } => {
            col_view.locs.tag_read.busy.set(false);
            if aborted {
                let cause = last_error.map(|e| format!(" Dernière erreur : {e}.")).unwrap_or_default();
                let retry = "Modifie le champ « Tag » pour réessayer.";
                toasts.add_toast(toast(&format!("Lecture des tags interrompue (erreurs réseau).{cause} {retry}")));
                col_view.locs.tag_read.failed.borrow_mut().clear();
            } else {
                sync_tags(col_view, wish_view, ev_tx);
            }
            update_status(col_view);
            update_status(wish_view);
        }
        Event::LocationsDone { aborted } => {
            col_view.locs.loc_read.busy.set(false);
            if aborted {
                toasts.add_toast(toast("Lecture des lieux interrompue (erreurs réseau). Modifie le champ « Lieu » pour réessayer."));
                col_view.locs.loc_read.failed.borrow_mut().clear(); // le prochain essai repart de zéro
            } else {
                // Un champ « Lieu » modifié pendant la lecture peut avoir laissé des artistes en attente.
                sync_locations(col_view, wish_view, ev_tx);
            }
            update_status(col_view);
            update_status(wish_view);
        }
        _ => {}
    }
}

/// Collection, Souhaits et playlists du compte.
pub(super) fn on_lists(ui: &Ui, ev: Event) {
    let Ui { toasts, state, col_view, wish_view, pl_view, offline_prefetched, .. } = ui;
    match ev {
        Event::ListMsg { kind, msg } => {
            // Message tardif d'une session déjà fermée : on l'ignore.
            if state.identity.borrow().is_none() {
                return;
            }
            let lv = if kind == ListKind::Collection { &col_view } else { &wish_view };
            match msg {
                Msg::Replace(items) => lv.replace_items(items),
                Msg::Insert { at, items } => lv.insert_items(at, items),
            }
            update_status(lv);
            // La collection peut arriver après l'album affiché : l'icône « possédé » doit suivre aussi.
            sync_header_buttons(ui);
        }
        Event::SyncDone { kind, result } => {
            let lv = if kind == ListKind::Collection { &col_view } else { &wish_view };
            lv.syncing.set(false);
            lv.refresh_btn.set_sensitive(true);
            update_status(lv);
            match result {
                Err(msg) => toasts.add_toast(toast(&msg)),
                Ok(()) => {
                    // Cache hors ligne : après une synchro réussie, pré-télécharge en
                    // arrière-plan les infos d'album + pochettes (une fois par session).
                    if !offline_prefetched.replace(true) {
                        if let (Some(id), Some(fan)) = (identity(state), state.fan.borrow().clone()) {
                            thread::spawn(move || {
                                let _ = library::prefetch_offline(Some(&id), fan.id, library::DEFAULT_PREFETCH_MAX);
                            });
                        }
                    }
                }
            }
        }
        Event::Playlists { page, append } => {
            // Message tardif d'une session déjà fermée : on l'ignore.
            if state.identity.borrow().is_none() {
                return;
            }
            match page {
                Ok(PlaylistPage { items, next_cursor }) => {
                    let items: Vec<glib::BoxedAnyObject> = items.into_iter().map(playlist_object).collect();
                    if append {
                        let at = pl_view.store.n_items();
                        pl_view.store.splice(at, 0, &items);
                    } else {
                        pl_view.forget_tracks();
                        pl_view.store.splice(0, pl_view.store.n_items(), &items);
                    }
                    pl_view.more_btn.set_visible(next_cursor.is_some());
                    *pl_view.next_cursor.borrow_mut() = next_cursor;
                }
                Err(msg) => toasts.add_toast(toast(&msg)),
            }
            pl_view.syncing.set(false);
            pl_view.refresh_btn.set_sensitive(true);
            update_playlist_status(pl_view);
        }
        Event::PlaylistTracks { url, result } => pl_view.fill_tracks(&url, result),
        Event::PlaylistAlbums(result) => match result {
            Ok((title, urls)) => download_playlist_albums(ui, &format!("la playlist « {title} »"), urls),
            Err(msg) => toasts.add_toast(toast(&msg)),
        },
        _ => {}
    }
}
