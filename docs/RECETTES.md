# Recettes

Marches à suivre pour les ajouts fréquents (événement, sous-commande, téléchargement, onglet, API publique). Conventions générales :
`CLAUDE.md` ; pièges de l'interface : `docs/INTERFACE-GTK.md`.

- **Nouvel événement** : variante dans `events.rs`, ligne dans le `match` de `handlers::handle_event`, traitement dans le fichier de `handlers/` du
  thème ; côté émetteur, le helper de `THREADS.md` (« Lancer un travail de fond dans l'interface ») ou `try_send` (depuis le fil GTK). Si une réponse périmée doit être
  écartée (deux demandes proches), mets un numéro de génération dans l'événement et compare-le dans le gestionnaire (`Event::LocalPlaylists`).
- **Nouvelle sous-commande du client terminal** : fonction `xxx_cmd` dans le fichier de `src/cli/` du bon thème (ré-exportée par `cli/mod.rs`), branche dans le `match` de `main()` (`src/main.rs`),
  ligne dans `USAGE`, et la liste de commandes du README (section « Compte Bandcamp en ligne de commande »). Les options se lisent avec `has_flag` /
  `flag_number` (`cli/args.rs`) ; un argument obligatoire, par `required_arg(&args, 1, "nom")` (`main.rs`) : son message d'usage est la ligne de `USAGE`, à ne pas récrire. La logique réutilisable va dans le noyau, pas dans `cli/`.
- **Nouvelle façon de lancer un téléchargement** (bouton, menu…) : appelle `download_page` (un album) ou `confirm_batch_download` (un lot : une
  petite fonction qui rassemble les adresses, comme `download_displayed` ou `download_explorer_results`). Ne réécris ni le verrou, ni la
  confirmation, ni le bandeau, ni le message de fin (`BatchSummary::message`) : un téléchargement doit se comporter pareil quel que soit
  le bouton, et le bouton « Annuler » du bandeau doit rester valable pour tous.
- **Nouvel onglet** : module de page (`build_xxx_page`) avec `mod x;` dans `main.rs` et sa ligne dans `prelude.rs` ; champ de `PageViews` (`ui/mod.rs`, rempli par `build_pages`) et
  `view_stack.add_titled_with_icon` dans `Ui::build`, avec une constante `TAB_…` dans `tabs.rs` pour son nom ; entrée dans `tab_fields` (`wiring/shortcuts.rs`) ; fonction `wire_xxx` appelée depuis `main.rs`.
  Les raccourcis Ctrl+1… suivent l'ordre de la pile (`show_tab`), sans rien à étendre jusqu'à `MAX_TAB_SHORTCUTS` onglets ; mets à jour la
  fenêtre des raccourcis (`dialogs.rs`) et le tableau des raccourcis du README (Ctrl+1 … Ctrl+N). Un huitième onglet élargit aussi le sélecteur : revois
  `ICONS_ONLY_BELOW` (`tabs.rs`) et la largeur par défaut de la fenêtre (`build_window`).
- **Nouvelle fonction ou type public du noyau** : un `///` (une phrase sur le contrat) ; dans `bandcamp/` ou `offline/`, ajoute-le aussi à la liste
  `pub use` du `mod.rs`.
