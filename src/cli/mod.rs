//! Sous-commandes du client terminal, un fichier par thème (`main.rs` ne garde que l'aide `USAGE` et l'aiguillage) :
//! - `playback.rs` : lecture d'un album ou d'une playlist dans le terminal (`play`, `play_playlist`), commandes au clavier ;
//! - `local_playlists.rs` : `bandoxyde local …` ;
//! - `explore.rs` : `search`, `artist`, `discover`, avec l'analyse de leurs arguments ;
//! - `account.rs` : `login`, `account`, `playlists`, `offline` ;
//! - `feed.rs` : `feed` (le flux du compte, en lecture seule) ;
//! - `download.rs` : `download`, `download-dir` ;
//! - `inspect.rs` : `info`, `location` (diagnostics) ;
//! - `args.rs` : lecture des options (`has_flag`, `flag_number`).
//!
//! Les fonctions appelées par `main.rs` sont ré-exportées explicitement ci-dessous.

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
