# Environnement de développement sans `rustup` (agents, conteneurs, CI)

À lire avant de lancer `cargo` dans un environnement vierge. Les consignes de vérification elles-mêmes sont dans `CLAUDE.md`.

## Rust trop ancien dans les dépôts
`Cargo.toml` exige `rust-version` (voir ce fichier). Sur Ubuntu 24.04, le `rustc` par défaut est trop ancien et `rustup` n'est pas toujours
joignable (réseau restreint). Les dépôts proposent des Rust versionnés : installe celui qui correspond à `rust-version`, **avec rustfmt et
clippy**, sinon `cargo fmt` répond « no such command » :

    sudo apt install rustc-1.89 cargo-1.89 rustfmt-1.89 rust-1.89-clippy      # 1.89 = rust-version de Cargo.toml
    sudo apt install build-essential pkg-config libasound2-dev libgtk-4-dev libadwaita-1-dev libdbus-1-dev

Les binaires de `/usr/bin` portent le suffixe de version (`cargo-1.89`, `rustc-1.89`). Le dossier `/usr/lib/rust-1.89/bin` contient les noms
habituels (`cargo`, `rustc`, `rustfmt`, `cargo-fmt`, `cargo-clippy`) : mets-le en tête du `PATH` pour que `cargo fmt` et `cargo clippy`
fonctionnent, sans alias :

    export PATH=/usr/lib/rust-1.89/bin:$PATH
    cargo --version        # doit afficher la version de rust-version, ou plus

Si `/usr/lib/rust-X.Y/bin` n'a pas `cargo`, crée un dossier avec des liens `cargo → /usr/bin/cargo-X.Y` et `rustc → /usr/bin/rustc-X.Y`
placé avant lui dans le `PATH`.

## Durée de compilation
La première compilation télécharge et compile toutes les dépendances (réseau vers crates.io) : compte plusieurs minutes. Les compilations
suivantes sont incrémentales. Utilise `--locked` (le `Cargo.lock` est fourni et ne se modifie pas à la main). Si ton environnement coupe les
commandes longues, lance la compilation détachée et lis le journal :

    setsid nohup cargo build --locked > /tmp/build.log 2>&1 < /dev/null &
    tail -f /tmp/build.log

(dans un essai, un simple `nohup … &` n'a pas survécu à la fin de la commande qui l'avait lancé ; `setsid` et la redirection de l'entrée l'évitent.)

Ce qui ne demande **pas** de compiler : `cargo fmt --check` et `bash scripts/check-docs.sh` (cohérence doc ↔ code). Fais-les en premier.

## Test de fumée et mesures de l'interface
`scripts/smoke-gui.sh` a besoin d'un écran virtuel et d'un bus D-Bus de session :

    sudo apt install xvfb xdotool dbus-x11 x11-utils      # x11-utils : `xprop`
    cargo build && xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh

- Dans un environnement nu, GTK écrit « Unable to acquire the address of the accessibility bus » : inoffensif (`GTK_A11Y=none` le
  supprime). Les autres avertissements (`Adwaita-WARNING`, `Gtk-CRITICAL`…) sont de vrais problèmes à corriger.
- Taille minimale demandée par la fenêtre : `xprop -id <fenêtre> WM_NORMAL_HINTS` (ligne « program specified minimum size »), à comparer à
  `MIN_WINDOW_WIDTH` / `MIN_WINDOW_HEIGHT` (`ui/mod.rs`). Largeur minimale réelle d'une partie de l'interface : `widget.measure(gtk::Orientation::Horizontal, -1)`
  dans une sonde temporaire (à retirer ensuite).
- Sans gestionnaire de fenêtres (cas d'`xvfb-run`), la fenêtre dessine elle-même ses boutons : l'en-tête y paraît plus large que sous GNOME.
