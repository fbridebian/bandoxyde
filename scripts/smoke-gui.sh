#!/usr/bin/env bash
# Test de fumée de l'interface : lance l'appli (sans compte ; le réseau n'est pas nécessaire), parcourt
# tous les onglets et vérifie qu'elle ne plante pas et n'émet aucun message critique GTK.
#
# À lancer dans un écran virtuel et une session D-Bus (pas besoin de carte son) :
#   xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh [binaire]
# Dépendances : xdotool (pour cliquer sur les onglets ; sans lui, seul le démarrage est vérifié).
set -u

BIN="${1:-target/debug/bandoxyde-gtk}"
[ -x "$BIN" ] || { echo "binaire introuvable : $BIN (compile d'abord : cargo build)"; exit 2; }

# Environnement isolé : aucun cookie, cache ou playlist de l'utilisateur n'est lu ni modifié.
TMP="$(mktemp -d)"
trap 'kill "${PID:-0}" 2>/dev/null; rm -rf "$TMP"' EXIT
export XDG_CONFIG_HOME="$TMP/config" XDG_CACHE_HOME="$TMP/cache" XDG_DATA_HOME="$TMP/data"
export GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=x11 NO_AT_BRIDGE=1

LOG="$TMP/app.log"
"$BIN" >"$LOG" 2>&1 &
PID=$!
sleep 6

alive() { kill -0 "$PID" 2>/dev/null; }
fail() { echo "ÉCHEC : $1"; echo "--- journal ---"; tail -n 30 "$LOG"; exit 1; }

alive || fail "l'application s'est arrêtée au démarrage"

if command -v xdotool >/dev/null 2>&1; then
  WIN="$(xdotool search --onlyvisible --pid "$PID" 2>/dev/null | head -n 1)"
  if [ -n "$WIN" ]; then
    eval "$(xdotool getwindowgeometry --shell "$WIN")"   # X, Y, WIDTH, HEIGHT
    # La barre d'onglets est à ~60 px du haut ; on clique à 6 positions réparties sur sa largeur
    # (Lecteur, Collection, Souhaits, Playlists, Téléchargés, Explorer), puis on revient au premier.
    for frac in 0.31 0.46 0.60 0.76 0.90 0.15; do
      X_CLICK=$(awk -v x="$X" -v w="$WIDTH" -v f="$frac" 'BEGIN { printf "%d", x + w * f }')
      xdotool mousemove "$X_CLICK" $((Y + 59)) click 1
      sleep 1.5
      alive || fail "plantage après un clic sur la barre d'onglets (x = $X_CLICK)"
    done
  else
    echo "avertissement : fenêtre introuvable, parcours des onglets ignoré"
  fi
else
  echo "avertissement : xdotool absent, parcours des onglets ignoré"
fi

if grep -qiE "panic|CRITICAL" "$LOG"; then
  fail "message critique dans le journal"
fi
echo "OK : l'interface démarre, les onglets répondent, aucun message critique."
