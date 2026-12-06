//! Câblage de la fenêtre : compte, onglet de départ, menu d'en-tête, téléchargement de l'album affiché.

use crate::prelude::*;

/// Entrée de compte du menu (connexion / déconnexion) et vérification de la session au démarrage.
pub(crate) fn wire_account(ui: &Ui) {
    let Ui { state, window, ev_tx, pages: PageViews { col_view, .. }, .. } = ui.clone();
    let HeaderMenu { account_btn, account_item, .. } = ui.menu.as_ref().clone();
    // Lecteurs de fond des lieux et des tags : arrêtés dès le clic sur « Se déconnecter » (voir `Event::NoAccount`, qui les arrête aussi).
    let readers_stop = [col_view.locs.loc_read.stop.clone(), col_view.locs.tag_read.stop.clone()];
    // --- Compte : entrée du menu d'en-tête (connexion / déconnexion) et vérification au démarrage
    account_item.connect_clicked(glib::clone!(
        #[strong]
        state,
        #[strong]
        window,
        #[strong]
        ev_tx,
        #[strong]
        readers_stop,
        move |_| {
            account_btn.popdown();
            if state.identity.borrow().is_none() {
                return show_login(&window, ev_tx.clone());
            }
            let who = state.fan.borrow().as_ref().map(|f| f.username.clone()).unwrap_or_default();
            let d = adw::MessageDialog::builder()
                .transient_for(&window)
                .heading(format!("Connecté en tant que « {who} »"))
                .body(concat!(
                    "Se déconnecter supprime le cookie enregistré sur cet ordinateur, ",
                    "ainsi que les listes, tags, lieux, infos d'album et pochettes gardés en cache."
                ))
                .build();
            d.add_responses(&[("cancel", "Annuler"), ("logout", "Se déconnecter")]);
            d.set_response_appearance("logout", adw::ResponseAppearance::Destructive);
            d.set_close_response("cancel");
            d.connect_response(
                None,
                glib::clone!(
                    #[strong]
                    ev_tx,
                    #[strong]
                    readers_stop,
                    move |_, r| {
                        if r == "logout" {
                            for stop in &readers_stop {
                                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                            // Trousseau (D-Bus : peut attendre un déverrouillage) et suppression des caches du compte :
                            // jamais dans le fil de l'interface, sous peine de geler la fenêtre. Un cookie qui n'a pas pu être
                            // supprimé est signalé (il reviendrait au prochain lancement) ; la session, elle, se termine quand même.
                            spawn_events(&ev_tx, |ev_tx| {
                                let cookie = secrets::delete();
                                library::clear();
                                if let Err(e) = cookie {
                                    let _ = ev_tx.send_blocking(Event::Info(format!("Déconnecté, mais {}", err_text(e))));
                                }
                                let _ = ev_tx.send_blocking(Event::NoAccount);
                            });
                        }
                    }
                ),
            );
            d.present();
        }
    ));
    spawn_event(&ev_tx, || match secrets::load() {
        None => Event::NoAccount,
        Some(id) => match Account::new(&id).fan() {
            Ok((fan, _)) => Event::Account(Ok(VerifiedAccount { fan, id, stored_in_file: None })),
            Err(e) => Event::Account(Err(format!("Session Bandcamp refusée ({e:#}). Reconnecte-toi."))),
        },
    });
}

/// Dès que l'onglet affiché change (clic, raccourci, lecture d'un album…), l'onglet de départ n'est plus à choisir : voir `pick_start_tab`.
pub(crate) fn wire_start_tab(ui: &Ui) {
    let Ui { start_tab_pending, pages: PageViews { view_stack, .. }, .. } = ui.clone();
    view_stack.connect_visible_child_name_notify(glib::clone!(
        #[strong]
        start_tab_pending,
        move |_| start_tab_pending.set(false)
    ));
}

/// Entrées « Raccourcis clavier » et « À propos » du menu d'en-tête.
pub(crate) fn wire_menu(ui: &Ui) {
    let Ui { window, .. } = ui.clone();
    let HeaderMenu { account_btn, shortcuts_item, about_item, .. } = ui.menu.as_ref().clone();
    shortcuts_item.connect_clicked(glib::clone!(
        #[strong]
        account_btn,
        #[strong]
        window,
        move |_| {
            account_btn.popdown();
            show_shortcuts(&window);
        }
    ));
    about_item.connect_clicked(glib::clone!(
        #[strong]
        account_btn,
        #[strong]
        window,
        move |_| {
            account_btn.popdown();
            show_about(&window);
        }
    ));
}

/// Téléchargement mp3 de l'album affiché et dossier de téléchargement (entrée du menu d'en-tête).
pub(crate) fn wire_downloads(ui: &Ui) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui {
        queue: QueueView { album_header, .. },
        playback: PlaybackState { current_page_url, .. },
        download: DownloadState { batch_banner, batch_stop, .. },
        ..
    } = ui.clone();
    let HeaderMenu { account_btn, dir_item, .. } = ui.menu.as_ref().clone();
    // --- Téléchargement (album seul ou lot) : le bouton du bandeau demande l'arrêt (effectif après la piste en cours).
    batch_banner.connect_button_clicked(glib::clone!(
        #[strong]
        batch_banner,
        move |_| {
            batch_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            batch_banner.set_title("Annulation après la piste en cours…");
            batch_banner.set_button_label(None);
        }
    ));
    // --- Explorer : le bouton ⤓ télécharge les résultats affichés (même confirmation et même bandeau que les autres lots).
    // Deux boutons, une action : celui du discover (ligne des filtres) et celui de la recherche (ligne Tout / Albums / Morceaux).
    for btn in [&ui.pages.explorer_view.dl_btn, &ui.pages.explorer_view.kind_dl_btn] {
        btn.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| download_explorer_results(&ui, &ui.pages.explorer_view)
        ));
    }
    // --- Téléchargement de l'album affiché en mp3 (hors ligne), dans le dossier de téléchargement
    album_header.dl_btn.connect_clicked(glib::clone!(
        #[strong]
        current_page_url,
        #[strong]
        ui,
        move |_| {
            let url = current_page_url.borrow().clone();
            if bandcamp::page_kind(&url).is_none() {
                return;
            }
            download_page(&ui, url);
        }
    ));
    // --- Dossier de téléchargement mp3 (entrée du menu d'en-tête)
    dir_item.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |_| {
            account_btn.popdown();
            choose_download_dir(&ui);
        }
    ));
}
