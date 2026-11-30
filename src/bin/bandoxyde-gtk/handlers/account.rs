//! Connexion, déconnexion et vérification de la session.

use crate::prelude::*;

/// Choisit l'onglet de départ au premier résultat de la vérification de session : Collection si la session est valide, Explorer
/// sinon (l'onglet Lecteur est vide au démarrage). Sans effet si la personne a déjà changé d'onglet (voir `wire_start_tab`),
/// par exemple en lançant un album, et sans effet aux résultats suivants (connexion ou déconnexion manuelle).
fn pick_start_tab(ui: &Ui, connected: bool) {
    if ui.start_tab_pending.replace(false) {
        ui.view_stack.set_visible_child_name(if connected { "collection" } else { "explorer" });
    }
}

/// Connexion, déconnexion et vérification de la session.
pub(super) fn on_account(ui: &Ui, act: &Actions, ev: Event) {
    let Ui { account_btn, account_item_label, account_status, toasts, state, col_view, wish_view, pl_view, window, tx, ev_tx, .. } = ui;
    let Actions { request, request_playlists, .. } = act;
    match ev {
        Event::ShowLogin => show_login(window, ev_tx.clone()),
        Event::NoAccount => {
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
                lv.root.set_visible_child_name("login");
                update_status(lv);
            }
            pl_view.store.remove_all();
            pl_view.forget_tracks();
            pl_view.syncing.set(false);
            *pl_view.next_cursor.borrow_mut() = None;
            pl_view.more_btn.set_visible(false);
            pl_view.root.set_visible_child_name("login");
            update_playlist_status(pl_view);
            account_btn.set_tooltip_text(Some("Menu"));
            account_item_label.set_label("Se connecter");
            account_status.set_visible(false);
        }
        Event::Account(Ok((fan, id, _persist))) => {
            pick_start_tab(ui, true);
            let _ = tx.send(Cmd::Identity(Some(id.clone())));
            account_btn.set_tooltip_text(Some(&format!("Menu · connecté : {}", fan.username)));
            account_item_label.set_label("Se déconnecter");
            account_status.set_label(&format!("Connecté en tant que « {} »", fan.username));
            account_status.set_visible(true);
            toasts.add_toast(toast(&format!("Connecté en tant que « {} »", fan.username)));
            *state.identity.borrow_mut() = Some(id);
            *state.fan.borrow_mut() = Some(fan);
            for lv in [&col_view, &wish_view] {
                lv.clear();
                lv.root.set_visible_child_name("content");
                request(lv.kind, false);
            }
            pl_view.store.remove_all();
            pl_view.forget_tracks();
            pl_view.root.set_visible_child_name("content");
            request_playlists(false);
        }
        Event::Account(Err(msg)) => {
            pick_start_tab(ui, false);
            toasts.add_toast(toast(&msg));
        }
        _ => {}
    }
}
