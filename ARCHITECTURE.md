# Architecture de Bandoxyde

Carte des modules du projet. Pour les conventions de code, voir `CLAUDE.md` (pièges de l'interface : `docs/INTERFACE-GTK.md`) ; pour les threads et les verrous, voir `THREADS.md` ; pour l'utilisation, voir `README.md`.
Mets cette liste à jour si tu ajoutes, renommes ou supprimes un module.

- `src/bandcamp/` : accès à Bandcamp (testé : `cargo test`) — `http.rs` (agents `ureq`, cadence des requêtes, nouvelles tentatives 429/503,
  garde-fous sur l'hôte du cookie, téléchargements), `html.rs` (mini-outils HTML partagés : entités, attributs, contenu et texte d'un élément),
  `parse.rs` (extraction de `data-tralbum`, JSON-LD, `Track` / `Album` / `AlbumInfo`) et `kind.rs` (`ItemKind` : album, morceau, artiste, le genre
  partagé par la recherche, les listes du compte et l'Explorer) ;
  `mod.rs` ré-exporte le tout (`bandcamp::fetch_page`, `bandcamp::Track`…) et assemble réseau + analyse (`fetch_album_auth`…)
- `src/collect.rs` : ajout aux souhaits Bandcamp (`collect_item_cb`) et retrait (`uncollect_item_cb`) : identifiants de la page + crumb, testé sans réseau
- `src/playlists.rs` : liste (`api/fan_collection/1/playlists`, cookie requis pour les privées) + détail
  (`PlaylistPage[data-blob]` → pistes avec `streamUrl`, pochette et album par piste)
- `src/offline_playlists/` : playlists locales (JSON 0600 dans `~/.config/bandoxyde/`, entrées = URL de pages ; `album_urls` : albums à télécharger) — `mod.rs` : types et fichier, `ops.rs` : créer / ajouter / retirer / déplacer / renommer, `resolve.rs` : entrée depuis une URL et chargement en album ; `tests.rs`
- `src/config.rs`  : configuration persistante (`~/.config/bandoxyde/config.json`, 0600, écriture durable) — dossier de téléchargement par défaut, ordre de tri (Collection, Souhaits, Téléchargés), sources affichées par l'onglet Playlists ; un fichier illisible est mis de côté avant modification
- `src/offline/` : téléchargement mp3 hors ligne (`~/.local/share/bandoxyde/music` par défaut, surchargeable) + index
  + relecture depuis le disque quand une URL a déjà été téléchargée — `paths.rs` (dossiers, noms sûrs), `index.rs` (`index.json` et sa copie
  en mémoire ; un index illisible est mis de côté avant réécriture), `download.rs` (écriture d'un album, mise en place atomique ; `DownloadedAlbum` : pistes obtenues et en échec ; `download_album_with` : suivi piste par piste et annulation), `albums.rs` (relecture, liste de l'onglet Téléchargés avec taille et pistes attendues, tri, suppression,
  recherche d'un fichier local)
- `src/discover/` : recherche globale (`bcsearch_public_api/1/autocomplete_elastic`) + discover
  (`discover/1/discover_web`, repli sur `discover/2/get`) + recherche de lieux (`location/1/geoname_search`)
  de Bandcamp, sans cookie ; période filtrée côté client, lieu côté serveur (suggestion) ou côté client (texte) ;
  `mod.rs` : paramètres, ancienne API, filtrage côté client ; `discover/search.rs` : recherche globale et albums d'un artiste (`SearchHit`) ;
  `discover/web.rs` : `discover_web`, `discover_auto` ; `discover/places.rs` : lieux
- `src/infocache.rs` : cache disque des infos d'album (`~/.cache/bandoxyde/albums/`, fraîcheur `FRESH_SECS`)
- `src/player/` : lecteur + file d'attente (rodio/symphonia), indépendant de l'interface — `mod.rs` : `Player` (sortie audio, chargement, déplacements, octets de la piste en cours réutilisés) ; `playback.rs` : trait `Playback` (ce que l'interface lui demande), `Poll`, enchaînement gapless via `Sink::append` + sondage `Player::poll` ; `prefetch.rs` : `AudioBytes`, pré-téléchargement de la piste suivante (`Prefetch`), `track_bytes`
- `src/requests.rs` : moteur des demandes de lecture, sans audio (pistes à essayer dans l'ordre, chargement hors du thread appelant, saut des pistes illisibles, demandes abandonnées ignorées) ; `Player` lui sert de `Deck` — testé avec un faux lecteur
- `src/sequence.rs` : ordre de lecture pur (suivant/précédent, aléatoire en sac, répétition, candidates à essayer en cas d'erreur, ajout de pistes en fin de file : `extend`)
- `src/tags.rs` : tags des albums (lecture sur la page de l'élément, cache disque) pour le filtre « Tag » de Collection/Souhaits
- `src/locations.rs` : lieu des artistes (lecture sur la page de l'artiste, cache disque) pour le filtre « Lieu » de Collection/Souhaits
- `src/account.rs`, `src/library.rs`, `src/covers.rs`, `src/secrets.rs` : compte (cookie), cache + synchronisation des listes, pochettes, trousseau
- `src/diag.rs`    : `debug_enabled` (traces verbeuses derrière `BANDOXYDE_DEBUG`) et convention des messages de diagnostic sur stderr (préfixe `[domaine]`)
- `src/lock.rs`    : `lock_or_recover`, prise de verrou `Mutex` unique du noyau (reprise des données si un thread a paniqué en le tenant, avec trace sur stderr)
- `src/fsutil.rs`  : utilitaires fichiers internes (dossiers XDG, écriture atomique en 0600 (variantes `*_durable` avec `fsync` pour les données de la personne), `load_json` / `save_json`, `load_json_for_update` (lecture avant réécriture : un fichier illisible est mis de côté), éviction des caches : ménage toutes les `EVICT_EVERY` écritures, `now_secs` : heure Unix, réexportée par `lib.rs`)
- `src/lib.rs`     : crate `bandoxyde`, noyau partagé par le client terminal et l'interface graphique
- `src/main.rs`    : client terminal (binaire `bandoxyde`)
- `data/` : fichier `.desktop` et icône SVG · `scripts/smoke-gui.sh` : test de fumée de l'interface · `scripts/check-docs.sh` : cohérence doc ↔ code et taille des fichiers, sans compiler · `Makefile` : `make check`, `make smoke`…
- `docs/` : pages de détail pour les agents (`INTERFACE-GTK.md`, `RECETTES.md`, `ENVIRONNEMENT.md`)
- `src/bin/bandoxyde-gtk/` : interface GTK4/libadwaita, découpée par rôle :
  - `main.rs` (orchestration : threads, canaux, appels `wire_*`) · `ui.rs` (widgets et états partagés `Ui`, construits par `build_header` / `build_queue_page` / `build_pages` / `build_player_bar` / `build_window`, qui fixe aussi la taille minimale : `MIN_WINDOW_WIDTH` / `MIN_WINDOW_HEIGHT`) · `actions.rs` (chargements en arrière-plan : une fonction `make_*` par action)
  - `wiring/` (une fonction `wire_*` par groupe de widgets, un fichier par thème : `lists.rs`, `controls.rs`, `explorer.rs`, `window.rs`, `shortcuts.rs` ; `mod.rs` ré-exporte les `wire_*`) · `handlers/` (un gestionnaire par thème d'événement : `playback.rs`, `album.rs`, `account.rs`, `lists.rs`, `misc.rs` ; `mod.rs` aiguille) · `mpris.rs`
  - `audio.rs` (thread audio : `handle_cmd` / `on_tick` / `on_load_progress` passent par le trait `Playback` (défini dans `player/playback.rs`), testés avec un faux lecteur ; aucun réseau dans ce thread : `Player::request_*` lance le chargement (fichier ou réseau) dans un fil, `poll_load` en rend le résultat) · `events.rs` (`Cmd` / `Event`) · `common.rs` · `prelude.rs`
  - `guard.rs` : `DoneGuard`, garde RAII qui envoie l'événement de fin d'un thread de fond même s'il panique (verrous `downloading`, `syncing`, `busy`)
  - `tabs.rs` : sélecteur d'onglets (icône + libellé) ; sous `ICONS_ONLY_BELOW` un `adw::Breakpoint` (voir `build_window`) masque les libellés, il ne reste que les icônes
  - `queue.rs` : file de lecture de l'onglet Lecteur (ligne de la piste en cours, défilement jusqu'à elle, « Enregistrer comme playlist locale », « Vider la file » : `Cmd::Clear`) · `style.css` : feuille de style de l'appli (compilée dans le binaire, chargée par `load_css` de `common.rs`)
  - `list_menu/` : menu contextuel des lignes de Collection / Souhaits / Explorer et de l'onglet Téléchargés (clic droit, ⋮) et `toggle_wishlist` (♥) ; `mod.rs` : types, aides communes, `make_row_menu`, `make_offline_menu` ; `remote.rs` : contenu des menus de Collection / Souhaits / Explorer ; `downloaded.rs` : contenu des menus de l'onglet Téléchargés · `Cmd::Enqueue` / `Event::Queue` : ajout à la file
  - `downloads.rs` : tous les téléchargements mp3 de l'interface (album seul, lot : artiste, liste de la Collection, résultats de l'Explorer, playlist ; même chemin, même bandeau avec « Annuler » ; choix du dossier ; verrou `downloading`) · `Event::BatchProgress` / `Event::BatchDone` / `Event::PlaylistAlbums`
  - une page par module : `collection/` (`view.rs` : `ListView` et page ; `filters.rs` : filtres texte / lieu / tag (`entry_matches`, testé) ; `tree.rs` : regroupement par artiste (`group_by_artist`, testé) ; `rows.rs` : lignes ; `workers.rs` : lecteurs de fond des lieux et des tags), `playlists_page/` (onglet Playlists : playlists locales et du compte dans une même liste, sélecteur de sources ; `mod.rs` : `PlaylistView` et les éléments du store, `page.rs` : construction de la page, filtre et arbre dépliable, `rows.rs` : widgets des lignes et actions de leurs boutons), `local_playlists.rs` (playlists locales : actions de leurs lignes — renommer, supprimer, déplacer, retirer, télécharger —, `run_local` et popover « ajouter à une playlist locale »), `offline_page/` (onglet Téléchargés : albums téléchargés par artiste, dossier de téléchargement, ordre, tailles, pastille « Incomplet » ; `mod.rs` : vue, filtre et textes, `rows.rs` : lignes, `folders.rs` : actions sur les dossiers — lire, ajouter à la file, ouvrir, supprimer), `explorer.rs` (recherche / discover, bouton ⤓ des résultats), `info_header.rs`, `dialogs.rs`, `cover_cache.rs`
