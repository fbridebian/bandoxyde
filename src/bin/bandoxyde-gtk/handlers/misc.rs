//! Erreurs, notifications, téléchargements, Explorer, Flux, playlists locales et pochettes.

use crate::prelude::*;

/// Erreurs, notifications, Explorer, playlists locales et pochettes.
pub(super) fn on_misc(ui: &Ui, act: &Actions, ev: Event) {
    let Ui { toasts, covers, pages: PageViews { explorer_view, .. }, download: DownloadState { downloading, batch_banner, .. }, .. } = ui;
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
                    ui.pages.wish_view.remove_url(&url);
                    update_status(&ui.pages.wish_view);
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
        Event::Feed { generation, page, append } => {
            // Réponse d'une lecture lancée avant une déconnexion : écartée.
            if generation != ui.pages.feed_view.generation.get() {
                return;
            }
            ui.pages.feed_view.set_loading(false);
            match page {
                Ok(page) => ui.pages.feed_view.show_page(page, append),
                Err(msg) => toasts.add_toast(toast(&format!("Flux : {msg}"))),
            }
        }
        Event::Explorer { mode, page, result, append, artist } => on_explorer(ui, mode, page, result, append, artist),
        Event::Places { query, result } => {
            // Réponse périmée (le texte a changé depuis la requête) : ignorée.
            if explorer_view.loc.text().trim() != query {
                return;
            }
            match result {
                Ok(places) => fill_places(explorer_view, places),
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
            if !ui.pages.pl_view.is_current_local(generation) {
                return;
            }
            match result {
                Ok(playlists) => ui.pages.pl_view.replace_local(playlists),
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
            ui.pages.offline_view.show(albums, dir, downloaded);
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
fn on_explorer(ui: &Ui, mode: ExplorerMode, page: u32, result: Result<(Vec<ExplorerRow>, u64), String>, append: bool, artist: bool) {
    // Mise à jour différée à l'idle : évite de modifier la vue pendant la
    // présentation d'une frame (warning Gdk « discarded frame » au changement d'onglet).
    let Ui { toasts, pages: PageViews { explorer_view, .. }, explorer: ExplorerState { discover_next_page, .. }, .. } = ui.clone();
    glib::idle_add_local_once(move || {
        explorer_view.filters.set_visible(mode == ExplorerMode::Discover);
        // Filtre Tout / Artistes / Albums / Morceaux : pour toute recherche. La vue d'un artiste n'a pas de
        // bouton « Artistes » (elle ne liste que des albums et morceaux) : s'il était actif, retour à « Tout ».
        explorer_view.artist_view.set(artist && mode == ExplorerMode::Search);
        explorer_view.kind_bar.set_visible(mode == ExplorerMode::Search);
        explorer_view.kind_row.set_visible(mode == ExplorerMode::Search);
        for (k, b) in &explorer_view.kind_btns {
            if *k == Some(ItemKind::Artist) {
                b.set_visible(!explorer_view.artist_view.get());
            }
        }
        if explorer_view.artist_view.get() && explorer_view.kind_mode.get() == Some(ItemKind::Artist) {
            explorer_view.kind_btns[0].1.set_active(true);
        }
        explorer_view.kind_filter.changed(gtk::FilterChange::Different);
        match result {
            Ok((rows, total)) => {
                let wrap = |items: Vec<ExplorerRow>| items.into_iter().map(glib::BoxedAnyObject::new).collect::<Vec<_>>();
                if append {
                    let at = explorer_view.store.n_items();
                    explorer_view.store.splice(at, 0, &wrap(rows));
                } else {
                    explorer_view.store.splice(0, explorer_view.store.n_items(), &wrap(rows));
                }
                discover_next_page.set(page);
                let n = explorer_view.store.n_items();
                // discover_web ne donne pas de total : « inconnu » (reste des pages) ou 0 (terminé).
                let total_unknown = total == discover::TOTAL_UNKNOWN || (total == 0 && n > 0);
                explorer_view.status.set_label(&match mode {
                    ExplorerMode::Search => search_status(&explorer_view.store, &explorer_view.shown),
                    ExplorerMode::Discover if total_unknown => format!("{n} affiché(s)"),
                    ExplorerMode::Discover => format!("{n} affiché(s) sur {total}"),
                });
                explorer_view.more_btn.set_visible(mode == ExplorerMode::Discover && (n as u64) < total);
            }
            Err(msg) => {
                explorer_view.status.set_label(&format!("Erreur : {msg}"));
                toasts.add_toast(toast(&msg));
            }
        }
    });
}
