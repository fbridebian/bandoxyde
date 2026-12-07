# Bandoxyde : consignes pour les agents de code

Lecteur Bandcamp pour Linux : client terminal `bandoxyde` et interface GTK4/libadwaita `bandoxyde-gtk`. Le noyau (crate `bandoxyde`,
`src/`) ne dépend pas de l'interface ; l'interface vit dans `src/bin/bandoxyde-gtk/`. La liste des modules est dans `ARCHITECTURE.md` :
mets-la à jour si tu ajoutes, renommes ou supprimes un module (`scripts/check-docs.sh` signale un module oublié).

## Livraison (prioritaire sur le reste du fichier)
- **Ne compile pas de ton côté** : ni `cargo build`, `cargo clippy`, `cargo test`, ni `make check` / `make smoke`. La personne compile et teste
  chez elle. Les seules vérifications à lancer sont celles qui ne compilent pas : `cargo fmt --check` (si `cargo` est présent) et
  `bash scripts/check-docs.sh`.
- **Livre les modifications sous forme d'un fichier `.patch`** (diff unifié, chemins `a/…` et `b/…`, applicable depuis la racine du projet par
  `git apply` ou `patch -p1`), et non en fichiers entiers. Nomme-le d'après le changement, mets-y aussi les mises à jour de documentation
  (`README.md`, `ARCHITECTURE.md`…) et vérifie qu'il s'applique avec `patch -p1 --dry-run`.
- Dis dans ta réponse que le code n'a pas été compilé : ne le présente pas comme vérifié.

## Vérifier avant de rendre
`make check` enchaîne les quatre premières lignes ci-dessous et `scripts/check-docs.sh` (voir le `Makefile` ; `make help`). C'est la liste
que **la personne** lance après avoir appliqué ton patch : toi, tu ne compiles pas (voir « Livraison »).
Lance seulement `cargo fmt --check` et `bash scripts/check-docs.sh` : ni l'un ni l'autre ne compile.

    cargo fmt --check                            # style (rustfmt.toml : 140 colonnes) ; `cargo fmt` pour corriger
    cargo clippy --all-targets -- -D warnings    # aucun avertissement toléré : supprime le code mort, ne le masque pas (voir exceptions)
    cargo test                                   # sans réseau ; les tests `reseau_*` (`#[ignore]`) interrogent Bandcamp
    cargo test sequence                          # un seul module : le filtre porte sur le chemin du test (`sequence::tests::…`)
    cargo test --lib offline                     # noyau seul (crate `bandoxyde`) ; interface : `cargo test --bin bandoxyde-gtk filters`
    bash scripts/check-docs.sh                   # doc ↔ code, sans compiler : constantes citées, modules, sous-commandes du CLI, tutoiement, taille des fichiers (avertissement)
    xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh   # test de fumée de l'interface (`make smoke`)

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
- Tu ne compiles pas (voir « Livraison ») : dis-le, ne présente pas un code non compilé comme vérifié. `cargo fmt --check` et
  `scripts/check-docs.sh` fonctionnent sans compiler. Pour la personne qui compile sans `rustup` (Rust versionné, `PATH`, première
  compilation longue) : `docs/ENVIRONNEMENT.md`.

## Conventions
- Tout est en français : commentaires, doc comments, messages de l'interface (tutoiement), README. Typographie française (« », …).
- **Langue cible : le français**, pour tout le projet (noms de tests compris). Aucun nouveau commentaire, message ni nom de test en anglais. Noms de tests : en français,
  en `snake_case` sans accents, qui disent le comportement attendu (`adresse_en_echec_bloquee_jusqu_a_la_fin_du_delai`). Les identifiants du code restent tels quels
  dans un nom de test (`find_local_track_avec_plusieurs_cles_d_index_par_album`, `https`, `cookie`). Un test qui interroge vraiment Bandcamp commence par `reseau_` et porte
  `#[ignore = "réseau : cargo test -- --ignored"]`.
- Ré-exports : `bandcamp/mod.rs` et `offline/mod.rs` listent **explicitement** leurs noms publics (`pub use http::{…};`). Nouvelle fonction ou
  nouveau type public dans `bandcamp/{http,kind,parse}.rs` ou `offline/*.rs` : ajoute-le à cette liste (et au bloc `//!` du `mod.rs`), sinon il reste
  invisible hors du module. Un élément `pub(super)` s'importe par son chemin (`use super::index::save_index;`), sans `use super::*;`.
- Où est défini un nom de l'interface ? `prelude.rs` indique, à côté de chaque module, ses noms principaux ; sinon
  `grep -rn "fn nom\b" src/bin/bandoxyde-gtk` (les modules de `collection/` sont décrits dans `collection/mod.rs`).
- Dans le binaire GTK : `pub(crate)`, et `use crate::prelude::*;` (`prelude.rs` est la liste unique des imports communs). Un nouveau
  module = `mod x;` dans `main.rs` + `pub(crate) use crate::x::*;` dans `prelude.rs`, dans l'ordre alphabétique (rustfmt les trie).
- Identité du compte (cookie) : `identity(&state)` (`common.rs`) plutôt que `state.identity.borrow().clone()` écrit à la main ; cookie et fan
  ensemble (requête authentifiée) : `session(&state)`, pas un `(identity(&state), state.fan.borrow().clone())` écrit à la main. Heure Unix : `now_secs()`
  (noyau, `fsutil.rs`), pas de `SystemTime::now().duration_since(UNIX_EPOCH)` écrit à la main (seule exception : la graine aléatoire de
  `Player::new`, qui veut des nanosecondes).
- Album déjà téléchargé : `offline::try_load_album_in_roots(url, &offline::offline_roots())` (noyau, `offline/albums.rs` ; il rend aussi la racine qui l'a fourni), jamais
  une boucle `for root in offline_roots()` écrite à la main : la règle « première racine qui contient l'album » reste à un seul endroit.
- Adresse « https seulement » (flux, pochettes, liens à ouvrir, pages distantes) : `bandcamp::is_https(url)` (`bandcamp/http.rs`), jamais un
  `starts_with("https://")` écrit à la main : la règle reste cherchable (`grep -rn is_https src`) et ne change qu'à un endroit. Seuls `join_location` (adresse
  absolue en `http://` ou `https://`) et `is_bandcamp_host` (qui lit le schéma pour en extraire l'hôte) lisent le préfixe eux-mêmes.
- Configuration dans le binaire GTK : `config::load()` n'est appelé qu'une fois, dans `main()` avant `app.run()` (aucune fenêtre n'existe encore) ; les
  pages reçoivent cette copie en paramètre (`cfg: &Config`, `Config::effective_download_dir`). Pas de `config::load()` ni de `config::download_dir()` dans un
  `build_*` ni dans un gestionnaire du fil GTK : un thread de fond les lit (`make_rebuild_albums`), le résultat revient par `Event`.
- Erreurs : `anyhow`, affichées à l'utilisateur avec `err_text` (`common.rs`, = `format!("{e:#}")`) : `.map_err(err_text)`.
- Boîte de confirmation (« Annuler » et une action) : `confirm_dialog(parent, titre, texte, libellé, apparence, action)` (`common.rs`) ; `action_dialog`
  quand la boîte porte un champ ou un autre gestionnaire (renommer). Pas de `adw::MessageDialog::builder()` recopié : « Annuler » y est déjà la
  réponse par défaut et de fermeture, l'action est `Destructive` pour une suppression, `Suggested` sinon.
- Travail de fond dans le binaire GTK : le fil principal ne bloque jamais, et chaque cas a son helper de `background.rs` (`spawn_event`,
  `spawn_events`, `spawn_guarded` / `DoneGuard`, `spawn_then`, `spawn_save`), jamais un `thread::spawn` écrit à la main (sauf les workers longs que `THREADS.md` énumère). Le choix du helper
  et les règles associées sont dans `THREADS.md`, section « Lancer un travail de fond dans l'interface ».
- Fermetures GTK : capture par `glib::clone!(#[strong] a, #[strong] b, move |…| …)` (syntaxe de glib ≥ 0.20 ; l'ancienne forme
  `@strong a => …` n'existe plus), jamais par un `let (a, b) = (a.clone(), b.clone());` avant la fermeture. `#[strong]` seulement : c'est un
  clone ordinaire, alors que `#[weak]` ignorerait la fermeture une fois le widget détruit. Dans une fonction qui reçoit `ui: &Ui`, on prend
  ce qu'il faut par `let Ui { a, b, .. } = ui.clone();`, puis `clone!` ou `move`. Les champs de `Ui` sont regroupés par page (`ui.queue`,
  `ui.pages`, `ui.playback`, `ui.explorer`, `ui.download`) : un champ de groupe se prend par un motif imbriqué, qui garde son nom court
  (`let Ui { queue: QueueView { list, .. }, pages: PageViews { col_view, .. }, ev_tx, .. } = ui.clone();`), et un nouveau champ va dans le
  groupe de sa page, pas directement dans `Ui`. On ne capture que des variables possédées : pas de champ
  (`explorer_view.loc` : lie-le d'abord à une variable) ni de référence (`ui: &Ui` : fais d'abord `let ui = ui.clone();`).
  Un paramètre reçu par référence (`&Rc<…>`) se possède donc par `let (a, b) = (a.clone(), b.clone());` avant la fermeture : c'est le seul
  cas où cette forme reste correcte (`#[strong]` sur une référence clonerait la référence, pas la valeur), avec un commentaire qui le dit.
  Les widgets de la barre du bas et du menu d'en-tête sont regroupés dans `ui.bar` (`PlayerBar`) et `ui.menu` (`HeaderMenu`) : on les prend
  de la même façon, `let PlayerBar { play_btn, .. } = ui.bar.as_ref().clone();` (variables possédées).
- `BANDOXYDE_DEBUG=1` active des traces de diagnostic (lecteur) : on les garde derrière `diag::debug_enabled()`. Tout message de diagnostic
  commence par son domaine entre crochets (`[audio]`, `[http]`, `[données]`…), voir `diag.rs`. Le noyau n'écrit sur stderr que par
  `diag::report("domaine", format_args!(…))` (pas d'`eprintln!` dans `src/` hors `cli/` et interface) : le préfixe est ajouté pour toi.
- Valeurs réglables (délais, plafonds, nombres de tentatives, tailles de cache) : une constante nommée dans le code, **jamais** recopiée en
  chiffres dans le README, `CLAUDE.md`, `ARCHITECTURE.md` ni dans un commentaire d'un autre endroit. Écris « voir `NOM` dans `fichier.rs` » :
  si la valeur change, la doc ne ment pas. Un chiffre qui découle d'une mesure (par exemple « ≈100 pages avant 429 ») reste permis, avec sa source.
- Taille des fichiers : un fichier `.rs` qui grossit trop devient un dossier (`x.rs` → `x/mod.rs` + sous-modules par rôle), pour rester simple à
  parcourir. Le seuil est la variable en tête de `scripts/check-docs.sh` (un avertissement, pas une erreur ; les `tests.rs` sont exemptés). Un
  découpage se fait **à comportement identique** : un renommage ou une extraction annexe peut l'accompagner, mais la description du patch les
  liste. Le `mod.rs` ré-exporte explicitement les noms publics
  (les chemins utilisés ailleurs ne changent pas) ; `ARCHITECTURE.md`, la carte ci-dessous et les autres pages qui citent l'ancien fichier sont
  mis à jour dans le même patch.

## Carte rapide : besoin → fichier
| Besoin | Où |
|---|---|
| Boutons de l'en-tête du lecteur (♥, +, téléchargement) | `info_header.rs` : `sync_header_buttons` |
| Widgets d'une page ou de la fenêtre | `ui/` (`mod.rs` : `Ui` et ses groupes `PageViews`, `PlaybackState`, `ExplorerState`, `DownloadState`, `Ui::build`, `build_pages`, `build_window` ; `header.rs`, `queue_page.rs`, `player_bar.rs` : `build_header`, `build_queue_page`, `build_player_bar`), un module par page (`collection/`, `explorer/`, `feed_page/`, `offline_page/`, `playlists_page/`, `local_playlists.rs`) |
| Câblage des signaux, raccourcis clavier, onglets Ctrl+1…7 | `wiring/` (`wire_*`, un fichier par thème ; `shortcuts.rs` : `show_tab`, `tab_fields`) ; appels dans `main.rs` |
| Chargement en arrière-plan déclenché par l'interface | `actions.rs` (`make_*`, `Actions::new`) |
| Messages du thread audio ou des tâches de fond | `events.rs` (`Cmd` / `Event`) ; `handlers/` (`handle_event` aiguille) |
| Téléchargements mp3 (album, lot, liste de la Collection ou de l'Explorer, playlist, dossier) | `downloads/` (`mod.rs` : points d'entrée et confirmations ; `batch.rs` : thread de fond et bilan) ; liste d'albums d'une playlist : `offline_playlists::album_urls`, `Playlist::album_urls` |
| Menu contextuel des lignes (clic droit, ⋮), ♥ ; menu des lignes de l'onglet Téléchargés (`make_offline_menu`) | `list_menu/` (`mod.rs` : `make_row_menu`, `make_offline_menu`, `toggle_wishlist`, `Menu` ; `remote.rs` et `downloaded.rs` : entrées des menus, avec `menu.item(…)`) |
| Onglet Playlists (playlists locales + du compte, sélecteur de sources) ; actions des playlists locales (renommer, supprimer, déplacer, retirer, ajouter à une playlist : `run_local`, `add_local_popover`) | `playlists_page/` (`mod.rs` : `PlaylistView::replace_local` / `replace_online` ; `page.rs` : construction, filtre ; `rows.rs` : lignes et actions de leurs boutons) ; `local_playlists.rs` (`handle_local_action`) ; lecture du fichier : `actions.rs` (`make_rebuild_playlists`), résultat : `Event::LocalPlaylists` |
| Onglet Flux (flux du compte : sorties, suggestions ; lecture seule) | `feed_page/` (`mod.rs` : `FeedView` ; `filter.rs` : filtre ; les lignes sont celles de l'Explorer : `build_result_factory`, `explorer/result_rows.rs`), `wiring/feed.rs`, lecture : `actions.rs` (`make_request_feed`) → `Event::Feed` ; noyau : `feed.rs` (analyse d'un point d'accès non documenté, testée sur `tests/fixtures/feed_suggestions.json`), `bandoxyde feed --raw` |
| Filtres texte / lieu / tag ; lecture des lieux et tags en fond (Collection, Souhaits et Flux : mêmes lecteurs, même table) | `collection/filters.rs` ; `collection/workers.rs` ; Flux : `feed_page/filter.rs` |
| Regroupement par artiste | `collection/tree.rs` |
| Pochettes (textures, échecs, cache disque) | `cover_cache.rs` ; noyau : `covers.rs` |
| Lecture, file, ordre aléatoire / répétition | `player/` (`mod.rs` : `Player` ; `playback.rs` : `Playback`, gapless ; `prefetch.rs` : pré-téléchargement), `requests.rs` (demandes de lecture, testées sans audio), `sequence.rs` (noyau) ; thread audio : `audio.rs` ; MPRIS : `mpris.rs` |
| Réseau Bandcamp : requêtes / analyse des pages | `bandcamp/http.rs` / `bandcamp/parse/` (`tralbum.rs`, `page_meta.rs`, `dates.rs`) |
| Albums téléchargés (disque, index, tailles, pistes attendues) ; onglet Téléchargés (liste, tri, dossier, pastille « Incomplet ») | `offline/` ; `offline_page/` (`mod.rs` : vue et filtre ; `rows.rs` : lignes ; `folders.rs` : actions sur les dossiers) |
| Sous-commandes du client terminal | `main.rs` (`USAGE` et aiguillage) ; `cli/` (une sous-commande par fichier ; `cli/args.rs` : `has_flag`, `flag_number`) |
| Threads, verrous, ordre des verrous | `THREADS.md` |
| Boîte de dialogue de confirmation (suppression, retéléchargement, déconnexion) ; renommage d'une playlist | `common.rs` (`confirm_dialog`, `action_dialog`) ; `local_playlists.rs` (`rename_playlist_dialog`) |
| Ajout fréquent pas à pas (événement, sous-commande, onglet, téléchargement) | `docs/RECETTES.md` |
| Compiler sans `rustup`, première compilation, test de fumée | `docs/ENVIRONNEMENT.md` |
| Vérifier que la doc dit vrai (sans compiler) | `scripts/check-docs.sh` |
| Points à corriger issus de l'audit (état, dépendances entre eux) | `docs/AUDIT.md` |

## Interface GTK, recettes, environnement : documents à part
Ces trois sujets ont leur page, à lire **quand tu touches à ce domaine** (pas besoin de tout lire avant de commencer) :
- `docs/INTERFACE-GTK.md` : où toucher dans l'interface (`ui/`, `wiring/`, `events.rs`, `handlers/`, `actions.rs`), ne jamais bloquer le fil GTK,
  `DoneGuard`, téléchargements (`downloads/`), boutons de l'en-tête (`sync_header_buttons`), taille minimale de la fenêtre.
- `docs/RECETTES.md` : nouvel événement, nouvelle sous-commande du client terminal, nouveau téléchargement, nouvel onglet, nouvelle API publique du noyau.
- `docs/ENVIRONNEMENT.md` : compiler sans `rustup` (Rust versionné des dépôts, `PATH`), durée de la première compilation, test de fumée, mesures.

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
  simple consultation. Les playlists locales (`offline_playlists/`) refusent de réécrire un fichier illisible.
- Un fichier qui peut venir d'un dossier partagé (NAS) ou d'un `album.json` : pochette locale, piste locale, `album.json` lui-même. On le lit par
  `fsutil::read_file_in` (confiné aux dossiers connus, liens symboliques résolus) ou `fsutil::read_file_capped` (fichier ordinaire, plafonné), jamais par
  un `std::fs::read` : un lien vers `/dev/zero` ou un tube bloquerait ou saturerait la mémoire. Une tranche d'octets sur des données externes
  (`&b[8..12]`, `&s[..n]`) se prend par `get(..)` ou se ramène à une limite de caractère, pour ne pas paniquer.
- Pochettes en échec : cache négatif de durée `FAILED_RETRY_DELAY` dans `cover_cache.rs`, pour ne pas les retélécharger à chaque
  défilement. Ne le contourne pas en vidant `requested` ailleurs que dans `CoverCache`.
- Redirections HTTP : suivies à la main, adresse relative résolue par `join_location` (`bandcamp/http.rs`). Le cookie de compte n'est envoyé qu'aux domaines bandcamp.com. Les fichiers de configuration et de cache s'écrivent par
  `fsutil` (écriture atomique, droits 0600 ; `*_durable` avec `fsync` pour les données de la personne : playlists, index, réglages).
