//! Raccourcis clavier de la fenêtre et liste des onglets (`TABS`, `tab_fields`).

use crate::prelude::*;

/// Onglets, dans l'ordre de `Ui::build` : Ctrl+1 … Ctrl+7 (Lecteur, Flux, Collection, Souhaits, Playlists, Téléchargés, Explorer).
const TABS: [&str; 7] = ["player", "feed", "collection", "wishlist", "playlists", "offline", "explorer"];

/// Champs de l'onglet affiché : (champ de recherche, autres champs de filtre).
fn tab_fields(ui: &Ui, tab: &str) -> Option<(gtk::SearchEntry, Vec<gtk::Entry>)> {
    match tab {
        "player" => Some((ui.queue_search.clone(), vec![])),
        "collection" => Some((ui.col_view.search.clone(), vec![ui.col_view.tag.clone(), ui.col_view.loc.clone()])),
        "wishlist" => Some((ui.wish_view.search.clone(), vec![ui.wish_view.tag.clone(), ui.wish_view.loc.clone()])),
        "playlists" => Some((ui.pl_view.search.clone(), vec![])),
        "offline" => Some((ui.offline_view.search.clone(), vec![])),
        "explorer" => Some((ui.explorer_view.search.clone(), vec![ui.explorer_view.tag.clone(), ui.explorer_view.loc.clone()])),
        "feed" => Some((ui.feed_view.search.clone(), vec![ui.feed_view.tag.clone(), ui.feed_view.loc.clone()])),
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
                // Touche physique « 1 » … « 7 » (codes 10 à 16) : marche aussi en AZERTY, où Ctrl+& n'est pas Ctrl+1 ;
                // repli sur le caractère (pavé numérique).
                let by_code = if (10..=16).contains(&keycode) { Some((keycode - 10) as usize) } else { None };
                let by_char = keyval.to_unicode().and_then(|c| c.to_digit(10)).filter(|d| (1..=7).contains(d)).map(|d| d as usize - 1);
                if let Some(i) = by_code.or(by_char) {
                    ui.view_stack.set_visible_child_name(TABS[i]);
                    return glib::Propagation::Stop;
                }
                if keyval == Key::f || keyval == Key::F {
                    let tab = ui.view_stack.visible_child_name().unwrap_or_default();
                    if let Some((search, _)) = tab_fields(&ui, &tab) {
                        search.grab_focus();
                        search.select_region(0, -1);
                    }
                    return glib::Propagation::Stop;
                }
            }
            if no_mod && keyval == Key::Escape {
                let tab = ui.view_stack.visible_child_name().unwrap_or_default();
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
