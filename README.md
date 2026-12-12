# Bandoxyde — lightweight Bandcamp player (CLI + GTK4)

Bandoxyde is a lightweight, native Bandcamp player for Linux (GTK4/libadwaita, no Electron): playback, collection, wishlist, playlists,
exploration, offline mode and MPRIS. A graphical interface (`bandoxyde-gtk`) and a small terminal client (`bandoxyde`).

## Installation

Bandoxyde is built from source with Rust. You need: **Rust ≥ 1.89** (`rust-version` of `Cargo.toml`; the provided `Cargo.lock` is in format 4),
the development headers of **ALSA**, **GTK ≥ 4.12**, **libadwaita ≥ 1.5** and **libdbus**, as well as `pkg-config` and a C compiler.
Without the graphical interface (terminal client only): `cargo build --release --no-default-features`, only ALSA and libdbus are then needed.

The principle is the same everywhere: (1) install the packages, (2) check `rustc --version` (≥ 1.89), (3) build, (4) copy the binaries
and the `.desktop` file (see “Installing the binaries” below).

### Ubuntu 24.04 LTS
GTK 4.14 and libadwaita 1.5 are enough, but the repositories' Rust (1.75) is too old: install Rust with **rustup**.

    sudo apt update
    sudo apt install build-essential pkg-config curl git libasound2-dev libgtk-4-dev libadwaita-1-dev libdbus-1-dev
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh     # accept the default installation
    . "$HOME/.cargo/env"
    rustc --version                                                   # must show 1.89 or newer
    cargo build --release

### Ubuntu 26.04 LTS
The repositories' `rustc`/`cargo` (1.93) are fine, as are GTK 4 and libadwaita 1.9: no need for rustup.

    sudo apt update
    sudo apt install build-essential pkg-config git rustc cargo libasound2-dev libgtk-4-dev libadwaita-1-dev libdbus-1-dev
    rustc --version                                                   # must show 1.89 or newer
    cargo build --release

### Fedora 45
    sudo dnf install gcc pkgconf-pkg-config git rust cargo alsa-lib-devel gtk4-devel libadwaita-devel dbus-devel
    rustc --version                                                   # must show 1.89 or newer (otherwise: rustup, as on Ubuntu 24.04)
    cargo build --release

### Arch Linux
    sudo pacman -S --needed base-devel git rust alsa-lib gtk4 libadwaita dbus pkgconf
    cargo build --release

(On Arch, the headers come with the packages themselves; `rust` is always recent. If you prefer rustup, install `rustup` instead of `rust`
then `rustup default stable`.)

### Installing the binaries
The build produces `target/release/bandoxyde-gtk` (graphical interface) and `target/release/bandoxyde` (terminal client).
Installation **for your user** (without `sudo`):

    install -Dm755 target/release/bandoxyde-gtk ~/.local/bin/bandoxyde-gtk
    install -Dm755 target/release/bandoxyde     ~/.local/bin/bandoxyde
    install -Dm644 data/io.github.bandoxyde.desktop ~/.local/share/applications/io.github.bandoxyde.desktop
    install -Dm644 data/io.github.bandoxyde.svg     ~/.local/share/icons/hicolor/scalable/apps/io.github.bandoxyde.svg
    install -Dm644 data/io.github.bandoxyde.metainfo.xml ~/.local/share/metainfo/io.github.bandoxyde.metainfo.xml
    update-desktop-database ~/.local/share/applications 2>/dev/null || true
    gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor 2>/dev/null || true

Or **for all users**:

    sudo install -Dm755 target/release/bandoxyde-gtk /usr/local/bin/bandoxyde-gtk
    sudo install -Dm755 target/release/bandoxyde     /usr/local/bin/bandoxyde
    sudo install -Dm644 data/io.github.bandoxyde.desktop /usr/local/share/applications/io.github.bandoxyde.desktop
    sudo install -Dm644 data/io.github.bandoxyde.svg     /usr/local/share/icons/hicolor/scalable/apps/io.github.bandoxyde.svg
    sudo install -Dm644 data/io.github.bandoxyde.metainfo.xml /usr/local/share/metainfo/io.github.bandoxyde.metainfo.xml
    sudo update-desktop-database /usr/local/share/applications 2>/dev/null || true
    sudo gtk-update-icon-cache -f -t /usr/local/share/icons/hicolor 2>/dev/null || true

Notes:
- The `.desktop` launches `bandoxyde-gtk` **by name**: the binary must therefore be in the `PATH`. `~/.local/bin` is added to it automatically
  at login on Ubuntu and Fedora (if it already exists at that time: log in again after creating it); on Arch, add
  `export PATH="$HOME/.local/bin:$PATH"` to `~/.profile` (or to your shell's file) then log in again.
- The `.desktop` file and the icon are also used to associate the window and the MPRIS entry with the app (see below).
- **No sound?** Bandoxyde outputs through ALSA; on a PipeWire desktop you need the ALSA bridge: `sudo apt install pipewire-audio` (Ubuntu),
  `sudo dnf install pipewire-alsa` (Fedora), `sudo pacman -S pipewire-alsa` (Arch) — already present in most desktop installations.
- **Bandcamp cookie**: it is kept in the system keyring (GNOME Keyring, KWallet, KeePassXC…); without an active keyring, it falls back to a 0600 file
  (see “Bandcamp account”; the interface and `bandoxyde login` both report it at login time).
- **Updating**: `git pull` (or a new archive), `cargo build --release`, then redo the `install` commands. **Uninstalling**: delete those files;
  the data stay in `~/.config/bandoxyde`, `~/.cache/bandoxyde` and `~/.local/share/bandoxyde` (downloaded music included).
- **Coming from `bcplayer`** (the project's former name): the data folders were renamed. To keep them:
  `mv ~/.config/bcplayer ~/.config/bandoxyde; mv ~/.cache/bcplayer ~/.cache/bandoxyde; mv ~/.local/share/bcplayer ~/.local/share/bandoxyde`
  (in the downloaded music, `index.json` contains absolute paths: download again or fix them if you move the folder). The keyring
  cookie was saved under the “bcplayer” service: run `bandoxyde login` again.

## Usage
    bandoxyde-gtk                                        # graphical interface (or target/release/bandoxyde-gtk before installing)
    bandoxyde https://artist.bandcamp.com/album/name     # terminal version

Terminal client commands (type then Enter; Enter alone also toggles pause): `p` pause · `n` next · `b` previous · `s` shuffle · `r` repeat · `+`/`-` volume · `l` list · `l <text>` search the list · `3` go to track 3 · `q` quit

## Interface features
- Clickable/draggable progress bar (seeking within the track), elapsed / total time
- Volume: slider + mute button (dynamic icon)
- **Shuffle** and **repeat** (off / whole queue / track): toggle buttons in the playback
  bar, shortcuts **Ctrl+S** / **Ctrl+R**, and MPRIS properties `Shuffle` / `LoopStatus`
  (`playerctl -p io.github.bandoxyde shuffle on`, `loop Playlist|Track|None`). In the CLI: keys `s` and `r`.
- **Keyboard shortcuts** (main window):
  | Key | Action |
  |---|---|
  | **Space** | play / pause (no effect in a text field, where it types a space; on a button, it activates it) |
  | **Ctrl+F** | puts the cursor in the search of the displayed tab (queue, Feed, Collection, Wishlist, Playlists, Downloads; Explorer: the header field) |
  | **Esc** | clears the search and the Tag / Location filters of the displayed tab; with nothing to clear, keeps its usual role (closing a popover, a dialog) |
  | **Ctrl+1 … Ctrl+7** | Player, Explorer, Feed, Collection, Wishlist, Playlists, Downloads (physical keys of the digit row: works on AZERTY without Shift) |
  | **Ctrl+S** / **Ctrl+R** | shuffle / repeat |
- **Starting tab**: Collection when the Bandcamp session is valid, Explorer otherwise (the Player is empty at launch). The choice is made
  when the session check returns, and only if you have not already changed tab (or started an album) in the meantime.
- **Account-only tabs**: Feed, Collection and Wishlist only appear in the switcher when the Bandcamp session is valid;
  without a login (and at launch, before the check finishes), they are hidden and Ctrl+3 to Ctrl+5 have no effect. If you log out
  from one of them, the app moves to Explorer.
- **Starting an album** (from any tab) does not change tab: the bottom bar shows what is playing, and a click on its title
  opens the Player.
- **Loading**: while an album, an artist or a playlist is loading (from a row or the menu), a thin animated bar
  runs across the top of the content and the cursor becomes “busy”; nothing else moves.
- **Tabs**: icon + name; when the window is narrow (below `ICONS_ONLY_BELOW`, in `tabs.rs`), only the icons remain and the name moves into the tooltip.
  The window cannot be shrunk below `MIN_WINDOW_WIDTH` × `MIN_WINDOW_HEIGHT` (`ui/mod.rs`): below that, the header and the playback bar would be cut off.
- **Main menu** (top left): account (with “Logged in as …” once logged in), download folder,
  **Keyboard shortcuts** window and **About**.
- MPRIS: media keys, desktop applet, `playerctl` (play/pause/next/previous/seek/volume)

For your desktop to associate the icon and the MPRIS entry with the app, also install the `.desktop` file and the icon (see “Installing the binaries”).

MPRIS test: `playerctl -p io.github.bandoxyde status` · `playerctl -p io.github.bandoxyde volume 0.5`

## Interface: tabs
Seven tabs (Ctrl+1 … Ctrl+7). The detail of each one (buttons, filters, context menus) is in [`docs/TABS.md`](docs/TABS.md).
- **Player**: album info and playback queue.
- **Explorer** (no login needed): global Bandcamp search and discovery by tag, location and period.
- **Feed** (login required, read-only): the equivalent of the site's “Feed” page.
- **Collection** and **Wishlist** (login required): your purchases and your wishes, with search and filters by tag and by location.
- **Playlists**: local playlists and your account's playlists.
- **Downloads** (no login needed): the albums downloaded by the app, arranged by artist.

## Offline
- **Downloading an album as mp3**: button in the album header or “Download (mp3)” entry of the context menu (always into
  the download folder, `~/.local/share/bandoxyde/music` until it is set) or `bandoxyde download <url> [dir]`.
  If the album is **already downloaded**, a dialog first asks for confirmation (downloading again replaces its files); progress
  is shown in the same banner as batches (see below). A failed track does not prevent the others: the album is saved
  with the tracks obtained, and the message says “partly downloaded: <folder> (7 of 9 track(s), details in the terminal)”.
  If the album is saved but **cannot be recorded in the download index** (disk full, unwritable `index.json`…), it is not reported as failed: the
  message (and `bandoxyde download`) adds a warning, because such an album is not played offline nor listed in the Downloads tab until it is
  downloaded again, which repairs the index.
  The **download folder can be set in the app** (menu at the top left, “Download folder” entry) and is persistent
  (`~/.config/bandoxyde/config.json`, 0600 permissions); in the CLI: `bandoxyde download-dir [dir]` (a relative path is saved as an absolute path; the folder is created if missing and must be writable, otherwise the command fails; same check for the `[dir]` argument of `bandoxyde download`).
  Offline playback looks in this folder **and** in the factory default folder. The album is saved
  as `<folder>/<Artist>/<Album>/NN - Title.mp3` + `cover.jpg` + `album.json` (full info: date, tags,
  “About”, credits), and an index `<folder>/index.json` maps page URLs (album and each
  track) to the folder.
- **Batch download, as a background task**: *Download all the albums (mp3)* in an artist's menu (Collection, Wishlist, Explorer),
  or the ⤓ button of the Collection bar (displayed list, filters included), or the ⤓ button of the Explorer (displayed results, artists
  excluded), or the ⤓ button of a **playlist** (local or account: one download per
  album cited, only once even if several of its tracks are in it; for a track, its original album is downloaded, or the
  track's page when it names no album; an account playlist is first read from its page, one request). **Every batch first asks for confirmation** (number of albums, folder, possible duration); it is refused right away if a
  download is already in progress. The albums are downloaded **one at a time** into the download folder
  (artist menu or ⤓ button), without blocking the interface; a **banner at the top of the window** shows the progress
  (“Download 12/87: Artist – Album (track 3/9)”) and carries a **Cancel** button (effective at the end of the current track; the interrupted
  album is not written). The banner is **the same for a single album** (“Download: Artist – Album (track 3/9)”): an album and
  a batch follow the same path. Rules:
  - an album already present in the folder (download index) is **skipped**, so an interrupted batch can be restarted to
    resume where it stopped; an album is never left truncated (written to a neighboring hidden folder `.<album>.part`, put in place at the end; the leading dot guarantees it can never be another album's folder);
  - one download at a time (single album or batch): as long as a download is running, another is refused (message in the interface);
  - `bulk_pause` pause between two albums (`bandcamp/http.rs`; in addition to the usual rate limiting, see “Anti-429” in `docs/ROBUSTNESS.md`);
  - a permanently inaccessible page (removed album, 404…) is counted as “failed” but **does not interrupt** the batch; after
    `BATCH_MAX_FAILS` **consecutive failures** of another kind (network down, rate limiting), the batch stops and the message gives the last cause;
  - at the end, a message summarizes: downloaded, already present, incomplete (missing tracks), not added to the download index, failed (the detail of each failure is
    written to the terminal, `[batch] <url>: <error>` lines; if there is only one, its cause is in the message). A batch where everything
    failed says so (“failed”, not “finished”), and a batch of a single successful album shows the same message as a single album
    (title, folder, tracks obtained); the Downloads tab is updated.
  As for downloading a single album, it is Bandcamp's mp3 streams (see above) that are saved.
- **Automatic offline playback**: when you select an already downloaded URL (click in the
  collection, Explorer result, `bandoxyde <url>`, local playlist entry, Downloads tab), the tracks are played from disk
  (`Track::local_file`), without network; the cover comes from the local `cover.jpg`. In the CLI, `l` marks `[offline]`.
  Even when the queue comes from the network (online click in Collection/Explorer), **each track is first looked up on disk** at the time it is
  played (download index, by page address or by album then track title): a downloaded album stays playable if the connection drops
  or if the stream address has expired.
- **Offline cache of the logged-in account**: the Collection and Wishlist lists are in the disk cache (the account's playlists are not) and
  stay browsable if the connection drops **after the session has been checked in the same run**. At a launch without a connection the
  session cannot be checked: the Feed, Collection and Wishlist tabs then stay hidden (Explorer, Playlists and Downloads remain usable).
  After each successful sync, the app pre-downloads in the background
  the album infos and covers (up to `DEFAULT_PREFETCH_MAX` items per list, once per session). In the CLI:
  `bandoxyde offline [--max N]`.

## Bandcamp account on the command line
    bandoxyde login            # paste the “identity” cookie (hidden input); checked then saved
    bandoxyde login --force    # saves the cookie even if the check fails
    bandoxyde account          # account name + latest items of the collection and wishlist (`DEFAULT_ACCOUNT_COUNT` in `main.rs`)
    bandoxyde account --count N   # same with N items per list
    bandoxyde account --debug  # same, with an excerpt of the raw responses (for diagnostics)
    bandoxyde logout           # deletes the cookie and the account caches (lists, tags, locations, album infos, covers)
    bandoxyde --help           # reminder of all the commands
    bandoxyde --version        # show the version
    bandoxyde info <url>       # info detected on a page (diagnostics: shows field names, never private values)
    bandoxyde playlists [--count N]   # playlists of the connected account (private + public), `DEFAULT_PLAYLISTS_COUNT` by default (`main.rs`)
    bandoxyde feed [--pages N] [--raw]   # account feed: new releases and suggestions, `DEFAULT_FEED_PAGES` page by default (`main.rs`); --raw: raw response (diagnostics)
    bandoxyde playlist <url>   # play a playlist (cookie required if private; public = playable without a login)
    bandoxyde local            # list the local playlists (`local list` and `local ls` do the same)
    bandoxyde local new <name>  # create a local playlist
    bandoxyde local add <name> <url>   # add a track (/track/…) or an album (/album/…) — playlist created if missing
    bandoxyde local rm <name> <url|n>  # remove an entry
    bandoxyde local del <name>  # delete a local playlist
    bandoxyde local play <name> # play a local playlist
    bandoxyde local rename <old> <new>   # rename a local playlist
    bandoxyde local move <name> <url|n> <up|down>   # move an entry within the playlist
    bandoxyde local move-pl <name> <up|down>         # move a playlist within the list
    bandoxyde download <url> [dir]   # download an album as mp3 (offline)
    bandoxyde download-dir [dir]     # show / set the default mp3 download folder
    bandoxyde offline [--max N]          # pre-download covers + info of the collection (offline), `DEFAULT_PREFETCH_MAX` by default (`library.rs`)
    bandoxyde search <text> [a|t|b]      # global Bandcamp search (a=albums, t=tracks, b=artists)
    bandoxyde location <url>             # location read from the artist's page + markup excerpts (diagnostics of the “Location” filter)
    bandoxyde artist <artist-url> [name] # albums and tracks of an artist (grid of their Bandcamp page)
    bandoxyde discover [genre] [--sort new|top] [--tag x] [--loc text] [--days N] [--page N]
                                        # Bandcamp discover (discover_web, fallback to the old API); --loc and --days filter client-side
    bandoxyde discover <genre> --raw     # raw JSON response of discover_web (to check the API format); --page N applies
    bandoxyde discover <genre> --legacy  # forces the old discover/2/get API

The cookie is stored in the system keyring (Secret Service: GNOME Keyring, KWallet, KeePassXC…).
Without an active keyring, it falls back to `~/.config/bandoxyde/identity` (0600 permissions); if it exists, this file is read before the keyring, because a successful write to
the keyring deletes it: it is therefore always the most recent. The cookie is never displayed or logged.
Additional dependency: libdbus (package `dbus` on Arch, already present).

**Cookie identification only** (in the CLI `bandoxyde login`, or “Log in” in the GTK dialog
box): copy the “identity” cookie from your browser session (only its value: a value that contains a space, a `;`, a comma or a non-ASCII character is refused before anything is sent, with a message that quotes none of it). Bandcamp blocks form
login outside a browser (reCAPTCHA Enterprise on `/login_cb`: the required token can only be produced
by a real browser), so the app does not offer it. The GTK login dialog guides you in three steps (button
“Open bandcamp.com”, where to find the cookie, hidden field) and checks the cookie **without closing**: waiting indicator during
the check, and on refusal the error is shown in the dialog, input kept. The
“Ephemeral session” option opens an **ephemeral session**: the cookie stays in memory, nothing is written
to disk, and logout is implicit when the app closes.

## Playback order (`src/sequence.rs`)
- **“Bag” shuffle**: each track is played once per cycle, in a randomly drawn order (no repetition until the cycle
  is over). Without repeat, playback stops at the end of the cycle; with “repeat the whole queue”, a new cycle starts, without
  immediately replaying the track that just ended. “Previous” goes back to the track played just before (history).
- **Repeat the track** replays the current track, including with gapless playback enabled.
- This logic is pure (no audio) and thoroughly tested: `cargo test sequence`.

## Audio diagnostics
`BANDOXYDE_DEBUG=1 ./target/release/bandoxyde-gtk` prints on stderr the frequency of each track and that of the output.
During playback, `pw-top` (PipeWire) shows the frequency actually used by the stream.

## Performance and robustness
Pacing of requests to Bandcamp (anti-429), playback with no network or disk access in the audio thread, capped caches, atomic writes in 0600
and remote addresses over https only: the detail is in [`docs/ROBUSTNESS.md`](docs/ROBUSTNESS.md).

## Architecture
The map of the modules (core, terminal client, GTK interface) is in [`ARCHITECTURE.md`](ARCHITECTURE.md).

## Development
    cargo fmt --check                            # style (rustfmt.toml)
    cargo clippy --all-targets -- -D warnings    # no warning tolerated
    cargo test                                   # tests without network
    cargo test -- --ignored                      # `network_*` tests: they really query Bandcamp
    xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh   # interface smoke test (virtual screen)

`CLAUDE.md`: instructions for code agents (verification commands, conventions); detail in `docs/`: `INTERFACE-GTK.md` (interface pitfalls),
`RECIPES.md` (frequent additions step by step), `ENVIRONMENT.md` (building without `rustup`, smoke test), `TABS.md` (tab details),
`ROBUSTNESS.md` (performance and safeguards). `make check` runs all the verifications
(`make help`) and `bash scripts/check-docs.sh` checks, without compiling, that the docs and the code agree.
`ARCHITECTURE.md`: module map. `THREADS.md`: threads and locks (who owns what, which locks must never be nested).

Do not edit `Cargo.lock` by hand: it is in format 4 and pins the dependency versions with which the project is tested.

## License

Bandoxyde is released under the [0BSD](LICENSE) license (BSD Zero Clause): free use, copying, modification and redistribution, for any purpose,
without any condition (not even the copyright notice). The dependencies keep their own licenses.
