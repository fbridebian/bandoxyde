//! Erreurs, notifications, téléchargements, Explorer, playlists locales et pochettes.

use crate::prelude::*;

/// Erreurs, notifications, Explorer, playlists locales et pochettes.
pub(super) fn on_misc(ui: &Ui, act: &Actions, ev: Event) {
    let Ui { toasts, covers, xv, downloading, batch_banner, .. } = ui;
    let Actions { rebuild_albums, rebuild_playlists, request, load_artist, .. } = act;
    match ev {
        Event::Error(msg) | Event::Info(msg) => {
            toasts.add_toast(toast(&msg));
        }
        Event::Wishlisted { added, url, result } => {
            match result {
                Ok(title) if added => {
                    toasts.add_toast(toast(&format!("« {title} » ajouté à tes souhaits.")));
                    request(ListKind::Wishlist, false); // l'onglet Souhaits récupère la nouveauté
                }
                Ok(title) => {
                    // Retrait : on l'enlève aussi de la liste affichée (le cache disque l'a déjà été par le thread).
                    ui.wish_view.remove_url(&url);
                    update_status(&ui.wish_view);
                    toasts.add_toast(toast(&format!("« {title} » retiré de tes souhaits.")));
                }
                Err(msg) => {
                    let what = if added { "Ajout aux souhaits" } else { "Retrait des souhaits" };
                    toasts.add_toast(toast(&format!("{what} impossible : {msg}")));
                }
            }
            sync_header_buttons(ui); // réactive aussi le ♥ (désactivé pendant la requête)
        }
        Event::BatchProgress { index, total, label } => {
            batch_banner.set_title(&progress_title(index, total, &label));
        }
        Event::BatchDone(summary) => {
            batch_banner.set_revealed(false);
            downloading.set(false);
            if summary.downloaded > 0 {
                rebuild_albums(); // onglet Téléchargés à jour
            }
            toasts.add_toast(toast(&summary.message()));
        }
        Event::DownloadDirChanged(result) => {
            if result.is_ok() {
                rebuild_albums(); // le dossier a changé : onglet Téléchargés à jour
            }
            let msg = match result {
                Ok(m) => m,
                Err(m) => format!("Erreur : {m}"),
            };
            toasts.add_toast(toast(&msg));
        }
        Event::ArtistUrls { name, result } => match result {
            Ok(urls) if !urls.is_empty() => load_artist(name, urls),
            Ok(_) => toasts.add_toast(toast(&format!("Aucun album trouvé pour « {name} »."))),
            Err(msg) => toasts.add_toast(toast(&format!("Erreur : {msg}"))),
        },
        Event::Explorer { mode, page, result, append, artist } => on_explorer(ui, mode, page, result, append, artist),
        Event::Places { query, result } => {
            // Réponse périmée (le texte a changé depuis la requête) : ignorée.
            if xv.loc.text().trim() != query {
                return;
            }
            match result {
                Ok(places) => fill_places(xv, places),
                Err(msg) => toasts.add_toast(toast(&msg)),
            }
        }
        Event::Local(result) => {
            if result.is_ok() {
                rebuild_playlists(); // une erreur n'a rien modifié : rien à relire
            }
            let msg = match result {
                Ok(m) => m,
                Err(m) => format!("Erreur : {m}"),
            };
            toasts.add_toast(toast(&msg));
        }
        Event::LocalPlaylists { generation, result } => {
            // Une lecture plus récente est en route : celle-ci est périmée.
            if !ui.pl_view.is_current_local(generation) {
                return;
            }
            match result {
                Ok(playlists) => ui.pl_view.replace_local(playlists),
                Err(e) => toasts.add_toast(toast(&format!("Playlists locales illisibles : {e}"))),
            }
        }
        Event::OfflineAlbumsChanged(result) => {
            rebuild_albums(); // même après une erreur : une suppression en lot a pu réussir en partie
            let msg = match result {
                Ok(m) => m,
                Err(m) => format!("Erreur : {m}"),
            };
            toasts.add_toast(toast(&msg));
        }
        Event::OfflineAlbums { albums, dir, downloaded } => {
            ui.offline_view.show(albums, dir, downloaded);
            // Chaque changement des albums téléchargés (téléchargement, suppression, autre dossier) passe par ici :
            // le bouton de téléchargement de l'en-tête suit.
            sync_header_buttons(ui);
        }
        Event::Cover(url, bytes) => covers.arrived(url, bytes),
        Event::CoverFailed(url) => covers.failed(&url),
        _ => {}
    }
}

/// Résultats de l'Explorer (recherche, discover, vue d'un artiste) : filtres visibles, lignes du store, statut.
fn on_explorer(ui: &Ui, mode: XMode, page: u32, result: Result<(Vec<XRow>, u64), String>, append: bool, artist: bool) {
    // Mise à jour différée à l'idle : évite de modifier la vue pendant la
    // présentation d'une frame (warning Gdk « discarded frame » au changement d'onglet).
    let Ui { toasts, xv, x_state, .. } = ui.clone();
    glib::idle_add_local_once(move || {
        xv.filters.set_visible(mode == XMode::Discover);
        // Filtre Tout / Artistes / Albums / Morceaux : pour toute recherche. La vue d'un artiste n'a pas de
        // bouton « Artistes » (elle ne liste que des albums et morceaux) : s'il était actif, retour à « Tout ».
        xv.artist_view.set(artist && mode == XMode::Search);
        xv.kind_bar.set_visible(mode == XMode::Search);
        xv.kind_row.set_visible(mode == XMode::Search);
        for (k, b) in &xv.kind_btns {
            if *k == Some(ItemKind::Artist) {
                b.set_visible(!xv.artist_view.get());
            }
        }
        if xv.artist_view.get() && xv.kind_mode.get() == Some(ItemKind::Artist) {
            xv.kind_btns[0].1.set_active(true);
        }
        xv.kind_filter.changed(gtk::FilterChange::Different);
        match result {
            Ok((rows, total)) => {
                let wrap = |items: Vec<XRow>| items.into_iter().map(glib::BoxedAnyObject::new).collect::<Vec<_>>();
                if append {
                    let at = xv.store.n_items();
                    xv.store.splice(at, 0, &wrap(rows));
                } else {
                    xv.store.splice(0, xv.store.n_items(), &wrap(rows));
                }
                *x_state.borrow_mut() = (page, total);
                let n = xv.store.n_items();
                // discover_web ne donne pas de total : « inconnu » (reste des pages) ou 0 (terminé).
                let total_unknown = total == discover::TOTAL_UNKNOWN || (total == 0 && n > 0);
                xv.status.set_label(&match mode {
                    XMode::Search => search_status(&xv.store, &xv.shown),
                    XMode::Discover if total_unknown => format!("{n} affiché(s)"),
                    XMode::Discover => format!("{n} affiché(s) sur {total}"),
                });
                xv.more_btn.set_visible(mode == XMode::Discover && (n as u64) < total);
            }
            Err(msg) => {
                xv.status.set_label(&format!("Erreur : {msg}"));
                toasts.add_toast(toast(&msg));
            }
        }
    });
}
