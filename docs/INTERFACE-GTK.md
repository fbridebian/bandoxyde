# GTK interface: where to touch, and the pitfalls

Detail of the “GTK interface” section of `CLAUDE.md` (general conventions and verification commands: see that file;
step-by-step recipes: `docs/RECIPES.md`).

- `ui/`: widgets and the shared `Ui` state (construction only, no wiring). `wiring/`: one `wire_*` function per group
  of widgets, one file per theme (`lists.rs`, `controls.rs`, `explorer.rs`, `feed.rs`, `window.rs`, `shortcuts.rs`). `events.rs`: `Cmd` (to the audio thread) and `Event` (to the interface). `handlers/`: one handler per event
  theme. `actions.rs`: background loads (one `make_*` function per action, assembled by `Actions::new`). One page per module (`collection/`, `offline_page/`, `explorer/`…).
- Construction or wiring functions: one per group of widgets, small (`build_header`, `build_player_bar`, `wire_explorer_filters`…).
  Do not grow `Ui::build` or the `wire_*` functions again: add a function.
- `Ui` is grouped by page: `queue` (`QueueView`, Player tab), `pages` (`PageViews`: the other tabs and the stack), `playback`, `explorer`,
  `download` (states), `bar` and `menu`. A new field goes in the group of its page; a `let Ui { … } = ui.clone();` pattern takes a group field with
  a nested pattern (`pages: PageViews { col_view, .. }`), without changing its short name in the rest of the function.
- Pure interface logic (filters, grouping): functions without GTK (`entry_matches`, `group_by_artist`), tested in the same file.
- **Never block the GTK thread** (network, disk, D-Bus keyring), and a background thread that releases a lock (`downloading`, `syncing`,
  `busy`) must send its end event even on panic: the helper to use depending on the case (`spawn_event`, `spawn_events`,
  `spawn_guarded`, `DoneGuard`, `spawn_then`, `spawn_save`) is described in `THREADS.md`, section “Launching background work in
  the interface”. From the GTK thread, an `Event` is sent with `try_send`, never `send_blocking`.
- New event: a variant in `events.rs` **and** a line in the exhaustive `match` of `handlers::handle_event`, otherwise it does not compile.
- **Minimum window size**: `build_window` (`ui/mod.rs`) declares it through `width_request` / `height_request` (`MIN_WINDOW_WIDTH`,
  `MIN_WINDOW_HEIGHT`). The tabs breakpoint (`ICONS_ONLY_BELOW`) makes libadwaita ignore the content's minimum: without these
  values it warns (“does not have a minimum size”) and the window shrinks to almost nothing. If you widen the header (search field,
  buttons) or the playback bar, measure their minimum width (`widget.measure(gtk::Orientation::Horizontal, -1)`) and raise the constant.
- The `Player` (rodio) is not `Send`: it lives in the audio thread (`audio.rs`); the interface talks to it through `Cmd` / `Event`.
- **Downloads**: everything is in `downloads/` (a single album: `download_page`, which asks for confirmation if it is already downloaded, in the configured folder or in an old one, and then downloads it again in place; a batch: `confirm_batch_download`, the single entry point with confirmation, for an artist's albums, the displayed Collection list, the displayed Explorer results (`download_explorer_results`) or a playlist; choice of the folder). `ui.download.downloading` (`DownloadState`) is the lock
  (one download at a time): taken by `try_lock`, released by the `Event::BatchDone` handler (a single album and a batch follow the same path: `start_download`, `run_batch`, banner with “Cancel”).
  The folder is always the configured download folder: the interface does not offer a folder per download (the CLI
  accepts a `[dir]` argument). On the GTK thread, it is read with `OfflineView::download_dir()` and the “already downloaded?” state with
  `OfflineView::downloaded_page(url)` / `downloaded_dir(url)` (all the roots of `offline_roots`): these are in-memory copies, filled by `Event::OfflineAlbums` (reading `config.json` and the
  index in a thread, `make_rebuild_albums`). Do not call `config::download_dir()` or `offline::downloaded_dir` from the GTK thread. Same rule for `config::load()`: `main()` reads it once before `app.run()` and passes it to the `build_*` functions (`cfg: &Config`).
- A list row is built once by a `setup` (`setup_row`, `build_result_row`, `build_row_widget`) and its widgets are found again on each binding by a
  `RowParts::from_row` (or `from_expander`) placed next to it, which walks through the children in order. When you add or move a widget in a row,
  change both and keep the same order: `check_row_layout` (`widgets.rs`) reports a mismatch on stderr (`[ui]`), and fails an assertion in a debug
  build, at the first row displayed; without it the rows would stay half filled, in silence.
- State of the player header's buttons (♥ or “owned” icon, “+”, download): a single entry point,
  `sync_header_buttons(ui)` in `info_header.rs`. Call it again after any change of displayed album, of list (wishlist,
  collection) or of disk (download, deletion, other folder). Do not set these buttons by hand (`set_sensitive`,
  `set_wish_state`, `set_download_state` are internal details of `info_header.rs`).
- Dialogs are the `adw::Dialog` family of libadwaita 1.5 (`AlertDialog`, `AboutDialog`, `PreferencesDialog`), presented with `present(Some(parent))`: they are not separate windows (inside the window, or a bottom sheet when it is narrow). Do not raise the `adw` feature above `v1_5` without dropping Ubuntu 24.04: see `CLAUDE.md`, “Conventions”.
