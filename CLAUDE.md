# Bandoxyde : consignes pour les agents de code

Lecteur Bandcamp pour Linux : client terminal `bandoxyde` et interface GTK4/libadwaita `bandoxyde-gtk`. Le noyau (crate `bandoxyde`,
`src/`) ne dépend pas de l'interface ; l'interface vit dans `src/bin/bandoxyde-gtk/`. La liste des modules est dans le README, section
« Architecture » : mets-la à jour si tu ajoutes, renommes ou supprimes un module.

## Vérifier avant de rendre
    cargo fmt --check                            # style (rustfmt.toml : 140 colonnes) ; `cargo fmt` pour corriger
    cargo clippy --all-targets -- -D warnings    # aucun avertissement toléré : supprime le code mort, ne le masque pas (voir exceptions)
    cargo test                                   # sans réseau ; les tests `live_*` (`#[ignore]`) interrogent Bandcamp
    xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh   # test de fumée de l'interface

- Prérequis : Rust ≥ 1.88, en-têtes ALSA, GTK ≥ 4.12, libadwaita ≥ 1.4, libdbus, `pkg-config`. Sans l'interface :
  `--no-default-features` (le binaire GTK exige la feature `gui`, voir `Cargo.toml`).
- Seules exceptions aux avertissements : `#![allow(clippy::result_large_err)]` dans `lib.rs` (`ureq::Error` pèse ~270 octets et ce type vient de la
  dépendance) et `#[allow(clippy::too_many_arguments)]` sur la boucle de lecture de `collection/workers.rs`. N'en ajoute pas d'autre : corrige le code.
- Ne modifie pas `Cargo.lock` à la main.
- Si l'environnement ne peut pas compiler (bibliothèques GTK absentes, pas de Rust), dis-le : ne présente pas un code non compilé
  comme vérifié. `cargo fmt --check` fonctionne sans compiler.

## Conventions
- Tout est en français : commentaires, doc comments, messages de l'interface (tutoiement), README. Typographie française (« », …).
- Dans le binaire GTK : `pub(crate)`, et `use crate::prelude::*;` (`prelude.rs` est la liste unique des imports communs). Un nouveau
  module = `mod x;` dans `main.rs` + `pub(crate) use crate::x::*;` dans `prelude.rs`, dans l'ordre alphabétique (rustfmt les trie).
- Identité du compte (cookie) : `identity(&state)` (`common.rs`) plutôt que `state.identity.borrow().clone()` écrit à la main (reste à convertir : `lists.rs`, `list_menu.rs`). Heure Unix : `now_secs()`
  (noyau, `fsutil.rs`), pas de `SystemTime::now().duration_since(UNIX_EPOCH)` écrit à la main.
- Erreurs : `anyhow`, affichées à l'utilisateur avec `err_text` (`common.rs`, = `format!("{e:#}")`) : `.map_err(err_text)`.
- Travail de fond qui n'envoie qu'un événement à la fin : `spawn_event(&ev_tx, move || -> Event { … })` (`common.rs`), pas de
  `thread::spawn` + `send_blocking` écrits à la main. Si le thread doit relâcher un verrou même en cas de panique : `DoneGuard`.
- Fermetures GTK : capture par `glib::clone!(@strong a, @strong b => move |…| …)` (syntaxe de glib 0.19 ; le `#[strong]` est celui de
  glib ≥ 0.20), jamais par un `let (a, b) = (a.clone(), b.clone());` avant la fermeture. `@strong` seulement : c'est un clone ordinaire,
  alors que `@weak` ignorerait la fermeture une fois le widget détruit. Dans une fonction qui reçoit `ui: &Ui`, on prend ce qu'il faut par
  `let Ui { a, b, .. } = ui.clone();`, puis `clone!` ou `move`. `clone!` ne prend que des variables possédées : pas de champ
  (`xv.loc` : lie-le d'abord à une variable) ni de référence (`ui: &Ui` : fais d'abord `let ui = ui.clone();`).
- `BANDOXYDE_DEBUG=1` active des traces de diagnostic (lecteur).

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
- **Téléchargements** : tout est dans `downloads.rs` (album seul, lot, choix du dossier). `Ui::downloading` est le verrou
  (un seul téléchargement à la fois) : pris par `try_lock`, relâché par le gestionnaire de `Event::DownloadDone` / `Event::BatchDone`.
  Le dossier est toujours `config::download_dir()` : l'interface ne propose pas de dossier par téléchargement (la CLI accepte un
  argument `[dossier]`).
- État des boutons de l'en-tête du lecteur (♥ ou icône « possédé », « + », téléchargement) : un seul point d'entrée,
  `sync_header_buttons(ui)` dans `info_header.rs`. Rappelle-la après tout changement d'album affiché, de liste (souhaits,
  collection) ou de disque (téléchargement, suppression, autre dossier). Ne règle pas ces boutons à la main (`set_sensitive`,
  `set_wish_state`, `set_download_state` sont des détails internes de `info_header.rs`).

## Réseau et données
- Limitation de débit côté client (300 ms minimum entre deux requêtes vers bandcamp.com, attente après un 429) et 1 s entre deux
  albums d'un lot : ne les contourne pas.
- Pochettes en échec : cache négatif de 5 minutes dans `cover_cache.rs` (`FAILED_RETRY_DELAY`), pour ne pas les retélécharger à chaque
  défilement. Ne le contourne pas en vidant `requested` ailleurs que dans `CoverCache`.
- Le cookie de compte n'est envoyé qu'aux domaines bandcamp.com. Les fichiers de configuration et de cache s'écrivent par
  `fsutil` (écriture atomique, droits 0600).
