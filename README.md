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
  | **Ctrl+1 … Ctrl+7** | Lecteur, Flux, Collection, Souhaits, Playlists, Téléchargés, Explorer (touches physiques de la rangée des chiffres : fonctionne en AZERTY sans Maj) |
  | **Ctrl+S** / **Ctrl+R** | aléatoire / répétition |
- **Onglet de départ** : Collection quand la session Bandcamp est valide, Explorer sinon (le Lecteur est vide au lancement). Le choix se fait
  au résultat de la vérification de session, et seulement si tu n'as pas déjà changé d'onglet (ou lancé un album) entre-temps.
- **Onglets réservés au compte** : Flux, Collection et Souhaits n'apparaissent dans le sélecteur que lorsque la session Bandcamp est valide ;
  sans connexion (et au lancement, avant la fin de la vérification), ils sont masqués et Ctrl+2 à Ctrl+4 sont sans effet. Si tu te déconnectes
  depuis l'un d'eux, l'appli passe sur Explorer.
- **Lancer un album** (depuis n'importe quel onglet) ne change pas d'onglet : la barre du bas montre ce qui joue, et un clic sur son titre
  ouvre le Lecteur.
- **Chargement** : pendant qu'un album, un artiste ou une playlist se charge (depuis une ligne ou le menu), une fine barre animée
  parcourt le haut du contenu et le curseur devient « occupé » ; rien d'autre ne bouge.
- **Onglets** : icône + nom ; quand la fenêtre est étroite (sous `ICONS_ONLY_BELOW`, dans `tabs.rs`), seules les icônes restent et le nom passe en infobulle.
  La fenêtre ne peut pas être réduite sous `MIN_WINDOW_WIDTH` × `MIN_WINDOW_HEIGHT` (`ui.rs`) : en deçà, l'en-tête et la barre de lecture seraient coupés.
- **Menu principal** (en haut à gauche) : compte (avec « Connecté en tant que … » une fois connecté), dossier de téléchargement,
  fenêtre **Raccourcis clavier** et **À propos**.
- MPRIS : touches multimédia, applet du bureau, `playerctl` (play/pause/next/previous/seek/volume)

Pour que ton bureau associe l'icône et l'entrée MPRIS à l'appli, installe aussi le fichier `.desktop` et l'icône (voir « Installer les binaires »).

Test MPRIS : `playerctl -p io.github.bandoxyde status` · `playerctl -p io.github.bandoxyde volume 0.5`

## Interface : onglets
- **Lecteur** : infos de l'album (pochette, titre, artiste, date de sortie, nombre de pistes et durée, tags, lien vers la page
  Bandcamp, bloc « À propos » repliable avec les crédits) puis file d'attente. Il n'y a pas de champ d'URL dans l'interface : un album se
  lance depuis un autre onglet (Collection, Souhaits, Playlists, Téléchargés, Explorer) ou avec la recherche de l'en-tête ; tant que la liste est
  vide (ou que la recherche dans la file ne trouve rien), la page l'indique. Une adresse Bandcamp se lance en CLI (`bandoxyde <url>`).
  Champ de recherche au-dessus de la file (filtre les lignes, insensible à la casse et aux accents). À sa droite : « Enregistrer la file comme
  playlist locale » (même popover que le « + » de l'en-tête ; une entrée par album de la file, sans doublon) et « Vider la file » (arrête la lecture).
  La piste en cours est surlignée et la liste défile pour la garder visible.
  Boutons dans l'en-tête, dans cet ordre : « ♥ » (ajouter l'album ou le morceau aux **souhaits Bandcamp**, ou l'en **retirer** en
  recliquant dessus ; compte connecté requis — voir ci-dessous), « + » (ajouter l'album à une playlist locale), téléchargement mp3
  (dans le dossier de téléchargement, voir « Hors ligne » ci-dessous ; une fois l'album téléchargé, le bouton devient une coche
  en couleur d'accent et son info-bulle indique le dossier). Le **nom de l'artiste est cliquable** : cela ouvre
  l'onglet Explorer avec la liste de ses albums.
  Tout est facultatif : un champ absent de la page est simplement omis. La pochette est aussi affichée dans la barre du bas
  et transmise à MPRIS (applet du bureau).
  - **Ajout aux souhaits (♥)** : l'appli relit la page avec ta session (elle porte les identifiants de l'élément et un jeton « crumb »),
    puis envoie la même requête que le bouton cœur du site (`POST https://bandcamp.com/collect_item_cb`). Si l'élément est déjà dans
    tes souhaits ou ta collection (listes de l'appli), rien n'est envoyé ; sinon un message confirme l'ajout et l'onglet Souhaits se
    met à jour. Ce point d'accès **n'est pas documenté officiellement** : il peut changer. En cas d'échec, le message affiche la
    réponse de Bandcamp (début du corps) ; les pages sur un **domaine personnalisé** d'artiste ne sont pas gérées (le cookie n'y est
    jamais envoyé).
  - **Retrait des souhaits (♥ plein)** : si l'album est déjà dans tes souhaits, le ♥ s'affiche plein (couleur d'accent) et un clic l'en
    retire (`POST https://bandcamp.com/uncollect_item_cb`, avec son propre crumb lu dans la page). L'élément disparaît aussitôt de
    l'onglet Souhaits et du cache disque. Même réserve : point d'accès non documenté.
  - **Album déjà possédé** : si l'album affiché est dans ta collection (et pas dans tes souhaits), le ♥ n'apparaît pas (les souhaits
    servent à lister des albums à acheter) ; une icône non cliquable, celle de l'onglet Collection, prend sa place, avec l'info-bulle
    « Déjà dans ta collection ». Elle suit le chargement de la collection (qui peut arriver après l'album).
- **Playlists** : **toutes** les playlists dans une même liste, **locales** d'abord (sans connexion), puis celles du compte **privées et
  publiques** (visibles une fois connecté ; badge « privée »/« publique », « Charger plus » pour la pagination). Un **sélecteur « Toutes | Locales | En ligne »** (sous la recherche) choisit les sources affichées ; le choix est
  mémorisé dans `config.json`. Sans compte connecté, la liste montre les playlists locales et un bouton « Se connecter ».
  La recherche porte sur le nom des playlists des sources affichées.
  Chaque playlist **se déplie** (flèche) : une playlist du compte liste ses pistes (titre, artiste, durée, pochette), lues sur la page de la
  playlist au premier dépliage seulement, puis gardées jusqu'au rechargement de la liste ; en cas d'échec, un clic sur la ligne d'erreur réessaie.
  Une playlist locale liste ses entrées avec pochette (celle de sa première entrée pour la playlist) ; les playlists ouvertes le restent
  après une modification.
  Le bouton ⤓ d'une playlist (locale ou du compte) **télécharge les albums de ses pistes** (voir « Hors ligne »).
  Boutons d'une **playlist locale** : ⤓ (télécharger ses albums), 🗑 (la supprimer), ✏ (la renommer), ↑/↓ (la déplacer d'un cran) ; sur une
  de ses **entrées** : 🗑 (la retirer), ↑/↓ (la déplacer). Le bouton « + » de la barre du haut **crée une playlist locale** (champ dans un
  popover). En CLI : `local move <nom> <url|n°> <haut|bas>` et `local move-pl <nom> <haut|bas>`. Pour ajouter quelque chose : bouton « + » dans
  l'en-tête de l'album chargé (ajoute l'**album**) ou « + » dans la barre du bas (ajoute le **morceau** en cours) → popover pour choisir la
  playlist ou en créer une. Stockage : `~/.config/bandoxyde/local_playlists.json` (droits 0600). Les entrées sont des URL de pages
  Bandcamp : à la lecture, chaque page est rechargée (les URL de flux signées expirent), la piste garde son album d'origine pour l'en-tête.
  Un clic sur une playlist (ou sur l'une de ses pistes ou entrées) charge la playlist dans le lecteur : l'en-tête affiche d'abord la playlist (pochette,
  titre, nombre de pistes, durée), puis **dès qu'une piste démarre, il reprend les infos complètes
  de son album** (pochette, date de sortie, tags, « À propos », crédits, lien Bandcamp) — les mêmes
  qu'en lecture d'album direct ; la file d'attente reste celle de la playlist. La barre du bas
  montre la pochette propre à chaque piste et « artiste — album » du morceau en cours, et la
  pochette de la piste est aussi envoyée à MPRIS.
- **Téléchargés** : sans connexion. Les albums téléchargés par l'appli (dossier configuré et dossier par défaut), rangés **par artiste** :
  une ligne dépliable par artiste (albums, pistes et **place prise sur le disque**), ses albums dessous (pistes et taille). Un clic sur un album
  le charge depuis le disque et le lit, sans réseau ; le bouton ▶ d'un artiste lit **tous ses albums téléchargés** à la suite. Chaque artiste
  affiche la **pochette de son premier album** (`cover.jpg` du dossier), chaque album la sienne (chargée au premier dépliage de l'artiste).
  Seuls les albums des deux dossiers connus de l'appli sont listés.
  - En tête de page : le **dossier de téléchargement** (chemin courant ; 📂 l'ouvre dans le gestionnaire de fichiers, « Changer… » ouvre le même
    sélecteur que l'entrée du menu principal), puis un champ de filtre (artistes et titres ; accents/casse ignorés, mots dans n'importe quel ordre ;
    il déplie les artistes trouvés) et l'**ordre des artistes** : « A → Z » ou « Dernier téléchargé » (l'artiste dont un album a été téléchargé le
    plus récemment d'abord, ses albums du plus récent au plus ancien). Le choix est mémorisé dans `config.json` (`local_sort_recent`).
  - La ligne d'état donne les totaux (« 12 artistes · 34 albums · 412 pistes · 3,2 Go ») ; avec un filtre, le nombre d'albums retenus et leur taille.
  - **Menu d'une ligne** (clic droit, ou bouton ⋮ ; la ligne ne garde que ▶ et ⋮) : *Lire* · *Ajouter à la file* (lus depuis le disque) ·
    *Ajouter à une playlist locale…* · *Ouvrir le dossier* · *Ouvrir sur Bandcamp* (adresse de la page, d'après l'index des téléchargements) ·
    *Supprimer du disque…* (album ou, sur un artiste, tous ses albums, après confirmation : mêmes garde-fous que ci-dessous, dossier de l'artiste retiré
    s'il est alors vide, un album refusé ou en échec n'empêche pas les autres et le bilan l'indique). Sur un album, la suppression est refusée si le
    dossier n'est pas dans un des dossiers de téléchargement connus ou n'a pas d'`album.json`.
  - Un album **téléchargé en partie** (certaines pistes en échec) porte la pastille **Incomplet** et affiche « 7 pistes sur 9 » ; son menu propose
    *Retélécharger* (après confirmation, comme tout retéléchargement). Le nombre de pistes attendu est enregistré dans l'index (`expected`) : un album
    téléchargé avant l'ajout de ce champ n'est jamais signalé.
  Les playlists locales ne sont pas dans cet onglet : elles se trouvent dans l'onglet **Playlists**.
- **Explorer** (sans connexion) : la **recherche globale Bandcamp** est le champ de la barre d'en-tête, visible depuis tous les onglets (albums, morceaux, artistes ;
  dès qu'on y saisit quelque chose, l'onglet Explorer passe au premier plan ; champ vidé = retour au discover ; la page n'a plus de champ de recherche propre ;
  les résultats (albums, morceaux **et artistes**) ont le même **menu contextuel** que Collection / Souhaits (clic droit ou bouton ⋮ : lire, ajouter à la file, playlist locale, ajouter aux / retirer des souhaits, télécharger, ouvrir sur Bandcamp ; sur un artiste, les actions portent sur tous ses albums, cherchés sur Bandcamp au moment du choix) ;
  chaque ligne a un bouton **▶** comme dans Collection / Souhaits (sur un artiste : lit tous ses albums, après lecture de la liste de ses sorties) ;
  une barre **Tout / Artistes / Albums / Morceaux** filtre la recherche (le genre est demandé au serveur ; dans la vue d'un artiste, filtre local
  Tout / Albums / Morceaux) ;
  un bouton **⤓** (tout à droite de la ligne Tout / Artistes / Albums / Morceaux en recherche ; de la ligne Tag / Lieu / ↻ en discover) télécharge en mp3 les albums et morceaux affichés (filtre Tout / Albums / Morceaux
  compris, artistes exclus : leurs albums se téléchargent par le menu de leur ligne), avec la même confirmation, le même bandeau et le même
  bilan que les autres téléchargements en lot (voir « Hors ligne ») ;
  debounce `SEARCH_DEBOUNCE` (`wiring/explorer.rs`) ; **un clic sur un artiste affiche la liste de ses sorties** (albums + singles, grille `#music-grid`
  de sa page `/music`, ou repli par recherche filtrée sur le nom du band si la page redirige)) ;
  sinon discover avec filtres
  tri (nouveautés, best-sellers) / tag(s) (champ libre : un genre s'y saisit comme un tag) / **lieu** / **période** et « Charger plus ».
  Le discover utilise l'API de la page bandcamp.com/discover (`discover_web`, pagination par curseur), avec
  l'ancienne API (`discover/2/get`) en repli si elle échoue. Dans l'interface, il n'y a pas de menu de genre : les tags (genres compris) se saisissent dans le champ « Tags : ambient, drone… »
  (plusieurs séparés par des virgules, ex. `dark ambient, drone`) ; le client terminal garde l'argument `[genre]`, envoyé avec les tags.
  **Lieu** : en tapant une ville dans le champ « Lieu… », des suggestions apparaissent (recherche de lieux de
  Bandcamp) ; en choisir une filtre **côté serveur** par son identifiant GeoNames. Entrée sans choix de suggestion
  filtre sur le texte, côté client (champ `location` de chaque résultat). Sans `discover_web`, le filtre par
  suggestion n'est pas disponible (l'ancienne API ne sait pas filtrer par lieu) : une erreur s'affiche.
  **Période** : filtrée côté client sur la date de sortie de chaque résultat ; quand un filtre côté client est
  actif, l'appli balaie automatiquement jusqu'à `MAX_AUTO_PAGES` pages (`explorer.rs`) pour afficher des résultats significatifs.
  Le **nom de l'artiste est cliquable dans l'en-tête du lecteur** : cela ouvre l'onglet Explorer avec la liste
  de ses albums. Un clic sur un résultat le charge dans le lecteur (hors ligne s'il a déjà été téléchargé).
- **Flux** (connexion requise, lecture seule) : l'équivalent de la page « Flux » du site, dans l'ordre où Bandcamp le donne : les **nouvelles sorties**
  des artistes et labels que tu suis et les **suggestions** (« suggéré dans la catégorie … » : la catégorie est indiquée sous le titre quand Bandcamp la donne).
  Comme dans Collection et Souhaits, une barre de recherche filtre les histoires lues (titre, artiste, catégorie ; accents et casse ignorés,
  mots dans n'importe quel ordre) et le bouton de filtres ouvre les champs **Tag** et **Lieu**, combinés avec la recherche. Les tags (une page
  par album ou morceau) et les lieux (une page par artiste) manquants sont lus en arrière-plan, **seulement quand le champ est utilisé**, avec
  les lecteurs et le cache de Collection et Souhaits (voir plus bas) ; la barre d'état indique l'avancement, et une histoire dont le tag ou le
  lieu n'est pas encore lu n'apparaît pas tant que le champ est rempli. Une barre **Tout / Sorties / Suggestions** filtre aussi l'affichage,
  **↻** relit le flux et **Charger plus** descend vers les histoires plus anciennes (Ctrl+F et Échap valent aussi pour ces champs).
  Les lignes sont celles de l'Explorer : ▶ et clic pour lire, menu contextuel (clic droit ou ⋮) pour ajouter à la file ou à une playlist locale,
  aux souhaits, télécharger, ouvrir sur Bandcamp. Rien n'est écrit sur le compte par le flux lui-même. Il est lu à la première ouverture de l'onglet
  (pas au démarrage), puis à la demande. Les autres activités du flux (par exemple les achats d'autres fans) apparaissent sous « Autre activité »
  avec leur type brut, seulement dans « Tout ». Les types bruts reconnus comme suggestions en plus de ceux qui contiennent « sugg » ou « recomm »
  sont listés dans `SUGGESTION_TYPES` (`feed.rs`). **Point d'accès non documenté** (`fan_dash_feed_updates`, celui du site) : si Bandcamp en change le
  format, le texte d'état signale les entrées non reconnues ; `bandoxyde feed --raw` affiche la réponse brute (relis-la avant de la partager : elle
  contient des informations de ton compte) pour ajuster l'analyse (`feed.rs`).
- **Collection** et **Souhaits** : onglets visibles une fois connecté (menu en haut à gauche, entrée « Se connecter »).
  - Les listes sont gardées sur disque (`~/.cache/bandoxyde/library/`, droits 0600) : affichage instantané au lancement,
    puis seules les nouveautés sont récupérées (pages de `PAGE_SIZE`, repli automatique sur `FALLBACK_PAGE_SIZE` si Bandcamp refuse, voir `library.rs`).
  - Resynchronisation complète automatique après `COLLECTION_MAX_AGE_SECS` (collection) ou `WISHLIST_MAX_AGE_SECS` (souhaits, qui perdent des éléments
    quand on achète), voir `library.rs`, ou à la demande avec le bouton ↻.
  - Recherche sur **toute** la liste, sans tenir compte des accents ni de la casse, mots dans n'importe quel ordre.
  - **Filtres dans un popover** : la barre de Collection / Souhaits ne garde que la recherche et ↻ ; **Tag**, **Lieu** et l'**ordre des
    artistes** sont derrière le bouton entonnoir (un point s'affiche dessus tant qu'un tag ou un lieu est actif ; « Effacer tag et lieu »
    dans le popover, Entrée dans un champ le referme). Les filtres restent combinés avec la recherche. Les champs Tag et Lieu
    s'appliquent `FILTER_DEBOUNCE` après la dernière frappe (`collection/filters.rs` ; un seul refiltrage, et la lecture réseau ne démarre qu'à ce moment-là).
  - **Filtre par lieu** : champ « Lieu… » du popover (texte libre, mêmes règles : accents/casse ignorés, mots dans
    n'importe quel ordre, ex. `france`, `berlin germany`), combiné avec la recherche. Bandcamp ne donne pas le lieu dans les listes :
    il est lu sur la page de chaque artiste (une requête par artiste, espacées de `bulk_pause` (`bandcamp/http.rs`), en arrière-plan, sans cookie), **seulement
    quand le champ est utilisé** et uniquement pour les artistes de la liste filtrée, puis gardé dans `~/.cache/bandoxyde/locations.json`
    (droits 0600, supprimé à la déconnexion). Tant que la lecture n'est pas finie, la barre d'état indique « lieux lus : N/M artistes »
    et les artistes encore inconnus ne correspondent pas.
  - **Filtre par tag** : champ « Tag… » du popover (mêmes règles : accents/casse ignorés, mots dans n'importe quel ordre, ex. `ambient`,
    `drone field`), combiné avec la recherche et le lieu. Les tags ne sont pas non plus dans les listes : ils sont lus sur la page de
    chaque album (une requête par élément, espacées de `bulk_pause`, en arrière-plan, sans cookie), **seulement quand le champ est utilisé** et
    uniquement pour les éléments de la liste filtrée — c'est donc long la première fois sur une grosse collection (Bandcamp peut
    imposer des pauses, voir « Anti-429 »). Gardés dans `~/.cache/bandoxyde/tags.json` (droits 0600, supprimé à la déconnexion) ;
    la barre d'état indique « tags lus : N/M ».
  - Liste virtualisée : seules les lignes visibles sont construites ; les pochettes ne se téléchargent que pour elles
    (cache disque `~/.cache/bandoxyde/covers`, textures en mémoire plafonnées par `MAX_TEXTURES` dans `cover_cache.rs`).
  - Rangés **par artiste**, comme les albums locaux : une ligne dépliable par artiste (pochette de son élément le plus récent,
    nombre d'éléments), ses albums dessous. Les artistes sont classés par leur **dernier achat / souhait** (le plus récent en tête),
    les éléments d'un artiste du plus récent au plus ancien. Un filtre (recherche, lieu ou tag) déplie les artistes retenus ; en
    l'effaçant, on retrouve les artistes que tu avais ouverts. Un clic sur un artiste le (dé)plie.
  - **Ordre des artistes** : menu du popover de filtres — « Dernier ajout » (par défaut, l'artiste du dernier achat / souhait
    en tête) ou « A → Z » ; choix mémorisé séparément pour Collection et Souhaits (`~/.config/bandoxyde/config.json`).
  - Le bouton ▶ d'un artiste lit **tous ses albums** à la suite, dans l'ordre affiché, sous son nom : chaque album vient du disque
    s'il est téléchargé, sinon de Bandcamp (une requête par album, à la cadence minimale des requêtes ; un toast signale le chargement et les
    albums qui n'ont pas pu être lus).
  - Un clic sur un album charge l'album dans le lecteur.
  - **Menu contextuel** (clic droit sur une ligne, ou bouton ⋮ à son extrémité), sans charger l'album dans le lecteur :
    - sur un **album** : *Lire* · *Ajouter à la file* (à la fin de la file en cours, sans la remplacer ni interrompre la lecture ; si la file
      est vide, l'album est chargé et lu) · *Ajouter à une playlist locale…* (le même popover que le « + » du lecteur) ·
      *Ajouter aux souhaits* / *Retirer des souhaits* (même action que le ♥ de l'en-tête ; grisé pour un album déjà dans la collection ;
      compte connecté requis) ·
      *Télécharger (mp3)* (dans le dossier de téléchargement, en arrière-plan, un seul téléchargement à la fois ; un album déjà présent
      n'est pas retéléchargé) · *Ouvrir sur Bandcamp* (navigateur par défaut) ;
    - sur un **artiste** : *Lire tous les albums* · *Ajouter à la file* (tous ses albums) · *Ajouter à une playlist locale…* (tous ses albums,
      une requête par album, à la cadence minimale des requêtes) · *Télécharger tous les albums (mp3)* (téléchargement en lot, voir « Hors ligne ») ·
      *Ouvrir sur Bandcamp* (page de l'artiste).
    Les pistes ajoutées sont numérotées à la suite dans l'onglet Lecteur ; en lecture aléatoire, elles rejoignent le cycle en cours
    à des places tirées au hasard.
  - **Bouton ⤓ de la barre** (Collection uniquement) : télécharge en mp3 **la liste affichée** — toute la collection si aucun filtre,
    sinon seulement les éléments retenus par la recherche, le lieu et le tag — après confirmation (nombre d'éléments), dans le
    **dossier de téléchargement**. Même mécanisme que *Télécharger tous les albums* d'un artiste (voir « Hors ligne »).
  - La déconnexion (menu de l'interface ou `bandoxyde logout`) supprime le cookie **et** tout ce que le compte a laissé en cache : listes,
    tags, lieux, infos d'album (`~/.cache/bandoxyde/albums/`, alimentées par le pré-téléchargement) et pochettes (`covers/`) ; les
    albums téléchargés et les playlists locales ne sont pas touchés. Une lecture de fond (tags, lieux, synchro) encore en cours ne peut pas
    réécrire un cache effacé. Si le cookie n'a pas pu être supprimé (trousseau verrouillé ou illisible…), l'interface l'indique (« Déconnecté,
    mais le cookie n'a pas pu être supprimé… ») et `bandoxyde logout` se termine en erreur au lieu d'annoncer un succès : le cookie reviendrait
    au prochain lancement.
- Le cookie n'est envoyé qu'aux domaines bandcamp.com (jamais aux domaines personnels d'artistes, redirections comprises).
  Pour les pages d'album, la meilleure qualité de flux proposée est retenue (`BANDOXYDE_DEBUG=1` l'affiche).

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
  - pause `bulk_pause` entre deux albums (`bandcamp/http.rs` ; en plus de la limitation de débit habituelle, voir « Anti-429 ») ;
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
Sans trousseau actif, repli sur `~/.config/bandoxyde/identity` (droits 0600). Il n'est jamais affiché ni journalisé.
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
- Agents HTTP partagés (pool de connexions réutilisées) avec un délai global `REQUEST_TIMEOUT` sur les pages/API (`bandcamp/http.rs`). Les flux audio n'ont **pas de plafond global** (un morceau long doit pouvoir durer) mais des timeouts de connexion (`STREAM_CONNECT_TIMEOUT`) et d'inactivité par lecture (`STREAM_IO_TIMEOUT`) : un flux bloqué échoue vite, un flux lent mais vivant réussit.
- **Anti-429** : limitation de débit côté client (intervalle minimal `MIN_REQ_INTERVAL` entre deux requêtes vers bandcamp.com) et retries automatiques sur HTTP 429/503 sur les pages, API JSON et formulaires. Après un **429**, l'appli attend au moins `RATE_LIMIT_WAIT` (davantage si `Retry-After` l'exige, plafonné à `RETRY_AFTER_MAX_429_SECS`), affiche un message dans l'interface (« Bandcamp limite les requêtes, nouvelle tentative dans N min ») et abandonne après `MAX_429_RETRIES` nouvelles tentatives. Après un 503 : `Retry-After` plafonné à `RETRY_AFTER_MAX_503_SECS`, sinon backoff 2^n, `MAX_503_RETRIES` tentatives max. Pendant une pause, **toutes** les requêtes bandcamp.com sont suspendues : Bandcamp limite aussi le volume (≈100 pages HTML d'affilée avant 429, mesuré), cette pause laisse le compteur se remplir au lieu d'enchaîner les échecs. Le pré-téléchargement hors-ligne (arrière-plan, après synchro) est allégé et espacé (`DEFAULT_PREFETCH_MAX` éléments par liste, pause `bulk_pause` entre chaque, voir `library.rs`) pour ne pas saturer.
- **Le thread audio ne fait jamais de réseau ni de lecture de fichier.** Cliquer une piste dont les octets ne sont pas déjà en mémoire
  (pré-téléchargés) lance son chargement dans un fil à part (`src/requests.rs`, testé sans carte son) : pause, volume, arrêt et déplacement
  restent réactifs pendant le chargement, y compris pendant une attente « Bandcamp limite les requêtes ». La lecture en cours continue
  jusqu'à ce que la nouvelle piste soit prête ; une nouvelle demande, un arrêt ou une nouvelle file abandonnent la demande en attente (son
  résultat, à son arrivée, est ignoré). Les pistes locales (même sur un NAS) passent par le même chargement : une piste locale non
  pré-téléchargée démarre donc avec un très court délai.
- Si le téléchargement d'une piste échoue (URL signée expirée…), la lecture en cours n'est pas interrompue. Si l'album est téléchargé, la piste est lue depuis le disque ; sinon l'appli relit la page
  d'origine de la piste (une seule fois) pour obtenir une adresse fraîche, avec ton cookie si tu es connecté. Si cela échoue aussi, la
  piste est **sautée** (signalée) et la suivante est essayée : le saut fonctionne dans tous les modes (normal, aléatoire, répétition).
- Infos d'album mises en cache sur disque (`~/.cache/bandoxyde/albums/`, fraîcheur `FRESH_SECS` dans `infocache.rs`, entrées périmées rafraîchies en arrière-plan) : en lecture de playlist, l'en-tête reprend les infos de l'album de la piste **instantanément** dès la deuxième lecture.
- La piste suivante est pré-téléchargée en arrière-plan (`MAX_PREFETCH_TRIES` tentatives max par piste dans `player/prefetch.rs`, un seul téléchargement à la fois par piste). Les octets
  sont repérés par l'**identité de la piste** (son flux ou son fichier), jamais par sa position dans la file : changer d'album ne peut donc pas
  faire jouer la piste d'un autre album. Les infos d'album des pistes à venir sont pré-chargées dans le même cache, sans bloquer l'interface.
  Demander une piste que le pré-téléchargement est en train de charger **attend ce téléchargement** (au plus `PREFETCH_WAIT`) au lieu d'en
  lancer un second ; un fil de pré-téléchargement qui panique lève quand même sa réservation. **Répéter le morceau** et un clic sur la ligne
  jouée relancent la piste depuis la mémoire, sans la retélécharger.
- **Lecture gapless** : à moins de `GAPLESS_AHEAD_SECS` (`player/playback.rs`) de la fin d'une piste, la suivante (déjà pré-téléchargée) est ajoutée à la suite dans le même sink rodio — aucun blanc entre les pistes quand leur format est identique à la sortie (cas général : mp3 44,1 kHz stéréo). Sinon (fréquence/canaux différents), repli sur le remplacement de sink habituel. Désactivable avec la variable d'environnement `BANDOXYDE_NOGAPLESS=1`.
- Lecture d'une playlist locale : les pages de ses entrées sont rechargées en parallèle borné (`LOAD_THREADS` threads, `offline_playlists/resolve.rs`).
- Caches disque plafonnés : pochettes `MAX_COVER_FILES` fichiers dans `covers.rs` (éviction des **moins récemment utilisées** : chaque lecture depuis le cache rafraîchit la date du fichier), infos d'album `MAX_ENTRIES` dans `infocache.rs` (éviction des plus anciennes). Le ménage ne se fait que toutes les `EVICT_EVERY` écritures, valeur de `fsutil.rs` (et à la première de chaque lancement) : le plafond peut être dépassé de `EVICT_EVERY − 1` fichiers au plus entre deux ménages. Textures en mémoire : `MAX_TEXTURES`.
- Écritures atomiques (tmp unique + rename) en 0600 ; celles des données de la personne (playlists, index des téléchargements, réglages) sont en plus durables (`fsync`), et un `index.json` ou un `config.json` illisible est mis de côté (`<nom>.corrupt-<date>`) avant d'être réécrit, au lieu d'être écrasé (les playlists locales illisibles ne sont jamais réécrites : erreur affichée) ; les pochettes ne sont mises en cache que si les octets ressemblent à une image (magic JPEG/PNG/GIF/WebP), et une pochette en échec peut être réessayée plus tard.
- **Adresses distantes en https seulement** (`is_https`, `bandcamp/http.rs`) : une page d'artiste ne peut pas imposer un flux `http://`, une adresse
  du réseau local ou un autre schéma. Un flux qui n'est pas en https est écarté à l'analyse (le morceau est traité comme « sans flux », la
  meilleure qualité en https est retenue), `download` refuse le reste, et les adresses des listes du compte (`Item.url`) comme l'entrée
  « Ouvrir sur Bandcamp » des menus n'acceptent que du https. **Pochettes locales** (`file://`, albums téléchargés) : lues seulement dans les
  dossiers de téléchargement connus (liens symboliques résolus), fichiers ordinaires de moins de `MAX_LOCAL_COVER_BYTES` (`covers.rs`) qui
  ressemblent à une image : un `album.json` modifié (dossier partagé, NAS) ne peut pas faire lire un autre fichier.
- Redirections HTTP suivies à la main (le cookie n'est jamais envoyé hors de bandcamp.com) ; une adresse de redirection relative (`/x`, `x`, `//hote/x`) est résolue par rapport à la page d'origine.
- Un cache disque illisible ou édité à la main ne fait jamais planter l'appli (repli propre).
- Release : `lto`, `strip`, `opt-level = 3`, `codegen-units = 1`.

## Architecture
La carte des modules (noyau, client terminal, interface GTK) est dans [`ARCHITECTURE.md`](ARCHITECTURE.md).

## Développement
    cargo fmt --check                            # style (rustfmt.toml)
    cargo clippy --all-targets -- -D warnings    # aucun avertissement toléré
    cargo test                                   # tests sans réseau
    cargo test -- --ignored                      # tests `reseau_*` : ils interrogent vraiment Bandcamp
    xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh   # test de fumée de l'interface (écran virtuel)

`CLAUDE.md` : consignes pour les agents de code (commandes de vérification, conventions) ; détail dans `docs/` : `INTERFACE-GTK.md` (pièges de l'interface),
`RECETTES.md` (ajouts fréquents pas à pas), `ENVIRONNEMENT.md` (compiler sans `rustup`, test de fumée). `make check` lance toutes les vérifications
(`make help`) et `bash scripts/check-docs.sh` contrôle, sans compiler, que la doc et le code sont d'accord.
`ARCHITECTURE.md` : carte des modules. `THREADS.md` : threads et verrous (qui possède quoi, quels verrous ne jamais imbriquer).

Ne modifie pas `Cargo.lock` à la main : il est au format 4 et fixe les versions de dépendances avec lesquelles le projet est testé.

## Licence

Bandoxyde est publié sous licence [0BSD](LICENSE) (BSD Zero Clause) : utilisation, copie, modification et redistribution libres, à toutes fins,
sans aucune condition (pas même la mention du copyright). Les dépendances gardent leurs propres licences.
