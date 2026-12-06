//! Câblage des signaux : chaque fonction relie un groupe de widgets à ses actions.
//!
//! Les fermetures capturent leurs widgets et états partagés avec `glib::clone!(#[strong] a, #[strong] b, move |…| …)` (syntaxe de
//! glib ≥ 0.20) plutôt qu'avec un `let (a, b) = (a.clone(), b.clone());` avant chaque fermeture.
//!
//! Un fichier par groupe de widgets ; `main.rs` appelle les `wire_*` par `wiring::wire_…` (ré-exportés ci-dessous, liste explicite) :
//! - `lists.rs` : Collection et Souhaits (`wire_lists`), Téléchargés (`wire_offline`), Playlists (`wire_playlists`) ;
//! - `controls.rs` : barre du lecteur (`wire_playback`, `wire_volume`, `wire_progress`, `wire_add_buttons`, `wire_queue_search`) ;
//! - `explorer.rs` : onglet Explorer (`wire_explorer`, qui appelle les `wire_explorer_*` du même fichier) ;
//! - `feed.rs` : onglet Flux (`wire_feed`) ;
//! - `window.rs` : compte, onglet de départ, menu d'en-tête, téléchargement de l'album affiché (`wire_account`, `wire_start_tab`,
//!   `wire_menu`, `wire_downloads`) ;
//! - `shortcuts.rs` : raccourcis clavier et onglets Ctrl+1…7 (`wire_shortcuts`, `show_tab`, `tab_fields`).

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
