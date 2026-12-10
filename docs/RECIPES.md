# Recipes

Step-by-step procedures for frequent additions (event, subcommand, download, tab, public API). General conventions:
`CLAUDE.md`; interface pitfalls: `docs/INTERFACE-GTK.md`.

- **New event**: variant in `events.rs`, line in the `match` of `handlers::handle_event`, handling in the `handlers/` file of the
  theme; on the sender side, the helper from `THREADS.md` (“Launching background work in the interface”) or `try_send` (from the GTK thread). If a stale response must be
  dropped (two close requests), put a generation number in the event and compare it in the handler (`Event::LocalPlaylists`).
- **New terminal client subcommand**: an `xxx_cmd` function in the `src/cli/` file of the right theme (re-exported by `cli/mod.rs`), a branch in the `match` of `main()` (`src/main.rs`),
  a line in `USAGE`, and the README's command list (section “Bandcamp account on the command line”). Options are read with `has_flag` /
  `flag_number` (`cli/args.rs`); a required argument, with `required_arg(&args, 1, "name")` (`main.rs`): its usage message is the `USAGE` line, not to be rewritten. Reusable logic goes in the core, not in `cli/`.
- **New way to start a download** (button, menu…): call `download_page` (one album) or `confirm_batch_download` (a batch: a
  small function that gathers the addresses, like `download_displayed` or `download_explorer_results`). Do not rewrite the lock, the
  confirmation, the banner or the end message (`BatchSummary::message`): a download must behave the same whatever
  the button, and the banner's “Cancel” button must stay valid for all of them.
- **New tab**: a page module (`build_xxx_page`) with `mod x;` in `main.rs` and its line in `prelude.rs`; a `PageViews` field (`ui/mod.rs`, filled by `build_pages`) and
  `view_stack.add_titled_with_icon` in `Ui::build`, with a `TAB_…` constant in `tabs.rs` for its name; an entry in `tab_fields` (`wiring/shortcuts.rs`); a `wire_xxx` function called from `main.rs`.
  The Ctrl+1… shortcuts follow the stack order (`show_tab`), with nothing to extend up to `MAX_TAB_SHORTCUTS` tabs; update the
  shortcuts window (`dialogs.rs`) and the README's shortcuts table (Ctrl+1 … Ctrl+N). An eighth tab also widens the switcher: review
  `ICONS_ONLY_BELOW` (`tabs.rs`) and the window's default width (`build_window`).
- **New public function or type of the core**: a `///` (one sentence on the contract); in `bandcamp/` or `offline/`, also add it to the
  `pub use` list of the `mod.rs`.
