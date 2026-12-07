//! Importations communes à tous les modules de l'interface (une seule liste à maintenir).

pub(crate) use adw::prelude::*;
pub(crate) use bandoxyde::account::{Account, Fan, Item, ListKind};
pub(crate) use bandoxyde::bandcamp::{self, Album, AlbumInfo, ItemKind, Track};
pub(crate) use bandoxyde::discover::{self, DiscoverParams, DEFAULT_SORT, SORTS, TIME_WINDOWS};
pub(crate) use bandoxyde::feed::{FeedPage, Story, StoryKind};
pub(crate) use bandoxyde::library::{self, Msg};
pub(crate) use bandoxyde::offline;
pub(crate) use bandoxyde::offline_playlists;
pub(crate) use bandoxyde::player::{Playback, Player, Poll, Progress, RepeatMode};
pub(crate) use bandoxyde::playlists::{PlaylistPage, PlaylistSummary};
pub(crate) use bandoxyde::text::{self, fmt_duration};
pub(crate) use bandoxyde::{covers, infocache, locations, lock_or_recover, now_secs, secrets, tags};
pub(crate) use gtk::glib;
pub(crate) use mpris_server::{LoopStatus, Metadata, PlaybackStatus, Player as MprisPlayer, Time, TrackId};
pub(crate) use std::cell::{Cell, RefCell};
pub(crate) use std::collections::{HashMap, HashSet, VecDeque};
pub(crate) use std::rc::Rc;
pub(crate) use std::sync::mpsc::{self, Sender};
pub(crate) use std::sync::{Arc, Mutex};
pub(crate) use std::thread;
pub(crate) use std::time::Duration;

pub(crate) use crate::actions::*; // Actions (chargements en arrière-plan, `make_*`)
pub(crate) use crate::audio::*; // audio_thread
pub(crate) use crate::background::*; // spawn_event, spawn_events, spawn_guarded, spawn_then, spawn_save
pub(crate) use crate::collection::*; // ListView, ListEntry, LocFilter, Debounce, build_list_page… (détail : `collection/mod.rs`)
pub(crate) use crate::common::*; // State, identity, err_text, confirm_dialog, action_dialog, fmt_size, APP_ID…
pub(crate) use crate::cover_cache::*; // CoverCache
pub(crate) use crate::dialogs::*; // show_login
pub(crate) use crate::downloads::*; // download_page, confirm_artist_download, download_displayed, download_explorer_results, download_playlist_albums…
pub(crate) use crate::events::*; // Cmd, Event, VerifiedAccount
pub(crate) use crate::explorer::*; // ExplorerView, ExplorerRow, ExplorerMode, build_explorer_page, build_result_factory (lignes partagées avec le Flux)
pub(crate) use crate::feed_page::*; // FeedView, FeedFilter, build_feed_page (onglet Flux)
pub(crate) use crate::guard::*; // DoneGuard
pub(crate) use crate::info_header::*; // AlbumHeader, sync_header_buttons, set_album, build_album_header
pub(crate) use crate::list_menu::*; // RowMenu, make_row_menu, OfflineMenu, make_offline_menu, toggle_wishlist
pub(crate) use crate::local_playlists::*; // LocalAction, handle_local_action (actions des playlists locales), run_local, add_local_popover(_multi)
pub(crate) use crate::offline_page::*; // OfflineView, build_offline_page (onglet Téléchargés), play_dirs, enqueue_dirs, open_folder, confirm_delete_*
pub(crate) use crate::playlists_page::*; // PlaylistView, PlNode, PlayTarget, build_playlist_page (playlists locales et du compte)
pub(crate) use crate::queue::*; // scroll_to_current, sync_queue_buttons (file de lecture)
pub(crate) use crate::tabs::*; // TabSwitcher, build_tab_switcher (sélecteur d'onglets, libellés masqués si la fenêtre est étroite), TAB_* (noms des pages)
pub(crate) use crate::ui::*; // Ui, PlayerBar, HeaderMenu
pub(crate) use crate::widgets::*; // toast, icon_button, flat_icon_button, flat_label_button, page_clamp, time_label, row_text, load_css, icônes du thème (playlists_tab_icon, volume_icon…)
