//! Noyau réutilisable : analyse Bandcamp, compte, lecteur audio.
// `ureq::Error` pèse ~270 octets : les fermetures qui renvoient `Result<Response, ureq::Error>` (voir `bandcamp::call_with_retry`)
// déclenchent ce lint, et le type vient de la dépendance.
#![allow(clippy::result_large_err)]
pub mod account;
pub mod bandcamp;
pub mod collect;
pub mod config;
pub mod covers;
pub mod diag;
pub mod discover;
pub mod feed;
mod fsutil;
pub use fsutil::now_secs;
pub mod infocache;
pub mod library;
pub mod locations;
mod lock;
pub use lock::lock_or_recover;
pub mod offline;
pub mod offline_playlists;
pub mod player;
pub mod playlists;
mod requests;
pub mod secrets;
pub mod sequence;
pub mod tags;
pub mod text;
