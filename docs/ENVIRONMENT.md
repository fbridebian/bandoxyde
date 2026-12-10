# Development environment without `rustup` (agents, containers, CI)

Read this before running `cargo` in a blank environment. The verification instructions themselves are in `CLAUDE.md`.

## Rust too old in the repositories
`Cargo.toml` requires `rust-version` (see that file). On Ubuntu 24.04, the default `rustc` is too old and `rustup` is not always
reachable (restricted network). The repositories offer versioned Rust packages: install the one that matches `rust-version`, **with rustfmt and
clippy**, otherwise `cargo fmt` answers “no such command”:

    sudo apt install rustc-1.89 cargo-1.89 rustfmt-1.89 rust-1.89-clippy      # 1.89 = rust-version of Cargo.toml
    sudo apt install build-essential pkg-config libasound2-dev libgtk-4-dev libadwaita-1-dev libdbus-1-dev

The binaries in `/usr/bin` carry the version suffix (`cargo-1.89`, `rustc-1.89`). The `/usr/lib/rust-1.89/bin` folder contains the usual
names (`cargo`, `rustc`, `rustfmt`, `cargo-fmt`, `cargo-clippy`): put it first in the `PATH` so that `cargo fmt` and `cargo clippy`
work, without aliases:

    export PATH=/usr/lib/rust-1.89/bin:$PATH
    cargo --version        # must show the rust-version, or newer

If `/usr/lib/rust-X.Y/bin` has no `cargo`, create a folder with links `cargo → /usr/bin/cargo-X.Y` and `rustc → /usr/bin/rustc-X.Y`
and place it before it in the `PATH`.

## Build time
The first build downloads and compiles all the dependencies (network access to crates.io): expect several minutes. Later builds
are incremental. Use `--locked` (the `Cargo.lock` is provided and is not edited by hand). If your environment cuts off long
commands, start the build detached and read the log:

    setsid nohup cargo build --locked > /tmp/build.log 2>&1 < /dev/null &
    tail -f /tmp/build.log

(in one trial, a plain `nohup … &` did not survive the end of the command that launched it; `setsid` and redirecting the input avoid that.)

What does **not** require compiling: `cargo fmt --check` and `bash scripts/check-docs.sh` (doc ↔ code consistency). Run them first.

## Smoke test and interface measurements
`scripts/smoke-gui.sh` needs a virtual screen and a session D-Bus bus:

    sudo apt install xvfb xdotool dbus-x11 x11-utils      # x11-utils: `xprop`
    cargo build && xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh

- In a bare environment, GTK prints “Unable to acquire the address of the accessibility bus”: harmless (`GTK_A11Y=none` silences
  it). The other warnings (`Adwaita-WARNING`, `Gtk-CRITICAL`…) are real problems to fix.
- Minimum size requested by the window: `xprop -id <window> WM_NORMAL_HINTS` (“program specified minimum size” line), to compare with
  `MIN_WINDOW_WIDTH` / `MIN_WINDOW_HEIGHT` (`ui/mod.rs`). Real minimum width of a part of the interface: `widget.measure(gtk::Orientation::Horizontal, -1)`
  in a temporary probe (to remove afterwards).
- Without a window manager (the case of `xvfb-run`), the window draws its own buttons: the header looks wider than under GNOME.
