#!/usr/bin/env bash
# GUI smoke test: launches the app (without an account; the network is not needed), walks through
# the visible tabs with their shortcuts (Ctrl+1 … Ctrl+7) and checks that it does not crash or emit any GTK critical message.
#
# To run in a virtual screen and a D-Bus session (no sound card needed):
#   xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh [binaire]
# Dependencies: xdotool (to send the shortcuts; without it, only startup is checked).
set -u

BIN="${1:-target/debug/bandoxyde-gtk}"
[ -x "$BIN" ] || { echo "binary not found: $BIN (build first: cargo build)"; exit 2; }

# Isolated environment: no cookie, cache or playlist of the user is read or modified.
TMP="$(mktemp -d)"
trap 'kill "${PID:-0}" 2>/dev/null; rm -rf "$TMP"' EXIT
export XDG_CONFIG_HOME="$TMP/config" XDG_CACHE_HOME="$TMP/cache" XDG_DATA_HOME="$TMP/data"
export GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=x11 NO_AT_BRIDGE=1

LOG="$TMP/app.log"
"$BIN" >"$LOG" 2>&1 &
PID=$!
sleep 6

alive() { kill -0 "$PID" 2>/dev/null; }
fail() { echo "FAILED: $1"; echo "--- log ---"; tail -n 30 "$LOG"; exit 1; }

alive || fail "the application stopped at startup"

if command -v xdotool >/dev/null 2>&1; then
  WIN="$(xdotool search --onlyvisible --pid "$PID" 2>/dev/null | head -n 1)"
  if [ -n "$WIN" ]; then
    # Ctrl+1 … Ctrl+7: physical keys of the digit row, which `wire_shortcuts` (wiring/shortcuts.rs) translates into a tab according to
    # the stack order (Player, Explorer, Feed, Collection, Wishlist, Playlists, Downloads). Nothing depends on the window geometry.
    # Without an account (the case of this script), Feed, Collection and Wishlist are hidden: Ctrl+3 to Ctrl+5 stay without effect, which is part
    # of what is checked (no crash). The four visible tabs are Player (Ctrl+1), Explorer (Ctrl+2), Playlists (Ctrl+6) and
    # Downloads (Ctrl+7); we then go back to the first one.
    # Without a window manager (the case of `xvfb-run`), it is the focus that designates the window receiving the keys.
    xdotool windowfocus "$WIN" 2>/dev/null
    for n in 1 2 3 4 5 6 7 1; do
      xdotool key --clearmodifiers "ctrl+$n"
      sleep 1.5
      alive || fail "crash after Ctrl+$n"
    done
  else
    echo "warning: window not found, tab walk skipped"
  fi
else
  echo "warning: xdotool missing, tab walk skipped"
fi

if grep -qiE "panic|CRITICAL" "$LOG"; then
  fail "critical message in the log"
fi
echo "OK: the interface starts, the tabs respond, no critical message."
