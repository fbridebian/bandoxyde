//! Playlists tab: local playlists (JSON file, no login) and those of the Bandcamp account (private and public) in a single
//! list. An “All | Local | Online” selector chooses the displayed sources. Each playlist expands: tracks for an
//! account playlist, entries for a local playlist. Actions specific to local playlists are in `local_playlists.rs`.
//!
//! This file holds the model: `PlaylistView` (the page state and its operations), the store items (`PlaylistRow`, `LocalRow`,
//! `PlNode`) and the state update. The rest is in two submodules:
//! - `page.rs`: building the page (`build_playlist_page`, re-exported here), filter, expandable tree, top bar, source selector and
//!   sources ;
//! - `rows.rs`: widgets of a row (`RowParts`), row factory and GIO actions of a row's buttons.

use crate::prelude::*;

mod page;
mod rows;

pub(crate) use page::build_playlist_page;

/// Action that reads the tracks of an expanded playlist (playlist address). Set afterwards by `wire_playlists`.
pub(crate) type TrackLoader = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;

/// Action that downloads the albums of an account playlist (playlist address). Set afterwards by `wire_playlists`.
pub(crate) type PlaylistDownloader = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;

/// “Playlists” page: local playlists, then those of the connected account (private + public). A playlist expands to
/// list its tracks (account: read from its Bandcamp page on first expansion) or its entries (local: already known).
pub(crate) struct PlaylistView {
    pub(crate) root: adw::Clamp,
    /// Local playlists (the first `n_local` rows), then those of the account: see `replace_local` and `replace_online`.
    pub(crate) store: gtk::gio::ListStore,
    pub(crate) filter: gtk::CustomFilter,
    pub(crate) filtered: gtk::FilterListModel,
    /// Two-level tree above `filtered`: the playlists, then their tracks or entries.
    pub(crate) tree: gtk::TreeListModel,
    pub(crate) view: gtk::ListView,
    pub(crate) search: gtk::SearchEntry,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) more_btn: gtk::Button,
    /// “Log in”: visible as long as we know that no account is connected (see `set_session`).
    pub(crate) login_btn: gtk::Button,
    /// “+” button and its popover: name of the new local playlist.
    pub(crate) create_menu: gtk::MenuButton,
    pub(crate) new_entry: gtk::Entry,
    pub(crate) create_btn: gtk::Button,
    /// Buttons of the source selector: all, local playlists only, account playlists only.
    pub(crate) all_btn: gtk::ToggleButton,
    pub(crate) local_btn: gtk::ToggleButton,
    pub(crate) online_btn: gtk::ToggleButton,
    pub(crate) status: gtk::Label,
    pub(crate) query: Rc<RefCell<String>>,
    pub(crate) next_cursor: Rc<RefCell<Option<String>>>,
    pub(crate) syncing: Cell<bool>,
    /// Number of local playlists at the start of `store`.
    n_local: Cell<u32>,
    /// Number of the last read of local playlists requested (see `next_local_generation`).
    local_gen: Cell<u32>,
    /// Displayed sources (read by the filter, set by the selector): remembered in the config (see `sources_changed`).
    show_local: Rc<Cell<bool>>,
    show_online: Rc<Cell<bool>>,
    /// True when the session check concluded that no account is connected.
    logged_out: Cell<bool>,
    /// Child rows of each account playlist (key: its address), created on first expansion and kept afterwards: collapsing then
    /// expanding reads nothing again. Emptied when the list is reloaded or the account left (`forget_tracks`).
    children: PlChildren,
    /// Child rows of each local playlist (key: its name), created once per read of the file (see `replace_local`).
    local_children: PlChildren,
    /// Account playlists whose tracks have been requested (one request per playlist). Removed on failure: we can retry.
    pub(crate) requested: RefCell<HashSet<String>>,
    pub(crate) load_tracks: TrackLoader,
    pub(crate) download_playlist: PlaylistDownloader,
    /// Executor of the local playlist actions (rename, delete, move…), set afterwards by `wire_playlists`.
    pub(crate) local_hook: LocalActionHook,
}

/// Item of the account playlists store: the playlist and its title passed through `fold`, computed once at insertion
/// (the filter, called for each playlist on every keystroke, then only does a substring search).
/// Dereferences to `PlaylistSummary`.
pub(crate) struct PlaylistRow {
    summary: PlaylistSummary,
    hay: String,
}

impl PlaylistRow {
    /// Playlist summary with its normalized search text.
    pub(crate) fn new(summary: PlaylistSummary) -> Self {
        let hay = text::fold(&summary.title);
        Self { summary, hay }
    }
}

impl std::ops::Deref for PlaylistRow {
    type Target = PlaylistSummary;
    fn deref(&self) -> &PlaylistSummary {
        &self.summary
    }
}

/// Item of the local playlists store: the playlist and its name passed through `fold` (like `PlaylistRow`).
/// Dereferences to `offline_playlists::LocalPlaylist`.
pub(crate) struct LocalRow {
    playlist: offline_playlists::LocalPlaylist,
    hay: String,
}

impl LocalRow {
    /// Local playlist with its normalized search text.
    pub(crate) fn new(playlist: offline_playlists::LocalPlaylist) -> Self {
        let hay = text::fold(&playlist.name);
        Self { playlist, hay }
    }
}

impl std::ops::Deref for LocalRow {
    type Target = offline_playlists::LocalPlaylist;
    fn deref(&self) -> &offline_playlists::LocalPlaylist {
        &self.playlist
    }
}

/// Content of a tree row: GTK calls `create_func` for *every* row (including tracks, to know whether they
/// have children), so all levels carry the same object type and are told apart by this `match`.
pub(crate) enum PlNode {
    /// Account playlist.
    Playlist(PlaylistRow),
    /// Local playlist.
    Local(LocalRow),
    Track(Track),
    /// Entry of a local playlist (album or track): the name of its playlist is used by the actions (move up, move down, remove).
    LocalEntry {
        playlist: String,
        entry: offline_playlists::LocalEntry,
    },
    /// Placeholder row of an expanded account playlist: showing it on screen starts reading its tracks (see `TrackLoader`).
    Loading(String),
    /// Failed track read (playlist address, message): a click retries.
    Failed {
        url: String,
        msg: String,
    },
}

/// Account playlists store object for `summary`.
fn playlist_object(summary: PlaylistSummary) -> glib::BoxedAnyObject {
    glib::BoxedAnyObject::new(PlNode::Playlist(PlaylistRow::new(summary)))
}

/// Local playlists store object for `playlist`.
fn local_object(playlist: offline_playlists::LocalPlaylist) -> glib::BoxedAnyObject {
    glib::BoxedAnyObject::new(PlNode::Local(LocalRow::new(playlist)))
}

/// What a click on a tree row reads: an account playlist (its address) or a local playlist (its name).
pub(crate) enum PlayTarget {
    Online(String),
    Local(String),
}

/// Playlist to play for a tree row: its own, or the one the row is a track or an entry of.
pub(crate) fn play_target(row: &gtk::TreeListRow) -> Option<PlayTarget> {
    let owner = if row.depth() == 0 { row.clone() } else { row.parent()? };
    let obj = owner.item().and_downcast::<glib::BoxedAnyObject>()?;
    let node = obj.borrow::<PlNode>();
    match &*node {
        PlNode::Playlist(p) => Some(PlayTarget::Online(p.url.clone())),
        PlNode::Local(l) => Some(PlayTarget::Local(l.name.clone())),
        _ => None,
    }
}

/// Name of the local playlist of a tree row (`None` for any other row).
fn local_name_of(row: &gtk::TreeListRow) -> Option<String> {
    let obj = row.item().and_downcast::<glib::BoxedAnyObject>()?;
    let node = obj.borrow::<PlNode>();
    match &*node {
        PlNode::Local(l) => Some(l.name.clone()),
        _ => None,
    }
}

impl PlaylistView {
    /// Forgets the tracks read (list reloaded, account left): they will be read again on next expansion.
    pub(crate) fn forget_tracks(&self) {
        self.children.borrow_mut().clear();
        self.requested.borrow_mut().clear();
    }

    /// Puts the “Loading…” row back in a playlist whose read failed: showing it restarts the request.
    pub(crate) fn show_loading(&self, url: &str) {
        let store = self.children.borrow().get(url).cloned();
        if let Some(store) = store {
            store.splice(0, store.n_items(), &[glib::BoxedAnyObject::new(PlNode::Loading(url.to_string()))]);
        }
    }

    /// Stores the tracks read (or the error) in the rows of playlist `url`. No effect if the list was reloaded in the meantime.
    pub(crate) fn fill_tracks(&self, url: &str, result: Result<Vec<Track>, String>) {
        let nodes: Vec<glib::BoxedAnyObject> = match result {
            Ok(tracks) => tracks.into_iter().map(|t| glib::BoxedAnyObject::new(PlNode::Track(t))).collect(),
            Err(msg) => {
                self.requested.borrow_mut().remove(url);
                vec![glib::BoxedAnyObject::new(PlNode::Failed { url: url.to_string(), msg })]
            }
        };
        let store = self.children.borrow().get(url).cloned();
        if let Some(store) = store {
            store.splice(0, store.n_items(), &nodes);
        }
    }

    /// Opens a new generation of local playlist reads and returns its number: `Event::LocalPlaylists` reports it, and
    /// `is_current_local` then drops the result of an older read.
    pub(crate) fn next_local_generation(&self) -> u32 {
        let id = self.local_gen.get().wrapping_add(1);
        self.local_gen.set(id);
        id
    }

    /// True if `generation` is that of the last requested read (otherwise a more recent read is on its way).
    pub(crate) fn is_current_local(&self, generation: u32) -> bool {
        self.local_gen.get() == generation
    }

    /// Replaces the local playlists with those of the file (re-read after each modification). Playlists the person had
    /// expanded stay expanded.
    pub(crate) fn replace_local(&self, playlists: Vec<offline_playlists::LocalPlaylist>) {
        let open = self.open_local();
        self.local_children.borrow_mut().clear();
        let items: Vec<glib::BoxedAnyObject> = playlists.into_iter().map(local_object).collect();
        self.store.splice(0, self.n_local.get(), &items);
        self.n_local.set(items.len() as u32);
        self.reopen_local(&open);
        update_playlist_status(self);
    }

    /// Replaces the account playlists (list reloaded).
    pub(crate) fn replace_online(&self, items: Vec<PlaylistSummary>) {
        self.forget_tracks();
        let items: Vec<glib::BoxedAnyObject> = items.into_iter().map(playlist_object).collect();
        let at = self.n_local.get();
        self.store.splice(at, self.store.n_items() - at, &items);
    }

    /// Appends a page of account playlists at the end of the list (“Load more”).
    pub(crate) fn append_online(&self, items: Vec<PlaylistSummary>) {
        let items: Vec<glib::BoxedAnyObject> = items.into_iter().map(playlist_object).collect();
        self.store.splice(self.store.n_items(), 0, &items);
    }

    /// Removes the account playlists (logout, account change): local playlists stay.
    pub(crate) fn clear_online(&self) {
        self.replace_online(Vec::new());
    }

    /// An account was just connected (`true`) or the session is absent (`false`): “Log in” button, refresh, state.
    pub(crate) fn set_session(&self, connected: bool) {
        self.logged_out.set(!connected);
        self.login_btn.set_visible(!connected);
        self.refresh_btn.set_sensitive(connected);
        update_playlist_status(self);
    }

    /// Addresses of the albums of a local playlist (to download them); `None` if it no longer exists.
    pub(crate) fn local_albums(&self, name: &str) -> Option<Vec<String>> {
        for i in 0..self.n_local.get() {
            let Some(obj) = self.store.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
            let node = obj.borrow::<PlNode>();
            if let PlNode::Local(l) = &*node {
                if l.name == name {
                    return Some(offline_playlists::album_urls(&l.entries));
                }
            }
        }
        None
    }

    /// True if local playlists are displayed.
    pub(crate) fn shows_local(&self) -> bool {
        self.show_local.get()
    }

    /// The displayed sources changed: refilters, updates the state and remembers the choice in the config.
    fn sources_changed(&self) {
        self.filter.changed(gtk::FilterChange::Different);
        if self.filtered.n_items() > 0 {
            self.view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
        update_playlist_status(self);
        let sources = bandoxyde::config::PlaylistSources::from_shown(self.show_local.get(), self.show_online.get());
        spawn_save(move || bandoxyde::config::set_playlist_sources(sources));
    }

    /// Names of the local playlists currently expanded.
    fn open_local(&self) -> HashSet<String> {
        let mut open = HashSet::new();
        for i in 0..self.tree.n_items() {
            let Some(row) = self.tree.row(i) else { continue };
            if row.depth() == 0 && row.is_expanded() {
                open.extend(local_name_of(&row));
            }
        }
        open
    }

    /// Expands the local playlists whose name is in `open` (after a rebuild, which had collapsed them all).
    fn reopen_local(&self, open: &HashSet<String>) {
        if open.is_empty() {
            return;
        }
        // Expanding a row inserts its child rows right after it: `n_items` is re-read on each turn.
        let mut i = 0;
        while i < self.tree.n_items() {
            if let Some(row) = self.tree.row(i) {
                if row.depth() == 0 && local_name_of(&row).is_some_and(|name| open.contains(&name)) {
                    row.set_expanded(true);
                }
            }
            i += 1;
        }
    }
}

/// Updates the status line (“N playlists” or “n of N”, plus “loading…” during a sync).
pub(crate) fn update_playlist_status(pv: &PlaylistView) {
    let local = pv.n_local.get();
    let online = pv.store.n_items() - local;
    let (show_local, show_online) = (pv.show_local.get(), pv.show_online.get());
    let available = (if show_local { local } else { 0 }) + (if show_online { online } else { 0 });
    let shown = pv.filtered.n_items();
    let mut label = if pv.query.borrow().is_empty() { format!("{available} playlist(s)") } else { format!("{shown} of {available}") };
    if show_online && pv.logged_out.get() {
        label.push_str(" · log in to see those of your account");
    }
    if pv.syncing.get() {
        label.push_str(" · loading…");
    }
    pv.status.set_label(&label);
}

/// Children (tracks or entries) of the expanded playlists, by playlist key (address for the account, name for the local one).
type PlChildren = Rc<RefCell<HashMap<String, gtk::gio::ListStore>>>;
