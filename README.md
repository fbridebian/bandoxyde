# Bandoxyde — lecteur Bandcamp léger (CLI + GTK4)

Bandoxyde est un lecteur Bandcamp léger et natif pour Linux (GTK4/libadwaita, sans Electron) : lecture, collection, souhaits, playlists,
exploration, mode hors ligne et MPRIS. Une interface graphique (`bandoxyde-gtk`) et un petit client terminal (`bandoxyde`).

## Installation

Bandoxyde se compile depuis les sources avec Rust. Il faut : **Rust ≥ 1.89** (`rust-version` de `Cargo.toml` ; le `Cargo.lock` fourni est au format 4),
les en-têtes de développement de **ALSA**, **GTK ≥ 4.12**, **libadwaita ≥ 1.4** et **libdbus**, ainsi que `pkg-config` et un compilateur C.
Sans l'interface graphique (client terminal seul) : `cargo build --release --no-default-features`, seuls ALSA et libdbus sont alors nécessaires.

Le principe est le même partout : (1) installer les paquets, (2) vérifier `rustc --version` (≥ 1.89), (3) compiler, (4) copier les binaires
et le fichier `.desktop` (voir « Installer les binaires » plus bas).

### Ubuntu 24.04 LTS
GTK 4.14 et libadwaita 1.5 sont suffisants, mais le Rust des dépôts (1.75) est trop ancien : installe Rust avec **rustup**.

    sudo apt update
    sudo apt install build-essential pkg-config curl git libasound2-dev libgtk-4-dev libadwaita-1-dev libdbus-1-dev
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh     # accepter l'installation par défaut
    . "$HOME/.cargo/env"
    rustc --version                                                   # doit afficher 1.89 ou plus
    cargo build --release

### Ubuntu 26.04 LTS
Le `rustc`/`cargo` des dépôts (1.93) convient, ainsi que GTK 4 et libadwaita 1.9 : pas besoin de rustup.

    sudo apt update
    sudo apt install build-essential pkg-config git rustc cargo libasound2-dev libgtk-4-dev libadwaita-1-dev libdbus-1-dev
    rustc --version                                                   # doit afficher 1.89 ou plus
    cargo build --release

### Fedora 44
    sudo dnf install gcc pkgconf-pkg-config git rust cargo alsa-lib-devel gtk4-devel libadwaita-devel dbus-devel
    rustc --version                                                   # doit afficher 1.89 ou plus (sinon : rustup, comme sur Ubuntu 24.04)
    cargo build --release

### Arch Linux
    sudo pacman -S --needed base-devel git rust alsa-lib gtk4 libadwaita dbus pkgconf
    cargo build --release

(Sur Arch, les en-têtes sont fournis par les paquets eux-mêmes ; `rust` est toujours récent. Si tu préfères rustup, installe `rustup` à la place de `rust`
puis `rustup default stable`.)

### Installer les binaires
La compilation produit `target/release/bandoxyde-gtk` (interface graphique) et `target/release/bandoxyde` (client terminal).
Installation **pour ton utilisateur** (sans `sudo`) :

    install -Dm755 target/release/bandoxyde-gtk ~/.local/bin/bandoxyde-gtk
    install -Dm755 target/release/bandoxyde     ~/.local/bin/bandoxyde
    install -Dm644 data/io.github.bandoxyde.desktop ~/.local/share/applications/io.github.bandoxyde.desktop
    install -Dm644 data/io.github.bandoxyde.svg     ~/.local/share/icons/hicolor/scalable/apps/io.github.bandoxyde.svg
    update-desktop-database ~/.local/share/applications 2>/dev/null || true
    gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor 2>/dev/null || true

Ou **pour tous les utilisateurs** :

    sudo install -Dm755 target/release/bandoxyde-gtk /usr/local/bin/bandoxyde-gtk
    sudo install -Dm755 target/release/bandoxyde     /usr/local/bin/bandoxyde
    sudo install -Dm644 data/io.github.bandoxyde.desktop /usr/local/share/applications/io.github.bandoxyde.desktop
    sudo install -Dm644 data/io.github.bandoxyde.svg     /usr/local/share/icons/hicolor/scalable/apps/io.github.bandoxyde.svg
    sudo update-desktop-database /usr/local/share/applications 2>/dev/null || true
    sudo gtk-update-icon-cache -f -t /usr/local/share/icons/hicolor 2>/dev/null || true

Remarques :
- Le `.desktop` lance `bandoxyde-gtk` **par son nom** : le binaire doit donc être dans le `PATH`. `~/.local/bin` y est ajouté automatiquement
  à l'ouverture de session sur Ubuntu et Fedora (s'il existe déjà à ce moment : reconnecte-toi après l'avoir créé) ; sur Arch, ajoute
  `export PATH="$HOME/.local/bin:$PATH"` à `~/.profile` (ou au fichier de ton shell) puis reconnecte-toi.
- Le fichier `.desktop` et l'icône servent aussi à associer la fenêtre et l'entrée MPRIS à l'appli (voir plus bas).
- **Pas de son ?** Bandoxyde sort par ALSA ; sur un bureau PipeWire il faut le pont ALSA : `sudo apt install pipewire-audio` (Ubuntu),
  `sudo dnf install pipewire-alsa` (Fedora), `sudo pacman -S pipewire-alsa` (Arch) — déjà présent dans la plupart des installations de bureau.
- **Cookie Bandcamp** : il est gardé dans le trousseau du système (GNOME Keyring, KWallet, KeePassXC…) ; sans trousseau actif, il retombe sur un fichier 0600
  (voir « Compte Bandcamp » ; l'interface comme `bandoxyde login` le signalent au moment de la connexion).
- **Mise à jour** : `git pull` (ou nouvelle archive), `cargo build --release`, puis refaire les `install`. **Désinstallation** : supprimer ces fichiers ;
  les données restent dans `~/.config/bandoxyde`, `~/.cache/bandoxyde` et `~/.local/share/bandoxyde` (musique téléchargée comprise).
- **Venant de `bcplayer`** (ancien nom du projet) : les dossiers de données ont changé de nom. Pour les garder :
  `mv ~/.config/bcplayer ~/.config/bandoxyde; mv ~/.cache/bcplayer ~/.cache/bandoxyde; mv ~/.local/share/bcplayer ~/.local/share/bandoxyde`
  (dans la musique téléchargée, `index.json` contient des chemins absolus : retélécharge ou corrige-les si tu déplaces le dossier). Le cookie du
  trousseau était enregistré sous le service « bcplayer » : refais un `bandoxyde login`.

## Utilisation
    bandoxyde-gtk                                        # interface graphique (ou target/release/bandoxyde-gtk avant installation)
    bandoxyde https://artiste.bandcamp.com/album/nom     # version terminal

Commandes du client terminal (tape puis Entrée) : `p` pause · `n` suivant · `b` précédent · `s` aléatoire · `r` répéter · `+`/`-` volume · `l` liste · `3` aller à la piste 3 · `q` quitter

## Fonctions de l'interface
- Barre de progression cliquable/glissable (déplacement dans le morceau), temps écoulé / total
- Volume : curseur + bouton muet (icône dynamique)
- **Aléatoire (shuffle)** et **répétition** (off / toute la file / morceau) : boutons bascule dans la barre
  de lecture, raccourcis **Ctrl+S** / **Ctrl+R**, et propriétés MPRIS `Shuffle` / `LoopStatus`
  (`playerctl -p io.github.bandoxyde shuffle on`, `loop Playlist|Track|None`). En CLI : touches `s` et `r`.
- **Raccourcis clavier** (fenêtre principale) :
  | Touche | Action |
  |---|---|
  | **Espace** | lecture / pause (sans effet dans un champ de texte, où il écrit un espace ; sur un bouton, il l'active) |
  | **Ctrl+F** | place le curseur dans la recherche de l'onglet affiché (file, Collection, Souhaits, Playlists, Téléchargés ; Explorer : le champ de l'en-tête) |
  | **Échap** | vide la recherche et les filtres Tag / Lieu de l'onglet affiché ; sans rien à vider, garde son rôle habituel (fermer un popover, une boîte de dialogue) |
  | **Ctrl+1 … Ctrl+7** | Lecteur, Explorer, Flux, Collection, Souhaits, Playlists, Téléchargés (touches physiques de la rangée des chiffres : fonctionne en AZERTY sans Maj) |
  | **Ctrl+S** / **Ctrl+R** | aléatoire / répétition |
- **Onglet de départ** : Collection quand la session Bandcamp est valide, Explorer sinon (le Lecteur est vide au lancement). Le choix se fait
  au résultat de la vérification de session, et seulement si tu n'as pas déjà changé d'onglet (ou lancé un album) entre-temps.
- **Onglets réservés au compte** : Flux, Collection et Souhaits n'apparaissent dans le sélecteur que lorsque la session Bandcamp est valide ;
  sans connexion (et au lancement, avant la fin de la vérification), ils sont masqués et Ctrl+3 à Ctrl+5 sont sans effet. Si tu te déconnectes
  depuis l'un d'eux, l'appli passe sur Explorer.
- **Lancer un album** (depuis n'importe quel onglet) ne change pas d'onglet : la barre du bas montre ce qui joue, et un clic sur son titre
  ouvre le Lecteur.
- **Chargement** : pendant qu'un album, un artiste ou une playlist se charge (depuis une ligne ou le menu), une fine barre animée
  parcourt le haut du contenu et le curseur devient « occupé » ; rien d'autre ne bouge.
- **Onglets** : icône + nom ; quand la fenêtre est étroite (sous `ICONS_ONLY_BELOW`, dans `tabs.rs`), seules les icônes restent et le nom passe en infobulle.
  La fenêtre ne peut pas être réduite sous `MIN_WINDOW_WIDTH` × `MIN_WINDOW_HEIGHT` (`ui/mod.rs`) : en deçà, l'en-tête et la barre de lecture seraient coupés.
- **Menu principal** (en haut à gauche) : compte (avec « Connecté en tant que … » une fois connecté), dossier de téléchargement,
  fenêtre **Raccourcis clavier** et **À propos**.
- MPRIS : touches multimédia, applet du bureau, `playerctl` (play/pause/next/previous/seek/volume)

Pour que ton bureau associe l'icône et l'entrée MPRIS à l'appli, installe aussi le fichier `.desktop` et l'icône (voir « Installer les binaires »).

Test MPRIS : `playerctl -p io.github.bandoxyde status` · `playerctl -p io.github.bandoxyde volume 0.5`

## Interface : onglets
Sept onglets (Ctrl+1 … Ctrl+7). Le détail de chacun (boutons, filtres, menus contextuels) est dans [`docs/ONGLETS.md`](docs/ONGLETS.md).
- **Lecteur** : infos de l'album et file d'attente de lecture.
- **Explorer** (sans connexion) : recherche globale Bandcamp et découverte par tag, lieu et période.
- **Flux** (connexion requise, lecture seule) : l'équivalent de la page « Flux » du site.
- **Collection** et **Souhaits** (connexion requise) : tes achats et tes souhaits, avec recherche et filtres par tag et par lieu.
- **Playlists** : playlists locales et playlists de ton compte.
- **Téléchargés** (sans connexion) : les albums téléchargés par l'appli, rangés par artiste.

## Hors ligne
- **Téléchargement d'un album en mp3** : bouton dans l'en-tête de l'album ou entrée « Télécharger (mp3) » du menu contextuel (toujours dans
  le dossier de téléchargement, `~/.local/share/bandoxyde/music` tant qu'il n'est pas réglé) ou `bandoxyde download <url> [dossier]`.
  Si l'album est **déjà téléchargé**, une boîte demande d'abord de confirmer (le retéléchargement remplace ses fichiers) ; l'avancement
  s'affiche dans le même bandeau que les lots (voir ci-dessous). Une piste en échec n'empêche pas les autres : l'album est enregistré
  avec les pistes obtenues, le message dit « téléchargé en partie : <dossier> (7 piste(s) sur 9, détails dans le terminal) ».
  Le **dossier de téléchargement est réglable dans l'appli** (menu en haut à gauche, entrée « Dossier de téléchargement ») et persistant
  (`~/.config/bandoxyde/config.json`, droits 0600) ; en CLI : `bandoxyde download-dir [dossier]` (un chemin relatif est enregistré en chemin absolu ; le dossier est créé s'il manque et doit être accessible en écriture, sans quoi la commande échoue ; même vérification pour l'argument `[dossier]` de `bandoxyde download`).
  La lecture hors ligne consulte ce dossier **et** le dossier par défaut d'usine. L'album est enregistré
  sous `<dossier>/<Artiste>/<Album>/NN - Titre.mp3` + `cover.jpg` + `album.json` (infos complètes : date, tags,
  « À propos », crédits), et un index `<dossier>/index.json` associe les URL de page (album et chaque
  morceau) au dossier.
- **Téléchargement en lot, en tâche de fond** : *Télécharger tous les albums (mp3)* dans le menu d'un artiste (Collection, Souhaits, Explorer),
  ou le bouton ⤓ de la barre de la Collection (liste affichée, filtres compris), ou le bouton ⤓ de l'Explorer (résultats affichés, hors
  artistes), ou le bouton ⤓ d'une **playlist** (locale ou du compte : un album par
  album cité, une seule fois même si plusieurs de ses morceaux y figurent ; pour un morceau, c'est son album d'origine qui est téléchargé, ou la
  page du morceau quand elle n'indique pas d'album ; une playlist du compte est d'abord lue sur sa page, une requête). **Tout lot demande d'abord une confirmation** (nombre d'albums, dossier, durée possible) ; elle est refusée tout de suite si un
  téléchargement est déjà en cours. Les albums sont téléchargés **un par un** dans le dossier
  de téléchargement (menu d'un artiste ou bouton ⤓), sans bloquer l'interface ; un **bandeau en haut de la fenêtre** indique l'avancement
  (« Téléchargement 12/87 : Artiste – Album (piste 3/9) ») et porte un bouton **Annuler** (effectif à la fin de la piste en cours ; l'album
  interrompu n'est pas écrit). Le bandeau est **le même pour un album seul** (« Téléchargement : Artiste – Album (piste 3/9) ») : un album et
  un lot suivent le même chemin. Règles :
  - un album déjà présent dans le dossier (index des téléchargements) est **ignoré**, donc on peut relancer un lot interrompu pour le
    reprendre là où il s'était arrêté ; un album n'est jamais laissé tronqué (écriture dans un dossier caché voisin `.<album>.part`, mise en place à la fin ; le point de tête garantit qu'il ne peut jamais être le dossier d'un autre album) ;
  - un seul téléchargement à la fois (album seul ou lot) : tant qu'un téléchargement tourne, un autre est refusé (message dans l'interface) ;
  - pause `bulk_pause` entre deux albums (`bandcamp/http.rs` ; en plus de la limitation de débit habituelle, voir « Anti-429 » dans `docs/ROBUSTESSE.md`) ;
  - une page définitivement inaccessible (album retiré, 404…) est comptée « en échec » mais **n'interrompt pas** le lot ; après
    `BATCH_MAX_FAILS` **échecs de suite** d'un autre type (réseau coupé, limitation de débit), le lot s'arrête et le message indique la dernière cause ;
  - à la fin, un message résume : téléchargés, déjà présents, incomplets (pistes manquantes), en échec (le détail de chaque échec est
    écrit dans le terminal, lignes `[batch] <url> : <erreur>` ; s'il n'y en a qu'un, sa cause est dans le message). Un lot où tout
    a échoué le dit (« échoué », pas « terminé »), et un lot d'un seul album réussi affiche le même message qu'un album seul
    (titre, dossier, pistes obtenues) ; l'onglet Téléchargés est mis à jour.
  Comme pour le téléchargement d'un album, ce sont les flux mp3 de Bandcamp (voir ci-dessus) qui sont enregistrés.
- **Lecture hors ligne automatique** : quand on sélectionne une URL déjà téléchargée (clic dans la
  collection, résultat de l'Explorer, `bandoxyde <url>`, entrée d'une playlist locale, onglet Téléchargés), les pistes sont lues depuis le disque
  (`Track::local_file`), sans réseau ; la pochette vient du `cover.jpg` local. En CLI, `l` marque `[hors ligne]`.
  Même quand la file vient du réseau (clic en ligne dans Collection/Explorer), **chaque piste est d'abord cherchée sur le disque** au moment de
  la lire (index des téléchargements, par adresse de page ou par titre d'album puis de piste) : un album téléchargé reste lisible si la connexion tombe
  ou si l'adresse de flux a expiré.
- **Cache hors-ligne du compte connecté** : les listes (collection/souhaits/playlists) sont déjà en cache disque
  et restent consultables sans connexion ; après chaque synchro réussie, l'appli pré-télécharge en arrière-plan
  les infos d'album et les pochettes (jusqu'à `DEFAULT_PREFETCH_MAX` éléments par liste, une fois par session). En CLI :
  `bandoxyde offline [--max N]`.

## Compte Bandcamp en ligne de commande
    bandoxyde login            # colle le cookie « identity » (saisie masquée) ; vérifié puis enregistré
    bandoxyde login --force    # enregistre le cookie même si la vérification échoue
    bandoxyde account          # nom du compte + derniers éléments de la collection et des souhaits (`DEFAULT_ACCOUNT_COUNT` dans `main.rs`)
    bandoxyde account --count N   # idem avec N éléments par liste
    bandoxyde account --debug  # idem, avec un extrait des réponses brutes (pour diagnostic)
    bandoxyde logout           # supprime le cookie et les caches du compte (listes, tags, lieux, infos d'album, pochettes)
    bandoxyde --help           # rappel de toutes les commandes
    bandoxyde info <url>       # infos détectées sur une page (diagnostic : affiche les noms de champs, jamais les valeurs privées)
    bandoxyde playlists [--count N]   # playlists du compte connecté (privées + publiques), `DEFAULT_PLAYLISTS_COUNT` par défaut (`main.rs`)
    bandoxyde feed [--pages N] [--raw]   # flux du compte : nouvelles sorties et suggestions, `DEFAULT_FEED_PAGES` page par défaut (`main.rs`) ; --raw : réponse brute (diagnostic)
    bandoxyde playlist <url>   # lire une playlist (cookie requis si privée ; publique = jouable sans connexion)
    bandoxyde local            # lister les playlists locales
    bandoxyde local new <nom>  # créer une playlist locale
    bandoxyde local add <nom> <url>   # ajouter un morceau (/track/…) ou un album (/album/…) — playlist créée si absente
    bandoxyde local rm <nom> <url|n°>  # retirer une entrée
    bandoxyde local del <nom>  # supprimer une playlist locale
    bandoxyde local play <nom> # lire une playlist locale
    bandoxyde local rename <old> <new>   # renommer une playlist locale
    bandoxyde local move <nom> <url|n°> <haut|bas>   # déplacer une entrée dans la playlist
    bandoxyde local move-pl <nom> <haut|bas>         # déplacer une playlist dans la liste
    bandoxyde download <url> [dossier]   # télécharger un album en mp3 (hors ligne)
    bandoxyde download-dir [dossier]     # voir / définir le dossier de téléchargement mp3 par défaut
    bandoxyde offline [--max N]          # pré-télécharger pochettes + infos de la collection (hors ligne), `DEFAULT_PREFETCH_MAX` par défaut (`library.rs`)
    bandoxyde search <texte> [a|t|b]     # recherche globale Bandcamp (a=albums, t=morceaux, b=artistes)
    bandoxyde location <url>             # lieu lu sur la page de l'artiste + extraits du balisage (diagnostic du filtre « Lieu »)
    bandoxyde artist <url-artiste> [nom] # albums et morceaux d'un artiste (grille de sa page Bandcamp)
    bandoxyde discover [genre] [--sort new|top] [--tag x] [--loc texte] [--days N] [--page N]
                                        # discover Bandcamp (discover_web, repli sur l'ancienne API) ; --loc et --days filtrent côté client
    bandoxyde discover <genre> --raw     # réponse JSON brute de discover_web (vérifier le format de l'API)
    bandoxyde discover <genre> --legacy  # force l'ancienne API discover/2/get

Le cookie est stocké dans le trousseau du système (Secret Service : GNOME Keyring, KWallet, KeePassXC…).
Sans trousseau actif, repli sur `~/.config/bandoxyde/identity` (droits 0600) ; s'il existe, ce fichier est lu avant le trousseau, car une écriture réussie dans
le trousseau le supprime : il est donc toujours le plus récent. Le cookie n'est jamais affiché ni journalisé.
Dépendance supplémentaire : libdbus (paquet `dbus` sur Arch, déjà présent).

**Identification par cookie uniquement** (en CLI `bandoxyde login`, ou « Se connecter » dans la boîte de
dialogue GTK) : copie le cookie « identity » de ta session navigateur (seulement sa valeur : une valeur qui contient une espace, un `;`, une virgule ou un caractère hors ASCII est refusée avant tout envoi, avec un message qui n'en cite rien). Bandcamp bloque le login par
formulaire hors navigateur (reCAPTCHA Enterprise sur `/login_cb` : le jeton exigé ne peut être produit
que par un vrai navigateur), donc l'appli ne le propose pas. La boîte de connexion GTK guide en trois étapes (bouton
« Ouvrir bandcamp.com », où trouver le cookie, champ masqué) et vérifie le cookie **sans se fermer** : indicateur d'attente pendant
la vérification, et en cas de refus l'erreur s'affiche dans la boîte, saisie conservée. L'option
« Session éphémère » ouvre une **session éphémère** : le cookie reste en mémoire, rien n'est écrit
sur disque, et la déconnexion est implicite à la fermeture.

## Ordre de lecture (`src/sequence.rs`)
- **Aléatoire « en sac »** : chaque piste est jouée une fois par cycle, dans un ordre tiré au hasard (pas de répétition tant que le cycle
  n'est pas fini). Sans répétition, la lecture s'arrête à la fin du cycle ; avec « répéter toute la file », un nouveau cycle commence, sans
  rejouer tout de suite la piste qui vient de finir. « Précédent » revient à la piste jouée juste avant (historique).
- **Répéter le morceau** rejoue la piste en cours, y compris avec la lecture sans blanc (gapless) activée.
- Cette logique est pure (aucun audio) et testée à fond : `cargo test sequence`.

## Diagnostic audio
`BANDOXYDE_DEBUG=1 ./target/release/bandoxyde-gtk` affiche sur stderr la fréquence de chaque piste et celle de la sortie.
Pendant la lecture, `pw-top` (PipeWire) montre la fréquence réellement utilisée par le flux.

## Performances et robustesse
Cadence des requêtes vers Bandcamp (anti-429), lecture sans réseau ni disque dans le thread audio, caches plafonnés, écritures atomiques en 0600
et adresses distantes en https seulement : le détail est dans [`docs/ROBUSTESSE.md`](docs/ROBUSTESSE.md).

## Architecture
La carte des modules (noyau, client terminal, interface GTK) est dans [`ARCHITECTURE.md`](ARCHITECTURE.md).

## Développement
    cargo fmt --check                            # style (rustfmt.toml)
    cargo clippy --all-targets -- -D warnings    # aucun avertissement toléré
    cargo test                                   # tests sans réseau
    cargo test -- --ignored                      # tests `reseau_*` : ils interrogent vraiment Bandcamp
    xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh   # test de fumée de l'interface (écran virtuel)

`CLAUDE.md` : consignes pour les agents de code (commandes de vérification, conventions) ; détail dans `docs/` : `INTERFACE-GTK.md` (pièges de l'interface),
`RECETTES.md` (ajouts fréquents pas à pas), `ENVIRONNEMENT.md` (compiler sans `rustup`, test de fumée), `ONGLETS.md` (détail des onglets),
`ROBUSTESSE.md` (performances et garde-fous). `make check` lance toutes les vérifications
(`make help`) et `bash scripts/check-docs.sh` contrôle, sans compiler, que la doc et le code sont d'accord.
`ARCHITECTURE.md` : carte des modules. `THREADS.md` : threads et verrous (qui possède quoi, quels verrous ne jamais imbriquer).

Ne modifie pas `Cargo.lock` à la main : il est au format 4 et fixe les versions de dépendances avec lesquelles le projet est testé.

## Licence

Bandoxyde est publié sous licence [0BSD](LICENSE) (BSD Zero Clause) : utilisation, copie, modification et redistribution libres, à toutes fins,
sans aucune condition (pas même la mention du copyright). Les dépendances gardent leurs propres licences.
