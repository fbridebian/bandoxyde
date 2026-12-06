#!/usr/bin/env bash
# Test de fumée de l'interface : lance l'appli (sans compte ; le réseau n'est pas nécessaire), parcourt
# les onglets visibles par leurs raccourcis (Ctrl+1 … Ctrl+7) et vérifie qu'elle ne plante pas et n'émet aucun message critique GTK.
#
# À lancer dans un écran virtuel et une session D-Bus (pas besoin de carte son) :
#   xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh [binaire]
# Dépendances : xdotool (pour envoyer les raccourcis ; sans lui, seul le démarrage est vérifié).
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
    # Ctrl+1 … Ctrl+7 : touches physiques de la rangée des chiffres, que `wire_shortcuts` (wiring/shortcuts.rs) traduit en onglet d'après
    # l'ordre de la pile (Lecteur, Explorer, Flux, Collection, Souhaits, Playlists, Téléchargés). Rien ne dépend de la géométrie de la fenêtre.
    # Sans compte (le cas de ce script), Flux, Collection et Souhaits sont masqués : Ctrl+3 à Ctrl+5 restent sans effet, ce qui fait partie
    # de ce qu'on vérifie (aucun plantage). Les quatre onglets visibles sont Lecteur (Ctrl+1), Explorer (Ctrl+2), Playlists (Ctrl+6) et
    # Téléchargés (Ctrl+7) ; on revient ensuite au premier.
    # Sans gestionnaire de fenêtres (cas d'`xvfb-run`), c'est le focus qui désigne la fenêtre qui reçoit les touches.
    xdotool windowfocus "$WIN" 2>/dev/null
    for n in 1 2 3 4 5 6 7 1; do
      xdotool key --clearmodifiers "ctrl+$n"
      sleep 1.5
      alive || fail "plantage après Ctrl+$n"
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
