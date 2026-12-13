//! Actions triggered by the interface: background loads (albums, playlists, lists,
//! search, discovery). Each one is a shareable closure (`Rc<dyn Fn>`).

use crate::prelude::*;

#[derive(Clone)]
pub(crate) struct Actions {
    pub(crate) load_url: Rc<dyn Fn(String)>,
    /// Plays all of an artist's albums (name, page addresses) in a single queue.
    pub(crate) load_artist: Rc<dyn Fn(String, Vec<String>)>,
    /// Adds albums (group name, page addresses) to the end of the queue, without replacing it.
    pub(crate) enqueue: Rc<dyn Fn(String, Vec<String>)>,
    pub(crate) load_playlist: Rc<dyn Fn(String)>,
    /// Reads the tracks of an account playlist expanded in the Playlists tab (one request per playlist, on first expansion).
    pub(crate) load_playlist_tracks: Rc<dyn Fn(String)>,
    /// Downloads the albums of an account playlist (playlist address): page read, confirmation, then batch.
    pub(crate) download_playlist: Rc<dyn Fn(String)>,
    /// Re-reads the downloaded albums (Downloads tab).
    pub(crate) rebuild_albums: Rc<dyn Fn()>,
    /// Plays a local playlist (its name) as an album.
    pub(crate) play_local: Rc<dyn Fn(String)>,
    /// Downloads, after confirmation, the albums of a local playlist (its name, album page addresses).
    pub(crate) download_local: Rc<dyn Fn(String, Vec<String>)>,
    /// Re-reads the local playlists (those of the Playlists tab).
    pub(crate) rebuild_playlists: Rc<dyn Fn()>,
    pub(crate) request: Rc<dyn Fn(ListKind, bool)>,
    pub(crate) request_playlists: Rc<dyn Fn(bool)>,
    /// Reads a page of the feed (Feed tab): `true` = the next one (“Load more”), `false` = the most recent ones.
    pub(crate) request_feed: Rc<dyn Fn(bool)>,
    pub(crate) request_discover: Rc<dyn Fn(u32, bool)>,
    pub(crate) request_search: Rc<dyn Fn(String)>,
    pub(crate) request_artist: Rc<dyn Fn(String, String)>,
}

impl Actions {
    /// Assembles all the actions (one `make_*` function each) from the widgets of `ui`.
    pub(crate) fn new(ui: &Ui) -> Actions {
        Actions {
            load_url: make_load_url(ui),
            load_artist: make_load_artist(ui),
            enqueue: make_enqueue(ui),
            load_playlist: make_load_playlist(ui),
            load_playlist_tracks: make_load_playlist_tracks(ui),
            download_playlist: make_download_playlist(ui),
            play_local: make_play_local(ui),
            download_local: make_download_local(ui),
            rebuild_albums: make_rebuild_albums(ui),
            rebuild_playlists: make_rebuild_playlists(ui),
            request: make_request(ui),
            request_playlists: make_request_playlists(ui),
            request_feed: make_request_feed(ui),
            request_discover: make_request_discover(ui),
            request_search: make_request_search(ui),
            request_artist: make_request_artist(ui),
        }
    }
}

fn make_load_url(ui: &Ui) -> Rc<dyn Fn(String)> {
    let ui = ui.clone();
    Rc::new(move |url: String| {
        ui.set_loading(true);
        let identity = identity(&ui.state);
        spawn_event(&ui.ev_tx, move || {
            // Album already downloaded for offline use? -> playback from disk, without network.
            // (Disk access in this thread, not in the interface's: a slow disk
            // or a network share must not freeze the window.)
            if let Some((album, _)) = offline::try_load_album_in_roots(&url, &offline::offline_roots()) {
                return Event::Tracks(Ok(album));
            }
            // The cookie is only sent to bandcamp.com domains (see bandcamp::fetch_page).
            let r = bandcamp::fetch_album_auth(&url, identity.as_deref()).map_err(err_text);
            Event::Tracks(r)
        });
    })
}

/// All the albums of a Collection / Wishlist artist, merged into one queue under their name (see `fetch_albums`).
fn make_load_artist(ui: &Ui) -> Rc<dyn Fn(String, Vec<String>)> {
    let ui = ui.clone();
    Rc::new(move |name: String, urls: Vec<String>| {
        ui.set_loading(true);
        let identity = identity(&ui.state);
        spawn_events(&ui.ev_tx, move |ev_tx| fetch_albums(&name, &urls, identity.as_deref(), ev_tx, Event::Tracks));
    })
}

/// Same albums, but added to the end of the current queue (lists' context menu).
fn make_enqueue(ui: &Ui) -> Rc<dyn Fn(String, Vec<String>)> {
    let Ui { ev_tx, state, .. } = ui.clone();
    Rc::new(move |name: String, urls: Vec<String>| {
        let identity = identity(&state);
        spawn_events(&ev_tx, move |ev_tx| fetch_albums(&name, &urls, identity.as_deref(), ev_tx, Event::Queue));
    })
}

fn make_load_playlist(ui: &Ui) -> Rc<dyn Fn(String)> {
    let ui = ui.clone();
    Rc::new(move |url: String| {
        ui.set_loading(true);
        let Some(id) = identity(&ui.state) else {
            ui.set_loading(false);
            let _ = ui.ev_tx.try_send(Event::ShowLogin);
            return;
        };
        spawn_event(&ui.ev_tx, move || {
            let r = Account::new(&id).playlist(&url).map(|pl| pl.into_album()).map_err(err_text);
            Event::Tracks(r)
        });
    })
}

fn make_load_playlist_tracks(ui: &Ui) -> Rc<dyn Fn(String)> {
    let Ui { ev_tx, state, pages: PageViews { pl_view, .. }, .. } = ui.clone();
    Rc::new(move |url: String| {
        let Some(id) = identity(&state) else { return };
        // Already requested (or already read): the result is in the playlist's rows.
        if !pl_view.requested.borrow_mut().insert(url.clone()) {
            return;
        }
        spawn_event(&ev_tx, move || {
            let result = Account::new(&id).playlist(&url).map(|pl| pl.tracks).map_err(err_text);
            Event::PlaylistTracks { url, result }
        });
    })
}

/// Albums of an account playlist to download: the playlist's page is read in a thread (one request, with the cookie
/// for private ones), then `Event::PlaylistAlbums` opens the confirmation.
fn make_download_playlist(ui: &Ui) -> Rc<dyn Fn(String)> {
    let Ui { ev_tx, state, .. } = ui.clone();
    Rc::new(move |url: String| {
        let Some(id) = identity(&state) else {
            let _ = ev_tx.try_send(Event::ShowLogin);
            return;
        };
        let _ = ev_tx.try_send(Event::Info("Reading the playlist…".into()));
        spawn_event(&ev_tx, move || {
            let r = Account::new(&id).playlist(&url).map(|pl| (pl.title.clone(), pl.album_urls())).map_err(err_text);
            Event::PlaylistAlbums(r)
        });
    })
}

/// Albums of a local playlist to download: the addresses are already known (`offline_playlists::album_urls`), only the confirmation
/// remains.
fn make_download_local(ui: &Ui) -> Rc<dyn Fn(String, Vec<String>)> {
    let ui = ui.clone();
    Rc::new(move |name: String, urls: Vec<String>| download_playlist_albums(&ui, &format!("the local playlist “{name}”"), urls))
}

/// Plays a local playlist (by its name) as an album.
fn make_play_local(ui: &Ui) -> Rc<dyn Fn(String)> {
    let ui = ui.clone();
    Rc::new(move |name: String| {
        ui.set_loading(true);
        let identity = identity(&ui.state);
        spawn_event(&ui.ev_tx, move || {
            let r = offline_playlists::load_as_album(&name, identity.as_deref()).map_err(err_text);
            Event::Tracks(r)
        });
    })
}

/// Downloads tab: the index, the album folders (sizes) and the config are read in a thread (disk), the result arrives
/// through `Event::OfflineAlbums` (which also serves as the in-memory copy of the download folder and downloaded pages, see `OfflineView`). Called only when downloaded albums have changed (download, deletion, other folder),
/// never for a playlist.
fn make_rebuild_albums(ui: &Ui) -> Rc<dyn Fn()> {
    let ev_tx = ui.ev_tx.clone();
    Rc::new(move || {
        spawn_event(&ev_tx, || {
            let dir = bandoxyde::config::download_dir();
            let roots = offline::offline_roots(); // same roots as the list and playback: an album left in the old folder counts
            Event::OfflineAlbums { albums: offline::list_albums(&roots), downloaded: offline::downloaded_pages(&roots), dir }
        });
    })
}

/// Local playlists: the JSON file is read in a thread, then `Event::LocalPlaylists` replaces the Playlists tab's rows
/// (see `PlaylistView::replace_local`: open playlists remembered). Each request opens a new generation: the handler
/// drops the stale read if two requests follow each other closely.
fn make_rebuild_playlists(ui: &Ui) -> Rc<dyn Fn()> {
    let Ui { ev_tx, pages: PageViews { pl_view, .. }, .. } = ui.clone();
    Rc::new(move || {
        let generation = pl_view.local_gen.next();
        spawn_event(&ev_tx, move || Event::LocalPlaylists {
            generation,
            result: offline_playlists::load().map(|db| db.playlists).map_err(err_text),
        });
    })
}

/// Syncs the Collection or the Wishlist (`full`: full re-read rather than incremental).
fn make_request(ui: &Ui) -> Rc<dyn Fn(ListKind, bool)> {
    let Ui { state, ev_tx, pages: PageViews { col_view, wish_view, .. }, .. } = ui.clone();
    Rc::new(move |kind: ListKind, full: bool| {
        let lv = if kind == ListKind::Collection { &col_view } else { &wish_view };
        if lv.syncing.get() {
            return;
        }
        let Some((id, fan)) = session(&state) else { return };
        lv.syncing.set(true);
        lv.refresh_btn.set_sensitive(false);
        update_status(lv);
        let progress_tx = ev_tx.clone();
        let account_generation = library::generation(); // read here, on the interface thread, before any logout
                                                        // Releases `syncing` and the refresh button even if the thread panics (see `spawn_guarded`).
        spawn_guarded(
            &ev_tx,
            move |result| Event::SyncDone { kind, result },
            move || {
                let acc = Account::new(&id);
                library::sync(&acc, kind, fan.id, full, now_secs(), &mut |msg| {
                    let _ = progress_tx.send_blocking(Event::ListMsg { kind, msg, account_generation });
                })
                .map_err(err_text)
            },
        );
    })
}

fn make_request_playlists(ui: &Ui) -> Rc<dyn Fn(bool)> {
    let Ui { state, ev_tx, pages: PageViews { pl_view, .. }, .. } = ui.clone();
    Rc::new(move |append: bool| {
        if pl_view.syncing.get() {
            return;
        }
        let Some((id, fan)) = session(&state) else { return };
        let cursor = if append { pl_view.next_cursor.borrow().clone() } else { None };
        if append && cursor.is_none() {
            return;
        }
        pl_view.syncing.set(true);
        pl_view.refresh_btn.set_sensitive(false);
        update_playlist_status(&pl_view);
        spawn_guarded(
            &ev_tx,
            move |page| Event::Playlists { page, append },
            move || Account::new(&id).playlists(fan.id, cursor.as_deref(), 50).map(|(p, _)| p).map_err(err_text),
        );
    })
}

/// Reads a page of the account feed in a thread (`spawn_guarded`: `loading` is released even if the thread panics). No effect if
/// a read is in progress, when logged out, or without a next page for `append`.
fn make_request_feed(ui: &Ui) -> Rc<dyn Fn(bool)> {
    let Ui { state, ev_tx, pages: PageViews { feed_view, .. }, .. } = ui.clone();
    Rc::new(move |append: bool| {
        if feed_view.loading.get() {
            return;
        }
        let Some((id, fan)) = session(&state) else { return };
        let older_than = feed_view.next_token().filter(|_| append);
        if append && older_than.is_none() {
            return; // no next page
        }
        let generation = feed_view.generation.get();
        feed_view.set_loading(true);
        spawn_guarded(
            &ev_tx,
            move |page| Event::Feed { generation, page, append },
            move || Account::new(&id).feed(fan.id, older_than).map(|(page, _)| page).map_err(err_text),
        );
    })
}

fn make_request_discover(ui: &Ui) -> Rc<dyn Fn(u32, bool)> {
    let Ui { ev_tx, pages: PageViews { explorer_view, .. }, .. } = ui.clone();
    Rc::new(move |page: u32, append: bool| {
        let si = explorer_view.sort.selected() as usize;
        let ti = explorer_view.time.selected() as usize;
        // Location chosen from the suggestions: filtered by the server (geoname_id). Otherwise, the text filters client-side.
        let place = explorer_view.loc_id.get();
        let params = DiscoverParams {
            sort: SORTS.get(si).map(|(s, _)| s.to_string()).unwrap_or_else(|| DEFAULT_SORT.into()),
            page,
            tag: explorer_view.tag.text().trim().to_string(),
            window_days: TIME_WINDOWS.get(ti).map(|(d, _)| *d).unwrap_or(0),
            geoname_id: place,
            ..DiscoverParams::default() // no genre: the Tag field handles it
        };
        let loc = if place != 0 { String::new() } else { explorer_view.loc.text().trim().to_string() };
        // A new page 0 replaces everything that was requested before; “load more” continues the current generation.
        let generation = if append { explorer_view.request_gen.get() } else { explorer_view.request_gen.next() };
        spawn_event(&ev_tx, move || fetch_discover(params, &loc, append, generation));
    })
}

fn make_request_search(ui: &Ui) -> Rc<dyn Fn(String)> {
    let Ui { ev_tx, pages: PageViews { explorer_view, .. }, .. } = ui.clone();
    Rc::new(move |q: String| {
        // All / Artists / Albums / Tracks filter: requested from the server (more results of the wanted kind
        // than by filtering a “all” search locally).
        let filter = explorer_view.kind_mode.get().map_or("", ItemKind::search_filter);
        let generation = explorer_view.request_gen.next();
        spawn_event(&ev_tx, move || {
            let r = discover::search(&q, filter).map(rows_from_hits);
            Event::Explorer { mode: ExplorerMode::Search, page: 0, result: r.map_err(err_text), append: false, artist: false, generation }
        });
    })
}

fn make_request_artist(ui: &Ui) -> Rc<dyn Fn(String, String)> {
    let Ui { ev_tx, pages: PageViews { explorer_view, .. }, .. } = ui.clone();
    Rc::new(move |url: String, name: String| {
        let generation = explorer_view.request_gen.next();
        spawn_event(&ev_tx, move || {
            let r = discover::artist_albums(&url, &name).map(rows_from_hits);
            Event::Explorer { mode: ExplorerMode::Search, page: 0, result: r.map_err(err_text), append: false, artist: true, generation }
        });
    })
}

/// Explorer rows (and their number) for search results.
fn rows_from_hits(hits: Vec<discover::SearchHit>) -> (Vec<ExplorerRow>, u64) {
    let rows: Vec<ExplorerRow> = hits
        .into_iter()
        .map(|h| ExplorerRow {
            title: h.name,
            sub: format!("{} · {}", h.band, h.kind.label()),
            url: h.url,
            art: h.art_url,
            kind: h.kind.or_album(),
        })
        .collect();
    let total = rows.len() as u64;
    (rows, total)
}

/// Loads a “Discover” page (in a background thread). Period and typed location (without a chosen suggestion)
/// applied client-side (`w` only accepts 0/90/365; a chosen location is filtered by the server, `geoname_id`): if active, we sweep
/// several pages.
fn fetch_discover(params: DiscoverParams, loc: &str, append: bool, generation: u32) -> Event {
    let (page, days) = (params.page, params.window_days);
    let filtering = !loc.trim().is_empty() || days > 0;
    let now = now_secs() as i64;
    let mut rows: Vec<ExplorerRow> = vec![];
    let mut total = 0u64;
    let mut fetched = 0u32;
    let mut err = None;
    loop {
        let mut pp = params.clone();
        pp.page = page + fetched;
        match discover::discover_auto(&pp) {
            Ok(pg) => {
                total = pg.total;
                rows.extend(pg.items.iter().filter(|it| discover::item_matches(it, loc, days, now)).map(xrow_from_discover));
            }
            Err(e) => {
                err = Some(e);
                break;
            }
        }
        fetched += 1;
        if !filtering || fetched >= MAX_AUTO_PAGES || rows.len() >= MAX_AUTO_ROWS {
            break;
        }
    }
    let next = page + fetched; // next page to load with “Load more”
    let result = match err {
        Some(e) => Err(err_text(e)),
        None => Ok((rows, total)),
    };
    Event::Explorer { mode: ExplorerMode::Discover, page: next, result, append, artist: false, generation }
}

/// Loads the albums `urls` (from disk if downloaded, otherwise from Bandcamp: one request per album,
/// spaced by the minimum request pacing; those that fail are skipped) and sends them, merged into a single queue under `name`, in the event
/// built by `wrap` (`Event::Tracks` to play, `Event::Queue` to add to the queue). A single album: as is.
fn fetch_albums(
    name: &str,
    urls: &[String],
    identity: Option<&str>,
    ev_tx: &async_channel::Sender<Event>,
    wrap: fn(Result<Album, String>) -> Event,
) {
    if urls.len() > 1 {
        let _ = ev_tx.send_blocking(Event::Info(format!("Loading the {} albums by {name}…", urls.len())));
    }
    let roots = offline::offline_roots();
    let (mut albums, mut failed, mut last_err) = (vec![], 0_usize, None);
    for url in urls {
        if let Some((a, _)) = offline::try_load_album_in_roots(url, &roots) {
            albums.push(a);
            continue;
        }
        match bandcamp::fetch_album_auth(url, identity) {
            Ok(a) => albums.push(a),
            Err(e) => {
                failed += 1;
                last_err = Some(err_text(e));
            }
        }
    }
    let result: Result<Album, String> = if urls.len() == 1 && albums.len() == 1 {
        Ok(albums.remove(0))
    } else {
        offline::combine_albums(name, albums).ok_or_else(|| last_err.unwrap_or_else(|| "no readable album".into()))
    };
    let ok = result.is_ok();
    let _ = ev_tx.send_blocking(wrap(result));
    if ok && failed > 0 {
        let _ = ev_tx.send_blocking(Event::Info(format!("{failed} album(s) could not be loaded.")));
    }
}
