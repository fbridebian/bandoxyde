# Bandoxyde : consignes pour les agents de code

Lecteur Bandcamp pour Linux : client terminal `bandoxyde` et interface GTK4/libadwaita `bandoxyde-gtk`. Le noyau (crate `bandoxyde`,
`src/`) ne dépend pas de l'interface ; l'interface vit dans `src/bin/bandoxyde-gtk/`. La liste des modules est dans `ARCHITECTURE.md` :
mets-la à jour si tu ajoutes, renommes ou supprimes un module.

## Vérifier avant de rendre
    cargo fmt --check                            # style (rustfmt.toml : 140 colonnes) ; `cargo fmt` pour corriger
    cargo clippy --all-targets -- -D warnings    # aucun avertissement toléré : supprime le code mort, ne le masque pas (voir exceptions)
    cargo test                                   # sans réseau ; les tests `live_*` (`#[ignore]`) interrogent Bandcamp
    cargo test sequence                          # un seul module : le filtre porte sur le chemin du test (`sequence::tests::…`)
    cargo test --lib offline                     # noyau seul (crate `bandoxyde`) ; interface : `cargo test --bin bandoxyde-gtk filters`
    xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh   # test de fumée de l'interface

- Prérequis : Rust ≥ 1.89, en-têtes ALSA, GTK ≥ 4.12, libadwaita ≥ 1.4, libdbus, `pkg-config`. Sans l'interface :
  `--no-default-features` (le binaire GTK exige la feature `gui`, voir `Cargo.toml`).
- Les lints sont dans `Cargo.toml` (`[lints]`) et `clippy.toml` : `cargo clippy --all-targets` suffit, sans drapeau. `unsafe_code`, `clippy::unwrap_used`
  et `clippy::expect_used` sont refusés (permis dans les tests) : propage l'erreur avec `?` / `context`, ou reformule pour que le cas ne se présente pas.
- Seules exceptions : `#![allow(clippy::result_large_err)]` dans `lib.rs` (`ureq::Error` pèse ~270 octets et ce type vient de la dépendance),
  `#[allow(clippy::too_many_arguments)]` sur la boucle de lecture de `collection/workers.rs` et `#[allow(clippy::expect_used)]` sur les `Deref`
  de `DoneGuard` (`guard.rs`, état présent sauf pendant `drop`). N'en ajoute pas d'autre : corrige le code.
- Le projet ne contient aucun `unsafe` : le verrou inter-processus de `fsutil.rs` passe par `File::lock` de la bibliothèque standard.
  Ne réintroduis pas d'appel système direct (`extern "C"`) : cherche d'abord l'équivalent dans `std`.
- Ne modifie pas `Cargo.lock` à la main.
- Si l'environnement ne peut pas compiler (bibliothèques GTK absentes, pas de Rust), dis-le : ne présente pas un code non compilé
  comme vérifié. `cargo fmt --check` fonctionne sans compiler.

## Conventions
- Tout est en français : commentaires, doc comments, messages de l'interface (tutoiement), README. Typographie française (« », …).
- Ré-exports : `bandcamp/mod.rs` et `offline/mod.rs` listent **explicitement** leurs noms publics (`pub use http::{…};`). Nouvelle fonction ou
  nouveau type public dans `bandcamp/{http,parse}.rs` ou `offline/*.rs` : ajoute-le à cette liste (et au bloc `//!` du `mod.rs`), sinon il reste
  invisible hors du module. Un élément `pub(super)` s'importe par son chemin (`use super::index::save_index;`), sans `use super::*;`.
- Où est défini un nom de l'interface ? `prelude.rs` indique, à côté de chaque module, ses noms principaux ; sinon
  `grep -rn "fn nom\b" src/bin/bandoxyde-gtk` (les modules de `collection/` sont décrits dans `collection/mod.rs`).
- Dans le binaire GTK : `pub(crate)`, et `use crate::prelude::*;` (`prelude.rs` est la liste unique des imports communs). Un nouveau
  module = `mod x;` dans `main.rs` + `pub(crate) use crate::x::*;` dans `prelude.rs`, dans l'ordre alphabétique (rustfmt les trie).
- Identité du compte (cookie) : `identity(&state)` (`common.rs`) plutôt que `state.identity.borrow().clone()` écrit à la main. Heure Unix : `now_secs()`
  (noyau, `fsutil.rs`), pas de `SystemTime::now().duration_since(UNIX_EPOCH)` écrit à la main (seule exception : la graine aléatoire de
  `Player::new`, qui veut des nanosecondes).
- Erreurs : `anyhow`, affichées à l'utilisateur avec `err_text` (`common.rs`, = `format!("{e:#}")`) : `.map_err(err_text)`.
- Travail de fond qui n'envoie qu'un événement à la fin : `spawn_event(&ev_tx, move || -> Event { … })` (`common.rs`), pas de
  `thread::spawn` + `send_blocking` écrits à la main. Si le thread doit relâcher un verrou même en cas de panique : `DoneGuard`.
- Fermetures GTK : capture par `glib::clone!(#[strong] a, #[strong] b, move |…| …)` (syntaxe de glib ≥ 0.20 ; l'ancienne forme
  `@strong a => …` n'existe plus), jamais par un `let (a, b) = (a.clone(), b.clone());` avant la fermeture. `#[strong]` seulement : c'est un
  clone ordinaire, alors que `#[weak]` ignorerait la fermeture une fois le widget détruit. Dans une fonction qui reçoit `ui: &Ui`, on prend
  ce qu'il faut par `let Ui { a, b, .. } = ui.clone();`, puis `clone!` ou `move`. On ne capture que des variables possédées : pas de champ
  (`xv.loc` : lie-le d'abord à une variable) ni de référence (`ui: &Ui` : fais d'abord `let ui = ui.clone();`).
- `BANDOXYDE_DEBUG=1` active des traces de diagnostic (lecteur).
- Valeurs réglables (délais, plafonds, nombres de tentatives, tailles de cache) : une constante nommée dans le code, **jamais** recopiée en
  chiffres dans le README, `CLAUDE.md`, `ARCHITECTURE.md` ni dans un commentaire d'un autre endroit. Écris « voir `NOM` dans `fichier.rs` » :
  si la valeur change, la doc ne ment pas. Un chiffre qui découle d'une mesure (par exemple « ≈100 pages avant 429 ») reste permis, avec sa source.

## Carte rapide : besoin → fichier
| Besoin | Où |
|---|---|
| Boutons de l'en-tête du lecteur (♥, +, téléchargement) | `info_header.rs` : `sync_header_buttons` |
| Widgets d'une page ou de la fenêtre | `ui.rs` (`Ui::build`, `build_*`), un module par page (`collection/`, `explorer.rs`, `local_page.rs`, `playlists_page.rs`, `local_playlists.rs`) |
| Câblage des signaux, raccourcis clavier, onglets Ctrl+1…6 | `wiring.rs` (`wire_*`, `TABS`, `tab_fields`) ; appels dans `main.rs` |
| Chargement en arrière-plan déclenché par l'interface | `actions.rs` (`make_*`, `Actions::new`) |
| Messages du thread audio ou des tâches de fond | `events.rs` (`Cmd` / `Event`) ; `handlers/` (`handle_event` aiguille) |
| Téléchargements mp3 (album, lot, liste de la Collection ou de l'Explorer, playlist, dossier) | `downloads.rs` ; liste d'albums d'une playlist : `local::album_urls`, `Playlist::album_urls` |
| Menu contextuel des lignes (clic droit, ⋮), ♥ | `list_menu.rs` |
| Onglet Playlists (playlists locales + du compte, sélecteur de sources) ; actions des playlists locales (renommer, supprimer, déplacer, retirer) | `playlists_page.rs` (lignes, filtre, `PlaylistView::replace_local` / `replace_online`) ; `local_playlists.rs` (`handle_local_action`) ; lecture du fichier : `actions.rs` (`make_rebuild_playlists`) |
| Filtres texte / lieu / tag ; lecture des lieux et tags en fond | `collection/filters.rs` ; `collection/workers.rs` |
| Regroupement par artiste | `collection/tree.rs` |
| Pochettes (textures, échecs, cache disque) | `cover_cache.rs` ; noyau : `covers.rs` |
| Lecture, file, ordre aléatoire / répétition | `player.rs`, `requests.rs` (demandes de lecture, testées sans audio), `sequence.rs` (noyau) ; thread audio : `audio.rs` ; MPRIS : `mpris.rs` |
| Réseau Bandcamp : requêtes / analyse des pages | `bandcamp/http.rs` / `bandcamp/parse.rs` |
| Albums téléchargés (disque, index) | `offline/` |
| Sous-commandes du client terminal | `main.rs` (racine de `src/`) |
| Threads, verrous, ordre des verrous | `THREADS.md` |

## Interface GTK : où toucher, et les pièges
- `ui.rs` : widgets et état partagé `Ui` (construction seulement, aucun câblage). `wiring.rs` : une fonction `wire_*` par groupe
  de widgets. `events.rs` : `Cmd` (vers le thread audio) et `Event` (vers l'interface). `handlers/` : un gestionnaire par thème
  d'événement. `actions.rs` : chargements en arrière-plan (une fonction `make_*` par action, assemblées par `Actions::new`). Une page par module (`collection/`, `local_page.rs`, `explorer.rs`…).
- Fonctions de construction ou de câblage : une par groupe de widgets, petites (`build_header`, `build_player_bar`, `wire_explorer_filters`…).
  Ne regrossis pas `Ui::build` ni les `wire_*` : ajoute une fonction.
- Logique pure de l'interface (filtres, regroupement) : fonctions sans GTK (`entry_matches`, `group_by_artist`), testées dans le même fichier.
- **Ne jamais bloquer le fil GTK** (réseau, disque, trousseau D-Bus) : `thread::spawn`, puis le résultat revient par
  `ev_tx.send_blocking(Event::…)` (depuis un thread) ou `try_send` (depuis le fil GTK), et se traite dans `handlers/`.
- **Thread de fond qui relâche un verrou** (`downloading`, `syncing`, `busy`) : l'événement de fin doit partir même en cas de panique, sinon
  l'interface reste bloquée jusqu'au redémarrage. Crée dans le thread une `DoneGuard` (`guard.rs`) avec l'état d'échec, remplace-le par
  le résultat (`*garde = résultat`) et ne renvoie pas toi-même l'événement de fin : la garde l'envoie à sa destruction.
- Nouvel événement : variante dans `events.rs` **et** ligne dans le `match` exhaustif de `handlers::handle_event`, sinon ça ne compile pas.
- Le `Player` (rodio) n'est pas `Send` : il vit dans le thread audio (`audio.rs`) ; l'interface lui parle par `Cmd` / `Event`.
- **Téléchargements** : tout est dans `downloads.rs` (album seul : `download_page`, qui demande confirmation s'il est déjà téléchargé ; lot : `confirm_batch_download`, point d'entrée unique avec confirmation, pour les albums d'un artiste, la liste affichée de la Collection, les résultats affichés de l'Explorer (`download_explorer_results`) ou une playlist ; choix du dossier). `Ui::downloading` est le verrou
  (un seul téléchargement à la fois) : pris par `try_lock`, relâché par le gestionnaire de `Event::BatchDone` (album seul et lot suivent le même chemin : `start_download`, `run_batch`, bandeau avec « Annuler »).
  Le dossier est toujours `config::download_dir()` : l'interface ne propose pas de dossier par téléchargement (la CLI accepte un
  argument `[dossier]`).
- État des boutons de l'en-tête du lecteur (♥ ou icône « possédé », « + », téléchargement) : un seul point d'entrée,
  `sync_header_buttons(ui)` dans `info_header.rs`. Rappelle-la après tout changement d'album affiché, de liste (souhaits,
  collection) ou de disque (téléchargement, suppression, autre dossier). Ne règle pas ces boutons à la main (`set_sensitive`,
  `set_wish_state`, `set_download_state` sont des détails internes de `info_header.rs`).

## Recettes
- **Nouvel événement** : variante dans `events.rs`, ligne dans le `match` de `handlers::handle_event`, traitement dans le fichier de `handlers/` du
  thème ; côté émetteur, `spawn_event`, `DoneGuard` (verrou à relâcher) ou `try_send` (depuis le fil GTK).
- **Nouvelle sous-commande du client terminal** : fonction `xxx_cmd` dans `src/main.rs`, branche dans le `match` de `main()`, ligne dans `USAGE`,
  et la liste de commandes du README (section « Compte Bandcamp en ligne de commande »). La logique réutilisable va dans le noyau, pas dans `main.rs`.
- **Nouvelle façon de lancer un téléchargement** (bouton, menu…) : appelle `download_page` (un album) ou `confirm_batch_download` (un lot : une
  petite fonction qui rassemble les adresses, comme `download_displayed` ou `download_explorer_results`). Ne réécris ni le verrou, ni la
  confirmation, ni le bandeau, ni le message de fin (`BatchSummary::message`) : un téléchargement doit se comporter pareil quel que soit
  le bouton, et le bouton « Annuler » du bandeau doit rester valable pour tous.
- **Nouvel onglet** : module de page (`build_xxx_page`) avec `mod x;` dans `main.rs` et sa ligne dans `prelude.rs` ; champ dans `Ui` et
  `view_stack.add_titled_with_icon` dans `Ui::build` ; entrée dans `TABS` et `tab_fields` (`wiring.rs`) ; fonction `wire_xxx` appelée depuis `main.rs`.
  Les raccourcis Ctrl+1…6 de `wire_shortcuts` ont leurs bornes écrites en dur (codes de touches 10 à 15, chiffres 1 à 6) : à étendre, et le
  tableau des raccourcis du README aussi.
- **Nouvelle fonction ou type public du noyau** : un `///` (une phrase sur le contrat) ; dans `bandcamp/` ou `offline/`, ajoute-le aussi à la liste
  `pub use` du `mod.rs`.

## Réseau et données
- Limitation de débit côté client (`MIN_REQ_INTERVAL` entre deux requêtes vers bandcamp.com et `RATE_LIMIT_WAIT` après un 429, dans
  `bandcamp/http.rs`) et pause `bandcamp::bulk_pause` (`BULK_PAUSE`, même fichier) entre deux éléments d'un travail de fond long (lot,
  pré-téléchargement, lectures de tags/lieux) : ne les contourne pas, et n'ajoute pas de pause propre à un module.
- Threads et verrous (qui possède quoi, ordre des verrous, règles) : `THREADS.md`, à relire avant d'ajouter un thread, un `Mutex` ou un `static`.
- Thread audio : il ne fait jamais de réseau ni de lecture de fichier. La logique des demandes de lecture est dans `requests.rs` (sans audio, testée
  avec un faux `Deck`) ; `Player` l'appelle par `drive`. Une demande de lecture (`Player::request_*`) dont les octets ne sont pas déjà en mémoire (pré-téléchargés) lance
  leur chargement (fichier ou réseau) dans un fil et rend la main ; `poll_load` rend le résultat. Ne rappelle pas `play_index` & co (API synchrone du client
  terminal) depuis le thread audio.
- Un fichier de la personne qu'on relit pour le modifier puis le réécrire (config, index) se lit par `fsutil::load_json_for_update` : un fichier
  illisible est mis de côté (`<nom>.corrupt-<date>`), jamais écrasé par un `unwrap_or_default()` suivi d'un `save`. `load_json` reste pour la
  simple consultation. Les playlists locales (`local.rs`) refusent de réécrire un fichier illisible.
- Pochettes en échec : cache négatif de durée `FAILED_RETRY_DELAY` dans `cover_cache.rs`, pour ne pas les retélécharger à chaque
  défilement. Ne le contourne pas en vidant `requested` ailleurs que dans `CoverCache`.
- Redirections HTTP : suivies à la main, adresse relative résolue par `join_location` (`bandcamp/http.rs`). Le cookie de compte n'est envoyé qu'aux domaines bandcamp.com. Les fichiers de configuration et de cache s'écrivent par
  `fsutil` (écriture atomique, droits 0600 ; `*_durable` avec `fsync` pour les données de la personne : playlists, index, réglages).
