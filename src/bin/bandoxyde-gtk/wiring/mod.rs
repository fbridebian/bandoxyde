//! Signal wiring: each function connects a group of widgets to its actions.
//!
//! The closures capture their widgets and shared states with `glib::clone!(#[strong] a, #[strong] b, move |…| …)` (syntax of
//! glib ≥ 0.20) rather than with a `let (a, b) = (a.clone(), b.clone());` before each closure.
//!
//! One file per group of widgets; `main.rs` calls the `wire_*` as `wiring::wire_…` (re-exported below, explicit list):
//! - `lists.rs`: Collection and Wishlist (`wire_lists`), Downloads (`wire_offline`), Playlists (`wire_playlists`);
//! - `controls.rs`: player bar (`wire_playback`, `wire_volume`, `wire_progress`, `wire_add_buttons`, `wire_queue_search`);
//! - `explorer.rs`: Explorer tab (`wire_explorer`, which calls the `wire_explorer_*` of the same file);
//! - `feed.rs`: Feed tab (`wire_feed`);
//! - `window.rs`: account, starting tab, header menu, download of the displayed album (`wire_account`, `wire_start_tab`,
//!   `wire_menu`, `wire_downloads`) ;
//! - `shortcuts.rs`: keyboard shortcuts and Ctrl+1…7 tabs (`wire_shortcuts`, `show_tab`, `tab_fields`).

mod controls;
mod explorer;
mod feed;
mod lists;
mod shortcuts;
mod window;

pub(crate) use controls::{wire_add_buttons, wire_playback, wire_progress, wire_queue_search, wire_volume};
pub(crate) use explorer::wire_explorer;
pub(crate) use feed::wire_feed;
pub(crate) use lists::{wire_lists, wire_offline, wire_playlists};
pub(crate) use shortcuts::wire_shortcuts;
pub(crate) use window::{wire_account, wire_downloads, wire_menu, wire_start_tab};
