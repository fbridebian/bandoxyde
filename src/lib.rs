//! Reusable core: Bandcamp parsing, account, audio player.
// `ureq::Error` weighs ~270 bytes: closures returning `Result<Response, ureq::Error>` (see `bandcamp::call_with_retry`)
// trigger this lint, and the type comes from the dependency.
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
