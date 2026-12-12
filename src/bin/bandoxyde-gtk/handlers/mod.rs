//! Event handlers: everything the audio thread and the background tasks send back to the interface.

mod account;
mod album;
mod lists;
mod misc;
mod playback;

use crate::prelude::*;
use account::on_account;
use album::on_album;
use lists::{on_bg_reads, on_lists};
use misc::on_misc;
use playback::on_playback;

/// Routes an event to the handler of its theme.
pub(crate) async fn handle_event(ui: &Ui, act: &Actions, mpris: &Option<MprisPlayer>, ev: Event) {
    match ev {
        Event::Now(_) | Event::Paused(_) | Event::Position(_) | Event::Seeked(_) | Event::Volume(_) | Event::Modes(..) | Event::Ended => {
            on_playback(ui, mpris, ev).await
        }
        Event::Tracks(_) | Event::Queue(_) | Event::AlbumInfo { .. } => on_album(ui, ev),
        Event::ShowLogin | Event::NoAccount | Event::Account(_) => on_account(ui, act, ev),
        Event::ListMsg { .. }
        | Event::SyncDone { .. }
        | Event::Playlists { .. }
        | Event::PlaylistTracks { .. }
        | Event::PlaylistAlbums(_) => on_lists(ui, ev),
        Event::CachesLoaded(..) | Event::Location(..) | Event::LocationsDone { .. } | Event::Tags(..) | Event::TagsDone { .. } => {
            on_bg_reads(ui, ev)
        }
        Event::Error(_)
        | Event::Info(_)
        | Event::DownloadDirChanged(_)
        | Event::Wishlisted { .. }
        | Event::BatchProgress { .. }
        | Event::BatchDone(_)
        | Event::Feed { .. }
        | Event::Explorer { .. }
        | Event::Places { .. }
        | Event::ArtistUrls { .. }
        | Event::Local(_)
        | Event::LocalPlaylists { .. }
        | Event::OfflineAlbumsChanged(_)
        | Event::OfflineAlbums { .. }
        | Event::Cover(..)
        | Event::CoverFailed(_) => on_misc(ui, act, ev),
    }
}
