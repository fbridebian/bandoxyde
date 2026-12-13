//! Commands sent to the audio thread and events sent back to the interface.

use crate::prelude::*;

#[derive(Clone)]
pub(crate) enum Cmd {
    Load(Vec<Track>),
    /// Appends tracks to the end of the current queue, without replacing it or interrupting playback.
    Enqueue(Vec<Track>),
    /// Empties the queue and stops playback (the audio thread answers with `Event::Ended`).
    Clear,
    Play(usize),
    Toggle,
    Stop,
    Next,
    Prev,
    Seek(f64),
    Volume(f32),
    ToggleShuffle,
    CycleRepeat,
    SetShuffle(bool),
    SetRepeat(RepeatMode),
    /// Session cookie (or `None`): used to renew expired streams.
    Identity(Option<String>),
}

/// Account whose cookie has just been checked with Bandcamp (`Event::Account`).
pub(crate) struct VerifiedAccount {
    pub(crate) fan: Fan,
    /// Identity (cookie), kept in memory for authenticated requests.
    pub(crate) id: String,
    /// `Some(file)` when the cookie was saved to this file for lack of a keyring (the handler tells the person);
    /// `None`: keyring, ephemeral session or cookie already saved (startup).
    pub(crate) stored_in_file: Option<std::path::PathBuf>,
}

pub(crate) enum Event {
    Tracks(Result<Album, String>),
    /// Album(s) to append to the end of the queue (context menu); empty queue: equivalent to `Tracks`.
    Queue(Result<Album, String>),
    Now(usize),
    Paused(bool),
    Position(f64),
    Seeked(f64),
    Volume(f64),
    /// Shuffle/repeat state (bar buttons + MPRIS).
    Modes(bool, RepeatMode),
    Ended,
    Error(String),
    /// Simple information message (toast), with no other effect.
    Info(String),
    /// Account checked (or error message).
    Account(Result<VerifiedAccount, String>),
    /// No cookie saved at startup.
    NoAccount,
    /// Update of a list (cache, new items…), see `library::sync`.
    ListMsg {
        kind: ListKind,
        msg: Msg,
        /// `library::generation()` when the sync started: a message of a session closed since (logout, even followed by a login) is dropped.
        account_generation: u64,
    },
    SyncDone {
        kind: ListKind,
        result: Result<(), String>,
    },
    Cover(String, Vec<u8>),
    /// Failure to download a cover: the URL is released to allow a new attempt.
    CoverFailed(String),
    /// Page of the playlist list (private + public) of the connected account.
    Playlists {
        page: Result<PlaylistPage, String>,
        append: bool,
    },
    /// Tracks of an account playlist expanded in the Playlists tab (read from the playlist's page, on first expansion).
    PlaylistTracks {
        url: String,
        result: Result<Vec<Track>, String>,
    },
    /// Albums of an account playlist (title, page addresses), read in order to download it: the interface asks for confirmation.
    PlaylistAlbums(Result<(String, Vec<String>), String>),
    /// Full info of the album of the track being played (playlist playback):
    /// only updates the header, not the queue.
    AlbumInfo {
        url: String,
        result: Result<AlbumInfo, String>,
    },
    /// Change to the local playlists (add/delete/create); message for a toast.
    /// An error changes nothing: only a success re-reads the playlists.
    Local(Result<String, String>),
    /// Local playlists re-read from disk (`make_rebuild_playlists`): replace the Playlists tab's local rows.
    /// `generation` (see `PlaylistView::local_gen`) lets the handler drop a stale read when two
    /// requests follow each other closely.
    LocalPlaylists {
        generation: u32,
        result: Result<Vec<offline_playlists::LocalPlaylist>, String>,
    },
    /// Deletion of downloaded albums (one or several); message for a toast. Re-reads the Downloads tab even on error
    /// (a batch deletion may have partly succeeded).
    OfflineAlbumsChanged(Result<String, String>),
    /// Downloaded albums, current download folder and already downloaded pages (in this folder or an old one: read from disk in the background).
    /// The interface keeps this folder and these pages in memory (`OfflineView`): the GTK thread re-reads neither the config nor the index.
    OfflineAlbums {
        albums: Vec<offline::OfflineAlbum>,
        dir: std::path::PathBuf,
        /// Page URL → album root and folder, for all the reading roots, not only `dir`
        /// (see `offline::downloaded_pages`).
        downloaded: HashMap<String, offline::DownloadedPage>,
    },
    /// Result of saving the download folder (`choose_download_dir`): shown as a toast; a success re-reads the Downloads tab.
    DownloadDirChanged(Result<String, String>),
    /// Page of the account feed (Feed tab): `append` = “Load more”. `generation` (see `FeedView::generation`) lets the handler drop the
    /// response of a read launched before a logout.
    Feed {
        generation: u32,
        page: Result<FeedPage, String>,
        append: bool,
    },
    /// Results of the Explorer tab (global search or discover): rows + server total.
    Explorer {
        mode: ExplorerMode,
        page: u32,
        result: Result<(Vec<ExplorerRow>, u64), String>,
        append: bool,
        /// Results of an artist's view (albums + tracks): shows the All / Albums / Tracks filter.
        artist: bool,
        /// Generation of the request (`ExplorerView::request_gen`): the answer of an older request is dropped.
        generation: u32,
    },
    /// Location suggestions for the Explorer's “Location” field: searched text + result.
    Places {
        query: String,
        result: Result<Vec<discover::Place>, String>,
    },
    /// Addresses of the albums / tracks of an Explorer artist (▶ button of their row), read in the background:
    /// they are then played as one queue.
    ArtistUrls {
        name: String,
        result: Result<Vec<String>, String>,
    },
    ShowLogin,
    /// Artist locations and item tags of the disk cache, read in a thread at startup (`wire_lists`).
    CachesLoaded(CachedTables),
    /// Location of an artist (key = origin of their page) read in the background for the location filter
    /// of Collection / Wishlist: `Ok(None)` = page read with no displayed location, `Err` = network failure.
    Location(String, Result<Option<String>, String>),
    /// Tags of an item (key = URL of its page) read in the background for the “Tag” filter.
    Tags(String, Result<Vec<String>, String>),
    /// End of the tag reading; `aborted` = stopped after repeated failures (`last_error`: the last cause).
    TagsDone {
        aborted: bool,
        last_error: Option<String>,
    },
    /// End of the location reading; `aborted` = stopped after repeated failures (no automatic retry).
    LocationsDone {
        aborted: bool,
    },
    /// Batch download: current album (position starting at 1, total, label).
    BatchProgress {
        index: usize,
        total: usize,
        label: String,
    },
    /// Result of adding (`added`) or removing to/from the Bandcamp wishlist: album title, or error message.
    Wishlisted {
        added: bool,
        url: String,
        result: Result<String, String>,
    },
    /// End of the batch download (finished, cancelled or interrupted).
    BatchDone(BatchSummary),
}
