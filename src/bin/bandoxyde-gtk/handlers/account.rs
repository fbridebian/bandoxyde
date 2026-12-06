//! Connexion, déconnexion et vérification de la session.

use crate::prelude::*;

/// Choisit l'onglet de départ au premier résultat de la vérification de session : Collection si la session est valide, Explorer
/// sinon (l'onglet Lecteur est vide au démarrage). Sans effet si la personne a déjà changé d'onglet (voir `wire_start_tab`),
/// par exemple en lançant un album, et sans effet aux résultats suivants (connexion ou déconnexion manuelle).
fn pick_start_tab(ui: &Ui, connected: bool) {
    if ui.start_tab_pending.replace(false) {
        ui.pages.view_stack.set_visible_child_name(if connected { TAB_COLLECTION } else { TAB_EXPLORER });
    }
}

/// Affiche (connecté) ou masque (déconnecté) les onglets Flux, Collection et Souhaits. À la déconnexion, si l'un d'eux est affiché,
/// on bascule d'abord sur Explorer. À appeler avant `pick_start_tab`, qui peut viser l'onglet Collection.
fn set_account_tabs(ui: &Ui, connected: bool) {
    let Ui { pages: PageViews { view_stack, feed_view, col_view, wish_view, .. }, .. } = ui;
    let children = [feed_view.root.clone().upcast::<gtk::Widget>(), col_view.root.clone().upcast(), wish_view.root.clone().upcast()];
    if !connected {
        let current = view_stack.visible_child();
        if current.is_some_and(|c| children.contains(&c)) {
            view_stack.set_visible_child_name(TAB_EXPLORER);
        }
    }
    for child in &children {
        view_stack.page(child).set_visible(connected);
    }
}

/// Connexion, déconnexion et vérification de la session.
pub(super) fn on_account(ui: &Ui, act: &Actions, ev: Event) {
    let Ui { toasts, state, window, tx, ev_tx, pages: PageViews { col_view, wish_view, pl_view, feed_view, view_stack, .. }, .. } = ui;
    let HeaderMenu { account_btn, account_item_label, account_status, .. } = ui.menu.as_ref();
    let Actions { request, request_playlists, request_feed, .. } = act;
    match ev {
        Event::ShowLogin => show_login(window, ev_tx.clone()),
        Event::NoAccount => {
            set_account_tabs(ui, false);
            pick_start_tab(ui, false);
            let _ = tx.send(Cmd::Identity(None));
            *state.identity.borrow_mut() = None;
            *state.fan.borrow_mut() = None;
            // Les lieux des artistes révèlent la collection : lecteur de fond arrêté, table vidée.
            col_view.locs.loc_read.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            col_view.locs.map.borrow_mut().clear();
            col_view.locs.loc_read.failed.borrow_mut().clear();
            col_view.locs.tag_read.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            col_view.locs.tags.borrow_mut().clear();
            col_view.locs.tag_read.failed.borrow_mut().clear();
            for lv in [&col_view, &wish_view] {
                lv.clear();
                lv.syncing.set(false);
                update_status(lv);
            }
            feed_view.clear();
            pl_view.clear_online(); // les playlists locales restent affichées
            pl_view.syncing.set(false);
            *pl_view.next_cursor.borrow_mut() = None;
            pl_view.more_btn.set_visible(false);
            pl_view.set_session(false);
            account_btn.set_tooltip_text(Some("Menu"));
            account_item_label.set_label("Se connecter");
            account_status.set_visible(false);
        }
        Event::Account(Ok(VerifiedAccount { fan, id, stored_in_file })) => {
            set_account_tabs(ui, true);
            pick_start_tab(ui, true);
            let _ = tx.send(Cmd::Identity(Some(id.clone())));
            account_btn.set_tooltip_text(Some(&format!("Menu · connecté : {}", fan.username)));
            account_item_label.set_label("Se déconnecter");
            account_status.set_label(&format!("Connecté en tant que « {} »", fan.username));
            account_status.set_visible(true);
            toasts.add_toast(toast(&format!("Connecté en tant que « {} »", fan.username)));
            // Même message que `bandoxyde login` : le cookie est un secret, la personne doit savoir qu'il est dans un fichier.
            if let Some(path) = stored_in_file {
                toasts.add_toast(toast(&format!(
                    "Trousseau indisponible : cookie enregistré dans {} (lecture réservée à ton utilisateur).",
                    path.display()
                )));
            }
            *state.identity.borrow_mut() = Some(id);
            *state.fan.borrow_mut() = Some(fan);
            for lv in [&col_view, &wish_view] {
                lv.clear();
                request(lv.kind, false);
            }
            pl_view.clear_online();
            pl_view.set_session(true);
            request_playlists(false);
            // Le flux n'est lu qu'à l'ouverture de l'onglet (voir `wire_feed`), sauf s'il est déjà affiché (connexion depuis cet onglet).
            feed_view.clear();
            if view_stack.visible_child_name().is_some_and(|n| n.as_str() == TAB_FEED) {
                request_feed(false);
            }
        }
        Event::Account(Err(msg)) => {
            pick_start_tab(ui, false);
            toasts.add_toast(toast(&msg));
        }
        _ => {}
    }
}
