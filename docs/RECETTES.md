# Recettes

Marches à suivre pour les ajouts fréquents (événement, sous-commande, téléchargement, onglet, API publique). Conventions générales :
`CLAUDE.md` ; pièges de l'interface : `docs/INTERFACE-GTK.md`.

- **Nouvel événement** : variante dans `events.rs`, ligne dans le `match` de `handlers::handle_event`, traitement dans le fichier de `handlers/` du
  thème ; côté émetteur, `spawn_event`, `DoneGuard` (verrou à relâcher) ou `try_send` (depuis le fil GTK). Si une réponse périmée doit être
  écartée (deux demandes proches), mets un numéro de génération dans l'événement et compare-le dans le gestionnaire (`Event::LocalPlaylists`).
- **Nouvelle sous-commande du client terminal** : fonction `xxx_cmd` dans le fichier de `src/cli/` du bon thème (ré-exportée par `cli/mod.rs`), branche dans le `match` de `main()` (`src/main.rs`),
  ligne dans `USAGE`, et la liste de commandes du README (section « Compte Bandcamp en ligne de commande »). Les options se lisent avec `has_flag` /
  `flag_number` (`cli/args.rs`). La logique réutilisable va dans le noyau, pas dans `cli/`.
- **Nouvelle façon de lancer un téléchargement** (bouton, menu…) : appelle `download_page` (un album) ou `confirm_batch_download` (un lot : une
  petite fonction qui rassemble les adresses, comme `download_displayed` ou `download_explorer_results`). Ne réécris ni le verrou, ni la
  confirmation, ni le bandeau, ni le message de fin (`BatchSummary::message`) : un téléchargement doit se comporter pareil quel que soit
  le bouton, et le bouton « Annuler » du bandeau doit rester valable pour tous.
- **Nouvel onglet** : module de page (`build_xxx_page`) avec `mod x;` dans `main.rs` et sa ligne dans `prelude.rs` ; champ dans `Ui` et
  `view_stack.add_titled_with_icon` dans `Ui::build` ; entrée dans `TABS` et `tab_fields` (`wiring/shortcuts.rs`) ; fonction `wire_xxx` appelée depuis `main.rs`.
  Les raccourcis Ctrl+1…7 de `wire_shortcuts` ont leurs bornes écrites en dur (codes de touches 10 à 16, chiffres 1 à 7) : à étendre, ainsi que
  la fenêtre des raccourcis (`dialogs.rs`) et le tableau des raccourcis du README. Un huitième onglet élargit aussi le sélecteur : revois
  `ICONS_ONLY_BELOW` (`tabs.rs`) et la largeur par défaut de la fenêtre (`build_window`).
- **Nouvelle fonction ou type public du noyau** : un `///` (une phrase sur le contrat) ; dans `bandcamp/` ou `offline/`, ajoute-le aussi à la liste
  `pub use` du `mod.rs`.
