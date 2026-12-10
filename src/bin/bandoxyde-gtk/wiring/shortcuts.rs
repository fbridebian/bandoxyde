//! Window keyboard shortcuts and the fields of each tab (`show_tab`, `tab_fields`).

use crate::prelude::*;

/// Maximum number of tabs reachable by Ctrl+digit: one key per digit from 1 to 9.
const MAX_TAB_SHORTCUTS: usize = 9;

/// Shows tab no. `i` (0 = the first), in stack order (`Ui::build`: Player, Explorer, Feed, Collection, Wishlist,
/// Playlists, Downloads). No effect if its page is hidden (Feed, Collection and Wishlist when logged out: `set_account_tabs`): the
/// numbering does not change, Ctrl+6 stays Playlists.
fn show_tab(view_stack: &adw::ViewStack, i: usize) {
    let Some(page) = view_stack.pages().item(i as u32).and_downcast::<adw::ViewStackPage>() else { return };
    if page.is_visible() {
        view_stack.set_visible_child(&page.child());
    }
}

/// Fields of the displayed tab: (search field, other filter fields).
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

/// Clears a field; true if it contained something.
fn clear_text(e: &impl IsA<gtk::Editable>) -> bool {
    if e.text().is_empty() {
        return false;
    }
    e.set_text("");
    true
}

/// Navigation shortcuts (Ctrl+S / Ctrl+R are in `wire_playback`):
/// Space = play/pause (outside a text field), Ctrl+F = search in the tab, Esc = clear the tab's filters,
/// Ctrl+1…7 = tabs.
pub(crate) fn wire_shortcuts(ui: &Ui) {
    use gtk::gdk::{Key, ModifierType as M};

    let ui = ui.clone(); // owned value: `glib::clone!` does not apply to a reference

    // Capture phase (before the focused widget): Ctrl+digit, Ctrl+F and Esc. Esc only takes priority
    // if there is something to clear; otherwise the event continues (popovers, dialogs…).
    let capture = gtk::EventControllerKey::new();
    capture.set_propagation_phase(gtk::PropagationPhase::Capture);
    capture.connect_key_pressed(glib::clone!(
        #[strong]
        ui,
        move |_, keyval, keycode, state| {
            let ctrl_only = state.contains(M::CONTROL_MASK) && !state.intersects(M::ALT_MASK | M::SUPER_MASK | M::SHIFT_MASK);
            let no_mod = !state.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK | M::SHIFT_MASK);
            if ctrl_only {
                // Physical key “1” … “9” (codes 10 to 18): also works on AZERTY, where Ctrl+& is not Ctrl+1;
                // falls back to the character (numeric keypad). Only the tabs that exist count (one fewer, one shortcut fewer).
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

    // Normal phase (after the focused widget): a text field keeps its spaces, a button keeps its activation;
    // only a Space that nobody took gets here.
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
