//! Subcommands of the terminal client, one file per theme (`main.rs` only keeps the `USAGE` help and the dispatch):
//! - `playback.rs`: playback of an album or a playlist in the terminal (`play`, `play_playlist`), keyboard commands;
//! - `local_playlists.rs` : `bandoxyde local …` ;
//! - `explore.rs`: `search`, `artist`, `discover`, with the parsing of their arguments;
//! - `account.rs` : `login`, `account`, `playlists`, `offline` ;
//! - `feed.rs`: `feed` (the account feed, read-only);
//! - `download.rs` : `download`, `download-dir` ;
//! - `inspect.rs` : `info`, `location` (diagnostics) ;
//! - `args.rs`: reading the options (`has_flag`, `flag_number`).
//!
//! The functions called by `main.rs` are re-exported explicitly below.

mod account;
mod args;
mod download;
mod explore;
mod feed;
mod inspect;
mod local_playlists;
mod playback;

pub(crate) use account::{account_cmd, login, offline_cmd, playlists_cmd};
pub(crate) use args::{flag_number, has_flag};
pub(crate) use download::{download_cmd, download_dir_cmd};
pub(crate) use explore::{artist_cmd, discover_cmd, search_cmd};
pub(crate) use feed::feed_cmd;
pub(crate) use inspect::{info_cmd, location_cmd};
pub(crate) use local_playlists::local_cmd;
pub(crate) use playback::{play, play_playlist};
