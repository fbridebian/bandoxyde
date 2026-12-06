# Interface GTK : où toucher, et les pièges

Détail de la section « Interface GTK » de `CLAUDE.md` (conventions générales et commandes de vérification : voir ce fichier ;
recettes pas à pas : `docs/RECETTES.md`).

- `ui/` : widgets et état partagé `Ui` (construction seulement, aucun câblage). `wiring/` : une fonction `wire_*` par groupe
  de widgets, un fichier par thème (`lists.rs`, `controls.rs`, `explorer.rs`, `window.rs`, `shortcuts.rs`). `events.rs` : `Cmd` (vers le thread audio) et `Event` (vers l'interface). `handlers/` : un gestionnaire par thème
  d'événement. `actions.rs` : chargements en arrière-plan (une fonction `make_*` par action, assemblées par `Actions::new`). Une page par module (`collection/`, `offline_page/`, `explorer/`…).
- Fonctions de construction ou de câblage : une par groupe de widgets, petites (`build_header`, `build_player_bar`, `wire_explorer_filters`…).
  Ne regrossis pas `Ui::build` ni les `wire_*` : ajoute une fonction.
- `Ui` est regroupé par page : `queue` (`QueueView`, onglet Lecteur), `pages` (`PageViews` : les autres onglets et la pile), `playback`, `explorer`,
  `download` (états), `bar` et `menu`. Un nouveau champ va dans le groupe de sa page ; un motif `let Ui { … } = ui.clone();` prend un champ de groupe par
  un motif imbriqué (`pages: PageViews { col_view, .. }`), sans changer son nom court dans la suite de la fonction.
- Logique pure de l'interface (filtres, regroupement) : fonctions sans GTK (`entry_matches`, `group_by_artist`), testées dans le même fichier.
- **Ne jamais bloquer le fil GTK** (réseau, disque, trousseau D-Bus), et un thread de fond qui relâche un verrou (`downloading`, `syncing`,
  `busy`) doit envoyer son événement de fin même en cas de panique : le helper à utiliser selon le cas (`spawn_event`, `spawn_events`,
  `spawn_guarded`, `DoneGuard`, `spawn_then`, `spawn_save`) est décrit dans `THREADS.md`, section « Lancer un travail de fond dans
  l'interface ». Depuis le fil GTK, un `Event` s'envoie par `try_send`, jamais `send_blocking`.
- Nouvel événement : variante dans `events.rs` **et** ligne dans le `match` exhaustif de `handlers::handle_event`, sinon ça ne compile pas.
- **Taille minimale de la fenêtre** : `build_window` (`ui/mod.rs`) la déclare par `width_request` / `height_request` (`MIN_WINDOW_WIDTH`,
  `MIN_WINDOW_HEIGHT`). Le point de rupture des onglets (`ICONS_ONLY_BELOW`) fait que libadwaita ignore le minimum du contenu : sans ces
  valeurs il avertit (« does not have a minimum size ») et la fenêtre se réduit à presque rien. Si tu élargis l'en-tête (champ de recherche,
  boutons) ou la barre de lecture, mesure leur largeur minimale (`widget.measure(gtk::Orientation::Horizontal, -1)`) et relève la constante.
- Le `Player` (rodio) n'est pas `Send` : il vit dans le thread audio (`audio.rs`) ; l'interface lui parle par `Cmd` / `Event`.
- **Téléchargements** : tout est dans `downloads/` (album seul : `download_page`, qui demande confirmation s'il est déjà téléchargé, dans le dossier configuré ou dans un ancien, et le retélécharge alors sur place ; lot : `confirm_batch_download`, point d'entrée unique avec confirmation, pour les albums d'un artiste, la liste affichée de la Collection, les résultats affichés de l'Explorer (`download_explorer_results`) ou une playlist ; choix du dossier). `Ui::downloading` est le verrou
  (un seul téléchargement à la fois) : pris par `try_lock`, relâché par le gestionnaire de `Event::BatchDone` (album seul et lot suivent le même chemin : `start_download`, `run_batch`, bandeau avec « Annuler »).
  Le dossier est toujours le dossier de téléchargement configuré : l'interface ne propose pas de dossier par téléchargement (la CLI
  accepte un argument `[dossier]`). Sur le fil GTK, on le lit par `OfflineView::download_dir()` et l'état « déjà téléchargé ? » par
  `OfflineView::downloaded_page(url)` / `downloaded_dir(url)` (toutes les racines de `offline_roots`) : ce sont des copies en mémoire, remplies par `Event::OfflineAlbums` (lecture de `config.json` et de
  l'index dans un thread, `make_rebuild_albums`). N'appelle pas `config::download_dir()` ni `offline::downloaded_dir` depuis le fil GTK. Même règle pour `config::load()` : `main()` la lit une seule fois avant `app.run()` et la passe aux `build_*` (`cfg: &Config`).
- État des boutons de l'en-tête du lecteur (♥ ou icône « possédé », « + », téléchargement) : un seul point d'entrée,
  `sync_header_buttons(ui)` dans `info_header.rs`. Rappelle-la après tout changement d'album affiché, de liste (souhaits,
  collection) ou de disque (téléchargement, suppression, autre dossier). Ne règle pas ces boutons à la main (`set_sensitive`,
  `set_wish_state`, `set_download_state` sont des détails internes de `info_header.rs`).
