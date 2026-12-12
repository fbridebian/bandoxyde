# Bandoxyde: instructions for code agents

Bandcamp player for Linux: terminal client `bandoxyde` and GTK4/libadwaita interface `bandoxyde-gtk`. The core (crate `bandoxyde`,
`src/`) does not depend on the interface; the interface lives in `src/bin/bandoxyde-gtk/`. The module list is in `ARCHITECTURE.md`:
keep it up to date if you add, rename or remove a module (`scripts/check-docs.sh` reports a forgotten module).

## Delivery (takes priority over the rest of the file)
- **Do not compile on your side**: no `cargo build`, `cargo clippy`, `cargo test`, nor `make check` / `make smoke`. The person compiles and tests
  at their end. The only checks to run are the ones that do not compile: `cargo fmt --check` (if `cargo` is present), `bash scripts/check-docs.sh` and
  `bash scripts/check-version.sh`.
- **Deliver changes as a `.patch` file** (unified diff, `a/…` and `b/…` paths, applicable from the project root with
  `git apply` or `patch -p1`), not as whole files. Name it after the change, include the documentation updates in it
  (`README.md`, `ARCHITECTURE.md`…) and check that it applies with `patch -p1 --dry-run`.
- Say in your reply that the code has not been compiled: do not present it as verified.

## Verify before handing in
`make check` chains the first four lines below, `scripts/check-docs.sh` and `scripts/check-version.sh` (see the `Makefile`; `make help`). This is the list
that **the person** runs after applying your patch: you do not compile (see “Delivery”).
Only run `cargo fmt --check`, `bash scripts/check-docs.sh` and `bash scripts/check-version.sh`: none of them compiles.

    cargo fmt --check                            # style (rustfmt.toml: 140 columns); `cargo fmt` to fix
    cargo clippy --all-targets -- -D warnings    # no warning tolerated: remove dead code, do not hide it (see exceptions)
    cargo test                                   # without network; the `network_*` tests (`#[ignore]`) query Bandcamp
    cargo test sequence                          # a single module: the filter applies to the test path (`sequence::tests::…`)
    cargo test --lib offline                     # core only (crate `bandoxyde`); interface: `cargo test --bin bandoxyde-gtk filters`
    bash scripts/check-docs.sh                   # doc ↔ code, without compiling: quoted constants, modules, CLI subcommands, language (English only), file size (warning)
    bash scripts/check-version.sh                # tag ↔ version consistency, without compiling: Cargo.toml is never behind the latest v* tag
    xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh   # interface smoke test (`make smoke`)

- Prerequisites: Rust ≥ 1.89, ALSA headers, GTK ≥ 4.12, libadwaita ≥ 1.5, libdbus, `pkg-config`. Without the interface:
  `--no-default-features` (the GTK binary requires the `gui` feature, see `Cargo.toml`).
- The lints are in `Cargo.toml` (`[lints]`) and `clippy.toml`: `cargo clippy --all-targets` is enough, without a flag. `unsafe_code`, `clippy::unwrap_used`
  and `clippy::expect_used` are denied (allowed in tests): propagate the error with `?` / `context`, or rephrase so that the case cannot arise.
- The only exceptions: `#![allow(clippy::result_large_err)]` in `lib.rs` (`ureq::Error` weighs ~270 bytes and this type comes from the dependency),
  `#[allow(clippy::too_many_arguments)]` on the reading loop of `collection/workers.rs` and `#[allow(clippy::expect_used)]` on the `Deref`s
  of `DoneGuard` (`guard.rs`, state present except during `drop`). Do not add any other: fix the code.
- The project contains no `unsafe`: the inter-process lock of `fsutil.rs` goes through the standard library's `File::lock`.
  Do not reintroduce a direct system call (`extern "C"`): first look for the equivalent in `std`.
- Do not edit `Cargo.lock` by hand.
- You do not compile (see “Delivery”): say so, do not present uncompiled code as verified. `cargo fmt --check` and
  `scripts/check-docs.sh` work without compiling. For the person who compiles without `rustup` (versioned Rust, `PATH`, long first
  build): `docs/ENVIRONMENT.md`.

## Conventions
- Everything is in English: comments, doc comments, interface messages, README. English typography (“ ”, …).
- Error messages of the interface: a toast (`Event::Error`, the `Err` of a result event) is a sentence of its own, shown as it is, **without** an
  “Error: ” prefix. Only a persistent label that replaces normal content starts with it (the status line of the Explorer, a failed playlist
  row), because there nothing else says that it is an error.
- **Target language: English**, for the whole project (test names included). No new comment, message or test name in French. Test names: in English,
  in `snake_case`, saying the expected behavior (`failed_address_blocked_until_the_delay_ends`). Code identifiers stay as they are
  in a test name (`find_local_track_with_several_index_keys_per_album`, `https`, `cookie`). A test that really queries Bandcamp starts with `network_` and carries
  `#[ignore = "network: cargo test -- --ignored"]`.
- Re-exports: `bandcamp/mod.rs` and `offline/mod.rs` list their public names **explicitly** (`pub use http::{…};`). New public function or
  type in `bandcamp/{http,kind,parse}.rs` or `offline/*.rs`: add it to that list (and to the `//!` block of the `mod.rs`), otherwise it stays
  invisible outside the module. A `pub(super)` item is imported by its path (`use super::index::save_index;`), without `use super::*;`.
- Where is an interface name defined? `prelude.rs` lists, next to each module, its main names; otherwise
  `grep -rn "fn name\b" src/bin/bandoxyde-gtk` (the modules of `collection/` are described in `collection/mod.rs`).
- In the GTK binary: `pub(crate)`, and `use crate::prelude::*;` (`prelude.rs` is the single list of common imports). A new
  module = `mod x;` in `main.rs` + `pub(crate) use crate::x::*;` in `prelude.rs`, in alphabetical order (rustfmt sorts them).
- Account identity (cookie): `identity(&state)` (`common.rs`) rather than a hand-written `state.identity.borrow().clone()`; cookie and fan
  together (authenticated request): `session(&state)`, not a hand-written `(identity(&state), state.fan.borrow().clone())`. Unix time: `now_secs()`
  (core, `fsutil.rs`), not a hand-written `SystemTime::now().duration_since(UNIX_EPOCH)` (the only exception: the random seed of
  `Player::new`, which wants nanoseconds).
- Already downloaded album: `offline::try_load_album_in_roots(url, &offline::offline_roots())` (core, `offline/albums.rs`; it also returns the root that provided it), never
  a hand-written `for root in offline_roots()` loop: the “first root that contains the album” rule stays in one place.
- “https only” address (streams, covers, links to open, remote pages): `bandcamp::is_https(url)` (`bandcamp/http.rs`), never a hand-written
  `starts_with("https://")`: the rule stays searchable (`grep -rn is_https src`) and only changes in one place. Only `join_location` (absolute
  address in `http://` or `https://`) and `is_bandcamp_host` (which reads the scheme to extract the host) read the prefix themselves.
- Configuration in the GTK binary: `config::load()` is called only once, in `main()` before `app.run()` (no window exists yet); the
  pages receive this copy as a parameter (`cfg: &Config`, `Config::effective_download_dir`). No `config::load()` or `config::download_dir()` in a
  `build_*` or in a GTK-thread handler: a background thread reads them (`make_rebuild_albums`), the result comes back through an `Event`.
- Errors: `anyhow`, shown to the user with `err_text` (`common.rs`, = `format!("{e:#}")`): `.map_err(err_text)`.
- Confirmation dialog (“Cancel” and one action): `confirm_dialog(parent, title, text, label, appearance, action)` (`common.rs`); `action_dialog(title, text, label, appearance)` (no parent: it is given to `present(Some(parent))`)
  when the dialog carries a field or another handler (rename). No copied `adw::AlertDialog::builder()`: “Cancel” is already the
  default and close response there, the action is `Destructive` for a deletion, `Suggested` otherwise.
- Background work in the GTK binary: the main thread never blocks, and each case has its helper in `background.rs` (`spawn_event`,
  `spawn_events`, `spawn_guarded` / `DoneGuard`, `spawn_then`, `spawn_save`), never a hand-written `thread::spawn` (except the long workers that `THREADS.md` lists). The choice of helper
  and the associated rules are in `THREADS.md`, section “Launching background work in the interface”.
- GTK closures: capture with `glib::clone!(#[strong] a, #[strong] b, move |…| …)` (glib ≥ 0.20 syntax; the old form
  `@strong a => …` no longer exists), never with a `let (a, b) = (a.clone(), b.clone());` before the closure. `#[strong]` only: it is an
  ordinary clone, whereas `#[weak]` would ignore the closure once the widget is destroyed. In a function that receives `ui: &Ui`, take
  what you need with `let Ui { a, b, .. } = ui.clone();`, then `clone!` or `move`. The fields of `Ui` are grouped by page (`ui.queue`,
  `ui.pages`, `ui.playback`, `ui.explorer`, `ui.download`): a group field is taken with a nested pattern, which keeps its short name
  (`let Ui { queue: QueueView { list, .. }, pages: PageViews { col_view, .. }, ev_tx, .. } = ui.clone();`), and a new field goes in the
  group of its page, not directly in `Ui`. Only owned variables are captured: no field
  (`explorer_view.loc`: bind it to a variable first) and no reference (`ui: &Ui`: first do `let ui = ui.clone();`).
  A parameter received by reference (`&Rc<…>`) is therefore owned with `let (a, b) = (a.clone(), b.clone());` before the closure: this is the only
  case where that form stays correct (`#[strong]` on a reference would clone the reference, not the value), with a comment that says so.
  The widgets of the bottom bar and the header menu are grouped in `ui.bar` (`PlayerBar`) and `ui.menu` (`HeaderMenu`): they are taken
  the same way, `let PlayerBar { play_btn, .. } = ui.bar.as_ref().clone();` (owned variables).
- `BANDOXYDE_DEBUG=1` enables diagnostic traces (player): they are kept behind `diag::debug_enabled()`. Every diagnostic message
  starts with its domain in square brackets (`[audio]`, `[http]`, `[data]`…), see `diag.rs`. The core only writes to stderr through
  `diag::report("domain", format_args!(…))` (no `eprintln!` in `src/` outside `cli/` and the interface): the prefix is added for you.
- Tunable values (delays, caps, numbers of attempts, cache sizes): a named constant in the code, **never** copied as
  numbers into the README, `CLAUDE.md`, `ARCHITECTURE.md` or a comment elsewhere. Write “see `NAME` in `file.rs`”:
  if the value changes, the doc does not lie. A number that comes from a measurement (for example “≈100 pages before a 429”) is still allowed, with its source.
- File size: a `.rs` file that grows too much becomes a folder (`x.rs` → `x/mod.rs` + submodules by role), to stay easy to
  browse. The threshold is the variable at the top of `scripts/check-docs.sh` (a warning, not an error; `tests.rs` files are exempt). A
  split is done **with identical behavior**: a rename or a side extraction may go with it, but the patch description
  lists them. The `mod.rs` explicitly re-exports the public names
  (the paths used elsewhere do not change); `ARCHITECTURE.md`, the map below and the other pages that cite the old file are
  updated in the same patch.
- **Compatibility floor: Ubuntu 24.04 LTS (GTK 4.14, libadwaita 1.5).** The `gtk`/`adw` crate features in `Cargo.toml` (`v4_12`, `v1_5`) are
  what keep the build warning-free *and* what keep the binary loadable on 24.04: do not raise them without deciding to drop it. Raising
  `adw` to `v1_6` or more makes the binary need that libadwaita at run time (a different build machine does not change that) and marks
  the 1.5 dialog classes deprecated again. The dialogs are the `adw::Dialog` family (1.5): `adw::AlertDialog` (`common.rs`:
  `confirm_dialog`, `action_dialog`), `adw::AboutDialog` and `adw::PreferencesDialog` (`dialogs.rs`); they are presented with
  `present(Some(parent))`. Do not go back to `MessageDialog`, `AboutWindow` or `PreferencesWindow`, and do not add `#[allow(deprecated)]`.
  Rust is separate: `rust-version` only matters to whoever compiles (see the comment on `fetch_update` in `infocache.rs`), not to the
  binary. A newer GTK/libadwaita API is only adopted if it exists on 24.04 or if its use is guarded; the decision is the person's.

## Quick map: need → file
| Need | Where |
|---|---|
| Player header buttons (♥, +, download) | `info_header.rs`: `sync_header_buttons` |
| Widgets of a page or the window | `ui/` (`mod.rs`: `Ui` and its groups `PageViews`, `PlaybackState`, `ExplorerState`, `DownloadState`, `Ui::build`, `build_pages`, `build_window`; `header.rs`, `queue_page.rs`, `player_bar.rs`: `build_header`, `build_queue_page`, `build_player_bar`), one module per page (`collection/`, `explorer/`, `feed_page/`, `offline_page/`, `playlists_page/`, `local_playlists.rs`) |
| Signal wiring, keyboard shortcuts, Ctrl+1…7 tabs | `wiring/` (`wire_*`, one file per theme; `shortcuts.rs`: `show_tab`, `tab_fields`); calls in `main.rs` |
| Background load triggered by the interface | `actions.rs` (`make_*`, `Actions::new`) |
| Messages from the audio thread or background tasks | `events.rs` (`Cmd` / `Event`); `handlers/` (`handle_event` dispatches) |
| mp3 downloads (album, batch, Collection or Explorer list, playlist, folder) | `downloads/` (`mod.rs`: entry points and confirmations; `batch.rs`: background thread and summary); a playlist's album list: `offline_playlists::album_urls`, `Playlist::album_urls` |
| Context menu of the rows (right click, ⋮), ♥; menu of the Downloads tab rows (`make_offline_menu`) | `list_menu/` (`mod.rs`: `make_row_menu`, `make_offline_menu`, `toggle_wishlist`, `Menu`; `remote.rs` and `downloaded.rs`: menu entries, with `menu.item(…)`) |
| Playlists tab (local + account playlists, source selector); local playlist actions (rename, delete, move, remove, add to a playlist: `run_local`, `add_local_popover`) | `playlists_page/` (`mod.rs`: `PlaylistView::replace_local` / `replace_online`; `page.rs`: construction, filter; `rows.rs`: rows and actions of their buttons); `local_playlists.rs` (`handle_local_action`); reading the file: `actions.rs` (`make_rebuild_playlists`), result: `Event::LocalPlaylists` |
| Feed tab (account feed: releases, suggestions; read-only) | `feed_page/` (`mod.rs`: `FeedView`; `filter.rs`: filter; the rows are the Explorer's: `build_result_factory`, `explorer/result_rows.rs`), `wiring/feed.rs`, reading: `actions.rs` (`make_request_feed`) → `Event::Feed`; core: `feed.rs` (parsing of an undocumented endpoint, tested on `tests/fixtures/feed_suggestions.json`), `bandoxyde feed --raw` |
| Text / location / tag filters; background reading of locations and tags (Collection, Wishlist and Feed: same readers, same table) | `collection/filters.rs`; `collection/workers.rs`; Feed: `feed_page/filter.rs` |
| Grouping by artist | `collection/tree.rs` |
| Covers (textures, failures, disk cache) | `cover_cache.rs`; core: `covers.rs` |
| Playback, queue, shuffle / repeat | `player/` (`mod.rs`: `Player`; `playback.rs`: `Playback`, gapless; `prefetch.rs`: pre-download), `requests.rs` (playback requests, tested without audio), `sequence.rs` (core); audio thread: `audio.rs`; MPRIS: `mpris.rs` |
| Bandcamp network: requests / page parsing | `bandcamp/http.rs` / `bandcamp/parse/` (`tralbum.rs`, `page_meta.rs`, `dates.rs`) |
| Downloaded albums (disk, index, sizes, expected tracks); Downloads tab (list, sorting, folder, “Incomplete” badge) | `offline/`; `offline_page/` (`mod.rs`: view and filter; `rows.rs`: rows; `folders.rs`: actions on folders) |
| Terminal client subcommands | `main.rs` (`USAGE` and dispatch); `cli/` (one subcommand per file; `cli/args.rs`: `has_flag`, `flag_number`) |
| Threads, locks, lock order | `THREADS.md` |
| Confirmation dialog (deletion, download again, logout); renaming a playlist | `common.rs` (`confirm_dialog`, `action_dialog`); `local_playlists.rs` (`rename_playlist_dialog`) |
| Frequent step-by-step addition (event, subcommand, tab, download) | `docs/RECIPES.md` |
| Building without `rustup`, first build, smoke test | `docs/ENVIRONMENT.md` |
| Checking that the doc tells the truth (without compiling) | `scripts/check-docs.sh` |
| Points to fix from the audit (status, dependencies between them) | `docs/AUDIT.md` |

## GTK interface, recipes, environment: separate documents
These three subjects have their own page, to read **when you touch that area** (no need to read everything before starting):
- `docs/INTERFACE-GTK.md`: where to touch in the interface (`ui/`, `wiring/`, `events.rs`, `handlers/`, `actions.rs`), never blocking the GTK thread,
  `DoneGuard`, downloads (`downloads/`), header buttons (`sync_header_buttons`), minimum window size.
- `docs/RECIPES.md`: new event, new terminal client subcommand, new download, new tab, new public API of the core.
- `docs/ENVIRONMENT.md`: building without `rustup` (versioned Rust from the repositories, `PATH`), duration of the first build, smoke test, measurements.

## Network and data
- Client-side rate limiting (`MIN_REQ_INTERVAL` between two requests to bandcamp.com and `RATE_LIMIT_WAIT` after a 429, in
  `bandcamp/http.rs`) and the `bandcamp::bulk_pause` pause (`BULK_PAUSE`, same file) between two items of a long background job (batch,
  pre-download, tag/location reads): do not work around them, and do not add a module-specific pause.
- Threads and locks (who owns what, lock order, rules): `THREADS.md`, to reread before adding a thread, a `Mutex` or a `static`.
- Audio thread: it never does network or file reads. The playback request logic is in `requests.rs` (without audio, tested
  with a fake `Deck`); `Player` calls it through `drive`. A playback request (`Player::request_*`) whose bytes are not already in memory (pre-downloaded) starts
  their loading (file or network) in a thread and hands control back; `poll_load` returns the result. Do not call `play_index` & co (the terminal client's
  synchronous API) from the audio thread.
- A person's file that is re-read to be modified and then rewritten (config, index) is read with `fsutil::load_json_for_update`: an
  unreadable file is set aside (`<name>.corrupt-<date>`), never overwritten by an `unwrap_or_default()` followed by a `save`. `load_json` stays for
  simple consultation. Local playlists (`offline_playlists/`) refuse to rewrite an unreadable file.
- A file that may come from a shared folder (NAS) or an `album.json`: local cover, local track, the `album.json` itself. It is read with
  `fsutil::read_file_in` (confined to the known folders, symbolic links resolved) or `fsutil::read_file_capped` (ordinary file, capped), never with
  a `std::fs::read`: a link to `/dev/zero` or a pipe would block or exhaust memory. A byte slice on external data
  (`&b[8..12]`, `&s[..n]`) is taken with `get(..)` or brought back to a character boundary, so as not to panic.
- Failed covers: negative cache of duration `FAILED_RETRY_DELAY` in `cover_cache.rs`, so as not to download them again at each
  scroll. Do not work around it by emptying `requested` anywhere other than in `CoverCache`.
- HTTP redirects: followed by hand, relative address resolved by `join_location` (`bandcamp/http.rs`). The account cookie is only sent to bandcamp.com domains. Configuration and cache files are written through
  `fsutil` (atomic write, 0600 permissions; `*_durable` with `fsync` for the person's data: playlists, index, settings).
