# bcplayer — lecteur Bandcamp léger (CLI + GTK4)

Étape 1 : analyse d'une page Bandcamp + lecture en streaming (mp3 128k) avec file d'attente.

## Dépendances système
- Rust (cargo) — idéalement via rustup
- Debian/Ubuntu : `sudo apt install libasound2-dev pkg-config`
- Arch : `sudo pacman -S --needed rust alsa-lib pkgconf base-devel gtk4 libadwaita`
- Fedora : `sudo dnf install alsa-lib-devel gtk4-devel libadwaita-devel`
- Interface GTK : GTK ≥ 4.12 et libadwaita ≥ 1.4 requis
- Fonctionnalités cargo : « audio » (alsa) et « ui » (GTK), activées par défaut ;
  `--no-default-features` ne compile que la bibliothèque (pratique pour `cargo test` sans alsa ni GTK)

## Build et usage
    cargo build --release
    ./target/release/bcplayer-gtk                      # interface graphique
    ./target/release/bcplayer https://artiste.bandcamp.com/album/nom   # version terminal

Commandes (tape puis Entrée) : `p` pause · `n` suivant · `b` précédent · `+`/`-` volume · `l` liste · `3` aller à la piste 3 · `q` quitter

## Fonctions de l'interface
- Barre de progression cliquable/glissable (déplacement dans le morceau), temps écoulé / total
- Volume : curseur + bouton muet (icône dynamique)
- MPRIS : touches multimédia, applet du bureau, `playerctl` (play/pause/next/previous/seek/volume)

Pour que ton bureau associe l'icône et l'entrée MPRIS à l'appli, installe le fichier .desktop :

    install -Dm644 data/io.github.bcplayer.desktop ~/.local/share/applications/io.github.bcplayer.desktop
    install -Dm755 target/release/bcplayer-gtk ~/.local/bin/bcplayer-gtk

Test MPRIS : `playerctl -p io.github.bcplayer status` · `playerctl -p io.github.bcplayer volume 0.5`

## Interface : onglets
- **Lecteur** : infos de l'album (pochette, titre, artiste, date de sortie, nombre de pistes et durée, tags, lien vers la page
  Bandcamp, bloc « À propos » repliable avec les crédits) puis file d'attente ; URL à coller en haut.
  Tout est facultatif : un champ absent de la page est simplement omis. La pochette est aussi affichée dans la barre du bas
  et transmise à MPRIS (applet du bureau).
- **Collection** et **Souhaits** : visibles une fois connecté (bouton avatar en haut à gauche, ou « Se connecter » dans l'onglet).
  - Les listes sont gardées sur disque (`~/.cache/bcplayer/library/`, droits 0600) : affichage instantané au lancement,
    puis seules les nouveautés sont récupérées (pages de 100, repli automatique à 20 si Bandcamp refuse).
  - Resynchronisation complète automatique après 7 jours (collection) ou 1 jour (souhaits, qui perdent des éléments
    quand on achète), ou à la demande avec le bouton ↻.
  - Recherche sur **toute** la liste, sans tenir compte des accents ni de la casse, mots dans n'importe quel ordre.
  - Liste virtualisée : seules les lignes visibles sont construites ; les pochettes ne se téléchargent que pour elles
    (cache disque `~/.cache/bcplayer/covers`, 150 en mémoire au maximum).
  - Un clic charge l'album dans le lecteur.
  - La déconnexion supprime aussi les listes en cache.
- Le cookie n'est envoyé qu'aux domaines bandcamp.com (jamais aux domaines personnels d'artistes, redirections comprises).
  Pour les pages d'album, la meilleure qualité de flux proposée est retenue (`BCPLAYER_DEBUG=1` l'affiche).

## Playlists
Onglet **Playlists** : deux sections.

**Playlists locales** : listes d'albums ou de morceaux, conservées sur disque
(`~/.config/bcplayer/playlists.json`, droits 0600) et indépendantes de la connexion.
- Création et suppression via le bouton « Nouvelle playlist » et la corbeille du détail.
- Ajout : bouton **+** sur une ligne de la **Collection** ou des **Souhaits** (album ou morceau
  entier), ou sur chaque piste de la file d'attente du **Lecteur** (morceau précis).
- Un élément qui y est déjà (même page et même piste) n'est pas ajouté une seconde fois.
- Lecture : « Tout lire » enchaîne tous les éléments ; un clic sur un élément ne joue que lui.
  Les pages Bandcamp sont retéléchargées au moment de jouer pour obtenir des flux valides
  (les URL de flux expirent) : une connexion n'est requise que pour lancer la lecture.
- Les éléments introuvables ou sans piste écoutable sont signalés puis ignorés.

**Playlists du compte Bandcamp** (celles créées sur bandcamp.com, y compris privées) :
- Bouton de rechargement de l'onglet (ou « Charger mes playlists Bandcamp ») : connexion requise.
- Un clic sur une playlist la joue : la page est retéléchargée, puis chaque piste est
  retrouvée sur sa page d'album pour obtenir un flux valide.
- Gérées sur bandcamp.com : l'appli ne les modifie pas.

En ligne de commande :
    bcplayer playlists            # lister les playlists (locales et compte Bandcamp)
    bcplayer playlist <nom>       # lire une playlist (reconnaissance insensible à la casse)

## Compte Bandcamp en ligne de commande
    bcplayer login            # colle le cookie « identity » (saisie masquée) ; vérifié puis enregistré
    bcplayer account          # nom du compte + 10 derniers éléments de la collection et des souhaits
    bcplayer account --debug  # idem, avec un extrait des réponses brutes (pour diagnostic)
    bcplayer logout           # supprime le cookie
    bcplayer info <url>       # infos détectées sur une page (diagnostic : affiche les noms de champs, jamais les valeurs privées)

Le cookie est stocké dans le trousseau du système (Secret Service : GNOME Keyring, KWallet, KeePassXC…).
Sans trousseau actif, repli sur `~/.config/bcplayer/identity` (droits 0600). Il n'est jamais affiché ni journalisé.
Dépendance supplémentaire : libdbus (paquet `dbus` sur Arch, déjà présent).

## Diagnostic audio
`BCPLAYER_DEBUG=1 ./target/release/bcplayer-gtk` affiche sur stderr la fréquence de chaque piste et celle de la sortie.
Pendant la lecture, `pw-top` (PipeWire) montre la fréquence réellement utilisée par le flux.

## Architecture
- `src/bandcamp.rs` : téléchargement + extraction de `data-tralbum` et des playlists du compte (testé : `cargo test`)
- `src/player.rs`  : lecteur + file d'attente (rodio/symphonia), indépendant de l'interface
- `src/playlists.rs` : playlists locales (stockage, édition, résolution en pistes) et résolution des playlists Bandcamp (testé)
- `src/main.rs`    : CLI minimale
- `src/bin/bcplayer-gtk.rs` : interface GTK4/libadwaita (thread audio + canaux Cmd/Event)

## Suite prévue
4. Cache hors-ligne connectée (cookie de session), cache hors-ligne

Note : le Cargo.lock fige quelques dépendances pour compiler avec Cargo 1.75 ; avec un Rust récent, tu peux le supprimer.
