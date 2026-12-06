# Threads et verrous

Page de référence : qui possède quoi, qui parle à qui, et quels verrous ne jamais imbriquer. À relire avant d'ajouter un thread, un
`Mutex` ou un `static`. Les détails de chaque module sont dans `ARCHITECTURE.md`.

## Qui possède quoi

| Thread | Possède | Ne doit jamais |
|---|---|---|
| **Fil GTK** (boucle principale) | Tous les widgets, l'état `Rc<RefCell<…>>` / `Rc<Cell<…>>` de l'interface (dont les verrous logiques `downloading`, `syncing`, `busy`), MPRIS (`glib::spawn_future_local`) | Bloquer : réseau, disque, trousseau D-Bus. Tout passe par un thread de fond ; la seule lecture de `config.json` de l'interface est celle de `main()`, avant `app.run()` (aucune fenêtre n'existe encore), dont la copie est passée aux pages |
| **Thread audio** (`audio.rs`) | Le `Player` (rodio n'est pas `Send`), la file, l'ordre de lecture (`Sequencer`), le moteur des demandes de lecture (`requests.rs`) | Faire du réseau ou lire un fichier : `Player::request_*` lance le chargement dans un fil et rend la main |
| **Fils de chargement de piste** (un par demande, `Player::spawn_load`) | Rien : ils renvoient leurs octets au `Player` par un canal (`loaded_tx` → `poll_load`) | Toucher au `Player` |
| **Fils d'action** (`spawn_event`, `spawn_events`, `spawn_guarded`, `spawn_then`, `spawn_save` de `background.rs` ; `thread::spawn` du module `downloads`…) | Un travail ponctuel (requête, lecture ou écriture de fichiers) | Toucher aux widgets : le résultat revient par `Event` |
| **Fils de pochettes** (`cover_cache.rs`, `COVER_WORKERS`) | Le récepteur partagé des URLs (`Arc<Mutex<Receiver>>`) | Tenir ce verrou pendant `covers::fetch` : un seul fil téléchargerait à la fois |
| **Fils de lecture de fond** (`collection/workers.rs`, téléchargements `run_batch` : album seul ou lot) | Un travail long, entrecoupé de `bandcamp::bulk_pause()` | Enchaîner des requêtes sans pause |

## Qui parle à qui

- **Interface → thread audio** : `mpsc::Sender<Cmd>` (`events.rs`). Une commande n'attend jamais de réponse.
- **Thread audio → interface** et **tout fil de fond → interface** : `async_channel::Sender<Event>`, traité par `handlers/` sur le fil
  GTK. Depuis un fil : `send_blocking` (ou `spawn_event`) ; depuis le fil GTK : `try_send`, jamais `send_blocking`.
- **Bouton « Annuler » du bandeau → fil de téléchargement** : `Arc<AtomicBool>` (`ui.download.batch_stop`), lu entre deux pistes (`download_album_with`).
- **Fils de chargement → `Player`** : un canal `mpsc` interne. Chaque demande de lecture porte un numéro (`ticket`) ; le résultat d'une
  demande abandonnée (nouvelle demande, arrêt, nouvelle file) est ignoré à son arrivée, et le fil, qui compare son `ticket` au numéro
  vivant (`Requests::live_ticket`) avant d'ouvrir une connexion, ne télécharge plus la piste.

## Lancer un travail de fond dans l'interface

Source unique de ces règles : `CLAUDE.md`, `docs/INTERFACE-GTK.md` et `docs/RECETTES.md` y renvoient. Elles valent pour le **binaire GTK**
(`src/bin/bandoxyde-gtk/`), dont le fil principal ne doit jamais bloquer (réseau, disque, trousseau D-Bus). Les helpers sont dans
`background.rs` ; on n'écrit pas à la main un `thread::spawn` + `send_blocking`, ni un `thread::spawn` + `async_channel::bounded(1)` +
`glib::spawn_future_local`.

| Besoin | Helper |
|---|---|
| Un seul événement à la fin | `spawn_event(&ev_tx, move \|\| -> Event { … })` |
| Plusieurs événements (progression, puis résultat), sans verrou à relâcher | `spawn_events(&ev_tx, move \|ev_tx\| …)` |
| Le fil doit relâcher un verrou logique (`downloading`, `syncing`, `busy`) même s'il panique, et n'a qu'un résultat à rendre | `spawn_guarded(&ev_tx, end, work)` : tu donnes l'événement de fin et le travail |
| Idem, mais plusieurs événements ou arrêt demandé | `DoneGuard` (`guard.rs`) créée dans le thread avec l'état d'échec ; remplace-la par le résultat (`*garde = résultat`) et n'envoie pas toi-même l'événement de fin : la garde l'envoie à sa destruction |
| Le résultat ne peut pas voyager dans un `Event` (une fermeture qui capture des widgets ou des `Rc` le traite) | `spawn_then(work, then)` : le thread ne reçoit que `work`, `then` reste sur le fil GTK |
| Écrire un réglage, ou un autre travail facultatif sans rien à rapporter | `spawn_save(move \|\| config::set_…(…))` |

- Un `thread::spawn` nu ne reste que pour les workers longs (`collection/workers.rs`, `downloads/mod.rs` (`start_download`), pochettes, audio).
- Le thread ne capture ni widget ni `Rc` (non `Send`) ; son résultat revient par `Event`, traité par `handlers/` sur le fil GTK.
- Une lecture dont une réponse périmée doit être écartée : un numéro de génération dans l'`Event`, comparé dans le gestionnaire
  (`Event::LocalPlaylists`, `PlaylistView::next_local_generation`).
- Le noyau (`src/`) et le client terminal lancent leurs threads directement par `std::thread::spawn` (`infocache.rs`, `player/mod.rs`…), avec
  les verrous et l'ordre de cette page.

## Verrous et état global du noyau

Tous les `Mutex` se prennent avec `lock_or_recover` (`lock.rs`) : un verrou empoisonné par une panique est repris, pas propagé. Les
données protégées sont des caches, des compteurs ou des fichiers écrits de façon atomique, que chaque opération laisse valides.

| Verrou | Protège | Où |
|---|---|---|
| `STORE_LOCK` + verrou de fichier `store.lock` (`store_lock()`) | Les cycles lire → modifier → réécrire de `offline_playlists/` (playlists), de `offline` (`index.json`) et de `config.rs` (`config.json`, via `update`), entre threads **et** entre processus ; aussi l'écriture des caches du compte (listes, tags, lieux) par rapport à `library::clear` (voir `GENERATION`) | `fsutil.rs` |
| `GENERATION` (`AtomicU64`, pas un verrou) | Génération des caches du compte, incrémentée par `library::clear` **sous `store_lock`** ; un thread de fond la relève au départ (`library::generation`) et écrit par `library::write_if_current`, qui la compare sous `store_lock` et n'écrit rien si elle a changé | `library.rs` |
| `INDEX_CACHE` | Copie en mémoire de `index.json` (`shared_index`) | `offline/index.rs` |
| `CONFIG_CACHE` | Copie en mémoire de `config.json` (`config::load`), relue seulement quand le fichier change | `config.rs` |
| `PACING` | Cadence minimale des requêtes et pause après un 429 | `bandcamp/http.rs` |
| `RATE_LIMIT_HOOK` | Rappel « Bandcamp limite les requêtes » (toast) | `bandcamp/http.rs` |
| `IN_FLIGHT` | Pages en cours de chargement (pas de doublon) | `infocache.rs` |
| `ACTIVE_LOADS` (`AtomicUsize`, pas un verrou) | Nombre de chargements d'infos d'album en arrière-plan (plafond `MAX_BACKGROUND_LOADS`) ; une `Slot` rend sa place à la destruction | `infocache.rs` |
| `CURSORS` | Curseurs de pagination de la dernière recherche Explorer | `discover/web.rs` |
| `Prefetch.slot`, `.fails`, `.inflight` | Octets pré-téléchargés de la piste suivante, échecs, téléchargements en cours | `player/prefetch.rs` |

## Règles

1. **`store_lock()` n'est pas réentrant** : ne jamais l'imbriquer (deadlock). Ne jamais le tenir pendant une requête réseau ; le tenir
   pendant tout le cycle lire → modifier → réécrire, pas moins. Les fonctions `offline` qui modifient l'index le font sous ce verrou ;
   les lectures (`shared_index`, `is_downloaded`) ne le prennent pas.
2. **Ordre des verrous** : `store_lock` puis `INDEX_CACHE` ou `CONFIG_CACHE`, jamais l'inverse (`save_index` et `config::save_in` vident la copie en
   mémoire sous `store_lock` ; `shared_index` et `config::load` ne prennent que leur propre cache). Ne jamais prendre `store_lock` en tenant
   `INDEX_CACHE` ou `CONFIG_CACHE`. Les deux caches se prennent le temps de comparer ou de remplacer une entrée, jamais pendant la lecture du fichier
   (règle 3) : l'empreinte (date de modification + taille) est prise avant la lecture, donc une écriture concurrente est relue au prochain appel.
3. **Ne jamais dormir ni faire d'entrée-sortie en tenant un `Mutex` du noyau.** `throttle()` relâche `PACING` avant son `sleep` : un
   `while let` ou un `match` sur `pacing().…` le garderait pris pendant tout le corps (voir le commentaire dans `throttle`).
4. **`RATE_LIMIT_HOOK` reste pris pendant l'appel du rappel** : le rappel ne doit ni bloquer, ni appeler `set_rate_limit_hook`
   (deadlock). Celui de l'interface fait un `try_send`, rien d'autre.
5. **Le `Prefetch` ne prend qu'un verrou à la fois** (`slot`, `fails` ou `inflight`) : ne pas les imbriquer. `take_or_wait` attend un
   pré-téléchargement en cours par sondage (sommeil entre deux essais, aucun verrou tenu) ; le fil de pré-téléchargement dépose ses octets
   (`put`) AVANT de lever sa réservation (`end`), et lève toujours celle-ci, même sur panique.
6. **Un nouveau thread qui parle à l'interface passe par `Event`**, avec le helper de « Lancer un travail de fond dans l'interface » (ci-dessus). Le thread ne capture ni widget ni `Rc` (non `Send`).
7. **Un nouveau `static` ou `Mutex` global** s'ajoute à la table ci-dessus, avec son ordre vis-à-vis des autres verrous.
8. **Pauses vers Bandcamp** : la cadence des requêtes est appliquée à chaque requête ; les travaux de fond qui en enchaînent des
   centaines appellent `bandcamp::bulk_pause()` entre deux éléments. Pas de `sleep` propre à un module.
9. **Pas de fil par élément dans un travail de fond** : un travail qui enchaîne des centaines d'adresses charge dans son propre thread
   (`infocache::prefetch_now`), pas par `infocache::prefetch`, qui lance un fil et rend la main : les fils s'empileraient pendant une
   pause après un 429. `infocache::prefetch` et `refresh` sont plafonnés (`MAX_BACKGROUND_LOADS`) : au-delà, la demande est abandonnée.
