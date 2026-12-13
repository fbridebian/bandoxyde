# Threads and locks

Reference page: who owns what, who talks to whom, and which locks must never be nested. To reread before adding a thread, a
`Mutex` or a `static`. The details of each module are in `ARCHITECTURE.md`.

## Who owns what

| Thread | Owns | Must never |
|---|---|---|
| **GTK thread** (main loop) | All the widgets, the interface's `Rc<RefCell<…>>` / `Rc<Cell<…>>` state (including the logical locks `downloading`, `syncing`, `busy`), MPRIS (`glib::spawn_future_local`) | Block: network, disk, D-Bus keyring. Everything goes through a background thread; the interface's only read of `config.json` is the one in `main()`, before `app.run()` (no window exists yet), and its copy is passed to the pages |
| **Audio thread** (`audio.rs`) | The `Player` (rodio is not `Send`), the queue, the playback order (`Sequencer`), the playback request engine (`requests.rs`) | Do network or read a file: `Player::request_*` starts the load in a thread and hands control back |
| **Track loading threads** (one per request, `Player::spawn_load`) | Nothing: they send their bytes back to the `Player` through a channel (`loaded_tx` → `poll_load`) | Touch the `Player` |
| **Action threads** (`spawn_event`, `spawn_events`, `spawn_guarded`, `spawn_then`, `spawn_save` of `background.rs`; `thread::spawn` of the `downloads` module…) | A one-off job (request, reading or writing files) | Touch the widgets: the result comes back through an `Event` |
| **Cover threads** (`cover_cache.rs`, `COVER_WORKERS`) | The shared receiver of URLs (`Arc<Mutex<Receiver>>`) | Hold this lock during `covers::fetch`: only one thread would download at a time |
| **Playlist loader threads** (`offline_playlists/resolve.rs`, `LOAD_THREADS`, `std::thread::scope`) | One chunk of a local playlist's entries (page reloaded or album re-read from disk); the threads end before `load_as_album` returns | Outlive the call, or take a lock: they only use the shared HTTP agent |
| **Background reading threads** (`collection/workers.rs`, `run_batch` downloads: single album or batch) | A long job, interleaved with `bandcamp::bulk_pause()` | Chain requests without a pause |

## Who talks to whom

- **Interface → audio thread**: `mpsc::Sender<Cmd>` (`events.rs`). A command never waits for a response.
- **Audio thread → interface** and **any background thread → interface**: `async_channel::Sender<Event>`, handled by `handlers/` on the
  GTK thread. From a thread: `send_blocking` (or `spawn_event`); from the GTK thread: `try_send`, never `send_blocking`.
- **Banner “Cancel” button → download thread**: `Arc<AtomicBool>` (`ui.download.batch_stop`), read between two tracks (`download_album_with`).
- **Loading threads → `Player`**: an internal `mpsc` channel. Each playback request carries a number (`ticket`); the result of an
  abandoned request (new request, stop, new queue) is ignored on arrival, and the thread, which compares its `ticket` to the live
  number (`Requests::live_ticket`) before opening a connection, no longer downloads the track.

## Launching background work in the interface

Single source of these rules: `CLAUDE.md`, `docs/INTERFACE-GTK.md` and `docs/RECIPES.md` refer to it. They apply to the **GTK binary**
(`src/bin/bandoxyde-gtk/`), whose main thread must never block (network, disk, D-Bus keyring). The helpers are in
`background.rs`; do not hand-write a `thread::spawn` + `send_blocking`, nor a `thread::spawn` + `async_channel::bounded(1)` +
`glib::spawn_future_local`.

| Need | Helper |
|---|---|
| A single event at the end | `spawn_event(&ev_tx, move \|\| -> Event { … })` |
| Several events (progress, then result), no lock to release | `spawn_events(&ev_tx, move \|ev_tx\| …)` |
| The thread must release a logical lock (`downloading`, `syncing`, `busy`) even if it panics, and has only one result to return | `spawn_guarded(&ev_tx, end, work)`: you give the end event and the work |
| Same, but several events or a requested stop | `DoneGuard` (`guard.rs`) created in the thread with the failure state; replace it with the result (`*guard = result`) and do not send the end event yourself: the guard sends it when dropped |
| The result cannot travel in an `Event` (a closure that captures widgets or `Rc`s handles it) | `spawn_then(work, then)`: the thread only receives `work`, `then` stays on the GTK thread |
| Writing a setting, or any other optional job with nothing to report | `spawn_save(move \|\| config::set_…(…))` |

- A bare `thread::spawn` only remains for long workers (`collection/workers.rs`, `downloads/mod.rs` (`start_download`), covers, audio).
- The thread captures neither widgets nor `Rc`s (not `Send`); its result comes back through an `Event`, handled by `handlers/` on the GTK thread.
- A read whose stale response must be dropped: a generation number in the `Event`, compared in the handler
  (`Event::LocalPlaylists`, `PlaylistView::local_gen`; `Event::Feed`, `FeedView::generation`; `Event::Explorer`, `ExplorerView::request_gen`; all of them a `Generation` of `common.rs`,
  like the delays of the search field, of the filters and of the seek bar;
  `Event::ListMsg`, the `library::generation()` of the sync). An event that releases a lock of the interface (`SyncDone`, `Playlists`, `Feed`…) is never
  dropped for being stale: it must always release it.
- The core (`src/`) and the terminal client start their threads directly with `std::thread::spawn` (`infocache.rs`, `player/mod.rs`…), with
  the locks and the order of this page.

## Locks and global state of the core

All `Mutex`es are taken with `lock_or_recover` (`lock.rs`): a lock poisoned by a panic is taken back, not propagated. The protected
data are caches, counters or atomically written files, which every operation leaves valid.

| Lock | Protects | Where |
|---|---|---|
| `STORE_LOCK` + file lock `store.lock` (`store_lock()`) | The read → modify → rewrite cycles of `offline_playlists/` (playlists), `offline` (`index.json`) and `config.rs` (`config.json`, through `update`), between threads **and** between processes; also the writing of the account caches (lists, tags, locations, album infos) relative to `library::clear` (see `GENERATION`), and the removal of an item from a list cache (`library::remove_cached`) | `fsutil.rs` |
| `GENERATION` (`AtomicU64`, not a lock) | Generation of the account caches, incremented by `library::clear` **under `store_lock`**; a background thread reads it at the start (`library::generation`) and writes through `library::write_if_current`, which compares it under `store_lock` and writes nothing if it changed | `library.rs` |
| `INDEX_CACHE` | In-memory copy of `index.json` (`shared_index`) | `offline/index.rs` |
| `CONFIG_CACHE` | In-memory copy of `config.json` (`config::load`), re-read only when the file changes | `config.rs` |
| `PACING` | Minimum pacing of requests and pause after a 429 | `bandcamp/http.rs` |
| `RATE_LIMIT_HOOK` | “Bandcamp is limiting requests” callback (toast) | `bandcamp/http.rs` |
| `IN_FLIGHT` | Pages being loaded (no duplicates) | `infocache.rs` |
| `ACTIVE_LOADS` (`AtomicUsize`, not a lock) | Number of background album-info loads (cap `MAX_BACKGROUND_LOADS`); a `Slot` gives its place back when dropped | `infocache.rs` |
| `AGENT`, `AGENT_NOREDIR`, `AGENT_STREAM` (`OnceLock<ureq::Agent>`) | The shared HTTP clients (pages and APIs; requests whose redirects are followed by hand; audio and cover streams, whose redirects are also followed by hand): built once, never modified, thread-safe | `bandcamp/http.rs` |
| `EVICT` (`EvictCounter`, atomic; one in each of the two files) | Writes since the last housekeeping of the disk cache (`EVICT_EVERY`) | `infocache.rs`, `covers.rs` |
| `ENABLED` (`OnceLock<bool>`, in `debug_enabled`) | `BANDOXYDE_DEBUG`, read once | `diag.rs` |
| `CURSORS` | Pagination cursors of the last Explorer search | `discover/web.rs` |
| `Prefetch.slot`, `.fails`, `.inflight` | Pre-downloaded bytes of the next track, failures, downloads in progress | `player/prefetch.rs` |

## Rules

1. **`store_lock()` is not reentrant**: never nest it (deadlock). Never hold it during a network request; hold it
   for the whole read → modify → rewrite cycle, no less. The `offline` functions that modify the index do so under this lock;
   reads (`shared_index`, `is_downloaded`) do not take it.
2. **Lock order**: `store_lock` then `INDEX_CACHE` or `CONFIG_CACHE`, never the reverse (`save_index` and `config::save_in` empty the in-memory
   copy under `store_lock`; `shared_index` and `config::load` only take their own cache). Never take `store_lock` while holding
   `INDEX_CACHE` or `CONFIG_CACHE`. The two caches are taken only long enough to compare or replace an entry, never during the file read
   (rule 3): the fingerprint (modification date + size) is taken before reading, so a concurrent write is re-read on the next call.
3. **Never sleep or do I/O while holding a core `Mutex`.** `throttle()` releases `PACING` before its `sleep`: a
   `while let` or a `match` on `pacing().…` would keep it taken for the whole body (see the comment in `throttle`).
4. **`RATE_LIMIT_HOOK` stays taken during the callback call**: the callback must neither block nor call `set_rate_limit_hook`
   (deadlock). The interface's one does a `try_send`, nothing else.
5. **`Prefetch` only takes one lock at a time** (`slot`, `fails` or `inflight`): do not nest them. `take_or_wait` waits for an ongoing
   pre-download by polling (sleep between two tries, no lock held); the pre-download thread deposits its bytes
   (`put`) BEFORE lifting its reservation (`end`), and always lifts it, even on panic.
6. **A new thread that talks to the interface goes through `Event`**, with the helper from “Launching background work in the interface” (above). The thread captures neither widgets nor `Rc`s (not `Send`).
7. **A new global `static` or `Mutex`** is added to the table above, with its order relative to the other locks.
8. **Pauses toward Bandcamp**: request pacing is applied to every request; background jobs that chain hundreds of
   them call `bandcamp::bulk_pause()` between two items. No module-specific `sleep`.
9. **No thread per item in a background job**: a job that chains hundreds of addresses loads in its own thread
   (`infocache::prefetch_now`), not through `infocache::prefetch`, which starts a thread and returns: threads would pile up during a
   pause after a 429. `infocache::prefetch` and `refresh` are capped (`MAX_BACKGROUND_LOADS`): beyond that, the request is dropped.
