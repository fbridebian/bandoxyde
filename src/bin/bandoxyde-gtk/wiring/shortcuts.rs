//! Raccourcis clavier de la fenêtre et champs de chaque onglet (`show_tab`, `tab_fields`).

use crate::prelude::*;

/// Nombre maximal d'onglets joignables par Ctrl+chiffre : une touche par chiffre de 1 à 9.
const MAX_TAB_SHORTCUTS: usize = 9;

/// Affiche l'onglet n° `i` (0 = le premier), dans l'ordre de la pile (`Ui::build` : Lecteur, Explorer, Flux, Collection, Souhaits,
/// Playlists, Téléchargés). Sans effet si sa page est masquée (Flux, Collection et Souhaits hors connexion : `set_account_tabs`) : la
/// numérotation ne change pas, Ctrl+6 reste Playlists.
fn show_tab(view_stack: &adw::ViewStack, i: usize) {
    let Some(page) = view_stack.pages().item(i as u32).and_downcast::<adw::ViewStackPage>() else { return };
    if page.is_visible() {
        view_stack.set_visible_child(&page.child());
    }
}

/// Champs de l'onglet affiché : (champ de recherche, autres champs de filtre).
fn tab_fields(ui: &Ui, tab: &str) -> Option<(gtk::SearchEntry, Vec<gtk::Entry>)> {
    match tab {
        TAB_PLAYER => Some((ui.queue.search.clone(), vec![])),
        TAB_COLLECTION => Some((ui.pages.col_view.search.clone(), vec![ui.pages.col_view.tag.clone(), ui.pages.col_view.loc.clone()])),
        TAB_WISHLIST => Some((ui.pages.wish_view.search.clone(), vec![ui.pages.wish_view.tag.clone(), ui.pages.wish_view.loc.clone()])),
        TAB_PLAYLISTS => Some((ui.pages.pl_view.search.clone(), vec![])),
        TAB_OFFLINE => Some((ui.pages.offline_view.search.clone(), vec![])),
        TAB_EXPLORER => {
            Some((ui.pages.explorer_view.search.clone(), vec![ui.pages.explorer_view.tag.clone(), ui.pages.explorer_view.loc.clone()]))
        }
        TAB_FEED => Some((ui.pages.feed_view.search.clone(), vec![ui.pages.feed_view.tag.clone(), ui.pages.feed_view.loc.clone()])),
        _ => None,
    }
}

/// Vide un champ ; vrai s'il contenait quelque chose.
fn clear_text(e: &impl IsA<gtk::Editable>) -> bool {
    if e.text().is_empty() {
        return false;
    }
    e.set_text("");
    true
}

/// Raccourcis de navigation (Ctrl+S / Ctrl+R sont dans `wire_playback`) :
/// Espace = lecture/pause (hors champ de texte), Ctrl+F = recherche de l'onglet, Échap = vider les filtres de l'onglet,
/// Ctrl+1…7 = onglets.
pub(crate) fn wire_shortcuts(ui: &Ui) {
    use gtk::gdk::{Key, ModifierType as M};

    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence

    // Phase de capture (avant le widget qui a le focus) : Ctrl+chiffre, Ctrl+F et Échap. Échap ne passe en priorité que
    // s'il y a quelque chose à vider ; sinon l'événement continue (popovers, boîtes de dialogue…).
    let capture = gtk::EventControllerKey::new();
    capture.set_propagation_phase(gtk::PropagationPhase::Capture);
    capture.connect_key_pressed(glib::clone!(
        #[strong]
        ui,
        move |_, keyval, keycode, state| {
            let ctrl_only = state.contains(M::CONTROL_MASK) && !state.intersects(M::ALT_MASK | M::SUPER_MASK | M::SHIFT_MASK);
            let no_mod = !state.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK | M::SHIFT_MASK);
            if ctrl_only {
                // Touche physique « 1 » … « 9 » (codes 10 à 18) : marche aussi en AZERTY, où Ctrl+& n'est pas Ctrl+1 ;
                // repli sur le caractère (pavé numérique). Seuls les onglets qui existent comptent (un de moins, un raccourci de moins).
                let tabs = (ui.pages.view_stack.pages().n_items() as usize).min(MAX_TAB_SHORTCUTS);
                let by_code = (keycode as usize).checked_sub(10).filter(|&i| i < tabs);
                let by_char =
                    keyval.to_unicode().and_then(|c| c.to_digit(10)).and_then(|d| (d as usize).checked_sub(1)).filter(|&i| i < tabs);
                if let Some(i) = by_code.or(by_char) {
                    show_tab(&ui.pages.view_stack, i);
                    return glib::Propagation::Stop;
                }
                if keyval == Key::f || keyval == Key::F {
                    let tab = ui.pages.view_stack.visible_child_name().unwrap_or_default();
                    if let Some((search, _)) = tab_fields(&ui, &tab) {
                        search.grab_focus();
                        search.select_region(0, -1);
                    }
                    return glib::Propagation::Stop;
                }
            }
            if no_mod && keyval == Key::Escape {
                let tab = ui.pages.view_stack.visible_child_name().unwrap_or_default();
                if let Some((search, others)) = tab_fields(&ui, &tab) {
                    let mut cleared = clear_text(&search);
                    for e in &others {
                        cleared |= clear_text(e);
                    }
                    if cleared {
                        return glib::Propagation::Stop;
                    }
                }
            }
            glib::Propagation::Proceed
        }
    ));
    ui.window.add_controller(capture);

    // Phase normale (après le widget qui a le focus) : un champ de texte garde ses espaces, un bouton garde son activation ;
    // seul un Espace que personne n'a pris arrive ici.
    let bubble = gtk::EventControllerKey::new();
    let tx = ui.tx.clone();
    bubble.connect_key_pressed(move |_, keyval, _, state| {
        if keyval == Key::space && !state.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK) {
            let _ = tx.send(Cmd::Toggle);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    ui.window.add_controller(bubble);
}
