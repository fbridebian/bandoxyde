//! Local playlists: actions of their rows in the Playlists tab (download their albums, rename, delete, move a
//! playlist or one of its entries, remove an entry) and adding to a playlist. The rows (`playlists_page/rows.rs`) only carry one
//! GIO action with a name or a (playlist, address) pair as parameter; they produce a `LocalAction`, run here
//! (`handle_local_action`). `run_local` launches any operation on the playlists file; `add_local_popover` (“+”, row
//! menus) and `add_local_popover_multi` (several pages at once) choose the playlist that receives albums.

use crate::prelude::*;

/// What can be asked of a local playlist or one of its entries (entries are identified by their address).
#[derive(Clone)]
pub(crate) enum LocalAction {
    /// Downloads the playlist's albums (name).
    Download(String),
    /// Opens the “Rename” dialog (current name).
    Rename(String),
    /// Deletes the playlist (name).
    Delete(String),
    /// Moves the playlist (name) up or down in the list of local playlists.
    MovePlaylist(String, offline_playlists::MoveDir),
    /// Moves an entry up or down in its playlist.
    MoveEntry { playlist: String, url: String, dir: offline_playlists::MoveDir },
    /// Removes an entry from its playlist.
    RemoveEntry { playlist: String, url: String },
}

/// Executor of `LocalAction`s, set afterwards by `wire_playlists` (it needs the `Actions`, built after the page).
pub(crate) type LocalActionHook = Rc<RefCell<Option<Rc<dyn Fn(LocalAction)>>>>;

/// Runs `action`. `download_local`: download of the albums of a local playlist (`Actions::download_local`). Operations on
/// the JSON file go through `run_local` (background thread); only a success re-reads the playlists (see `Event::Local`).
pub(crate) fn handle_local_action(ui: &Ui, download_local: &Rc<dyn Fn(String, Vec<String>)>, action: LocalAction) {
    let ev_tx = &ui.ev_tx;
    match action {
        LocalAction::Download(name) => {
            let albums = ui.pages.pl_view.local_albums(&name).unwrap_or_default();
            download_local(name, albums);
        }
        LocalAction::Rename(old) => rename_playlist_dialog(&ui.window, ev_tx, &old),
        LocalAction::Delete(name) => run_local(
            ev_tx,
            glib::clone!(
                #[strong]
                name,
                move || offline_playlists::remove_playlist(&name)
            ),
            move |removed| {
                if removed {
                    format!("Playlist “{name}” deleted")
                } else {
                    format!("Playlist “{name}” not found: list refreshed")
                }
            },
        ),
        LocalAction::MovePlaylist(name, dir) => {
            let moved = match dir {
                offline_playlists::MoveDir::Up => "moved up",
                offline_playlists::MoveDir::Down => "moved down",
            };
            run_local(
                ev_tx,
                glib::clone!(
                    #[strong]
                    name,
                    move || offline_playlists::move_playlist(&name, dir)
                ),
                move |pos| {
                    if pos.is_some() {
                        format!("“{name}” {moved}")
                    } else {
                        format!("Playlist “{name}” not found: list refreshed")
                    }
                },
            );
        }
        LocalAction::MoveEntry { playlist, url, dir } => {
            let moved = match dir {
                offline_playlists::MoveDir::Up => "Entry moved up",
                offline_playlists::MoveDir::Down => "Entry moved down",
            };
            run_local(
                ev_tx,
                move || offline_playlists::move_entry(&playlist, &url, dir),
                move |pos| {
                    if pos.is_some() {
                        moved.to_string()
                    } else {
                        "Entry not found: list refreshed".to_string()
                    }
                },
            );
        }
        LocalAction::RemoveEntry { playlist, url } => run_local(
            ev_tx,
            glib::clone!(
                #[strong]
                playlist,
                move || offline_playlists::remove_entry(&playlist, &url)
            ),
            move |removed| {
                if removed {
                    format!("Removed from “{playlist}”")
                } else {
                    "Entry not found: list refreshed".to_string()
                }
            },
        ),
    }
}

/// “Rename” dialog of a local playlist.
fn rename_playlist_dialog(window: &adw::ApplicationWindow, ev_tx: &async_channel::Sender<Event>, old: &str) {
    let entry = gtk::Entry::builder().placeholder_text("New name").text(old).build();
    let d = action_dialog(&format!("Rename “{old}”"), "", "Rename", adw::ResponseAppearance::Suggested);
    d.set_extra_child(Some(&entry));
    d.set_default_response(Some(RESP_CONFIRM)); // Enter confirms the typed name (the other dialogs have “Cancel” as default)
    let old = old.to_string();
    d.connect_response(
        None,
        glib::clone!(
            #[strong]
            ev_tx,
            move |_, r| {
                if r != RESP_CONFIRM {
                    return;
                }
                let new = entry.text().trim().to_string();
                if new.is_empty() {
                    return;
                }
                run_local(
                    &ev_tx,
                    glib::clone!(
                        #[strong]
                        old,
                        #[strong]
                        new,
                        move || offline_playlists::rename(&old, &new)
                    ),
                    move |()| format!("Playlist renamed to “{new}”"),
                );
            }
        ),
    );
    d.present(Some(window));
}

/// Runs an operation on the local playlist files (`op`: read, lock, write) in a thread, so as to
/// never block the window on a slow disk, then sends the result to the interface. `done` builds the success message
/// from what `op` returns (e.g. “not found” when nothing was found to modify).
/// Only a success re-reads the playlists (see `Event::Local`): a “not found” message is one, to redisplay the real state.
pub(crate) fn run_local<T: Send + 'static>(
    ev_tx: &async_channel::Sender<Event>,
    op: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    done: impl FnOnce(T) -> String + Send + 'static,
) {
    spawn_event(ev_tx, move || Event::Local(op().map(done).map_err(err_text)));
}

/// “Add to a local playlist” popover: choose an existing playlist or
/// create one (field), then add in the background (the page is re-read for the preview). It detaches itself from `parent` when closed
/// (`unparent_when_closed`): the caller only has to `popup()` it.
pub(crate) fn add_local_popover(parent: &gtk::Button, url: String, ev_tx: async_channel::Sender<Event>, state: Rc<State>) -> gtk::Popover {
    let label = url.clone();
    add_local_popover_multi(parent, vec![url], &label, ev_tx, state)
}

/// Same popover for several pages at once (all of an artist's albums); `label` describes what will be added.
pub(crate) fn add_local_popover_multi(
    parent: &gtk::Button,
    urls: Vec<String>,
    label: &str,
    ev_tx: async_channel::Sender<Event>,
    state: Rc<State>,
) -> gtk::Popover {
    let pop = gtk::Popover::new();
    pop.set_parent(parent);
    pop.set_autohide(true);
    // Detached from the button when closed, whoever the caller: otherwise each opening would leave one more attached.
    unparent_when_closed(&pop);

    let title = gtk::Label::builder().xalign(0.0).build();
    title.add_css_class("heading");
    title.set_label("Add to a local playlist");
    let url_lbl = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
    url_lbl.add_css_class("dim-label");
    url_lbl.add_css_class("caption");
    url_lbl.set_label(label);
    url_lbl.set_tooltip_text(Some(label));

    // Existing playlists: read in a thread, the list fills as soon as the file is read (a few ms).
    let model = gtk::StringList::new(&[]);
    let combo = adw::ComboRow::builder().title("Existing playlist").model(&model).build();
    {
        spawn_then(
            || offline_playlists::load().map(|db| db.playlists.into_iter().map(|p| p.name).collect::<Vec<String>>()).unwrap_or_default(),
            glib::clone!(
                #[strong]
                model,
                #[strong]
                combo,
                move |names: Option<Vec<String>>| {
                    let Some(names) = names else { return };
                    let strs: Vec<&str> = names.iter().map(String::as_str).collect();
                    model.splice(0, 0, &strs);
                    if !names.is_empty() {
                        combo.set_selected(0);
                    }
                }
            ),
        );
    }
    let new_entry = gtk::Entry::builder().placeholder_text("…or new name").width_request(170).build();
    let new_row = adw::ActionRow::builder().title("New playlist").build();
    new_row.add_suffix(&new_entry);
    let rows = gtk::ListBox::new();
    rows.add_css_class("boxed-list");
    rows.set_selection_mode(gtk::SelectionMode::None);
    rows.append(&combo);
    rows.append(&new_row);

    let add_btn = gtk::Button::with_label("Add");
    add_btn.add_css_class("suggested-action");
    add_btn.add_css_class("pill");
    let btn_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    btn_row.set_halign(gtk::Align::End);
    btn_row.append(&add_btn);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&title);
    content.append(&url_lbl);
    content.append(&rows);
    content.append(&btn_row);
    pop.set_child(Some(&content));

    add_btn.connect_clicked(glib::clone!(
        #[strong]
        pop,
        move |_| {
            pop.popdown();
            let typed = new_entry.text().trim().to_string();
            let name = if !typed.is_empty() {
                typed
            } else {
                let Some(selected) = model.string(combo.selected()) else {
                    let _ = ev_tx.try_send(Event::Local(Err("Choose a playlist or a new name.".to_string())));
                    return;
                };
                selected.to_string()
            };
            let identity = identity(&state);
            let urls2 = urls.clone();
            spawn_event(&ev_tx, move || {
                let r = add_urls(&name, &urls2, identity.as_deref());
                Event::Local(r.map_err(err_text))
            });
        }
    ));
    pop
}

/// Adds the pages `urls` to the local playlist `name` (created if absent). One page: simple message; several
/// (an artist's albums): one request per page, separated by `bandcamp::bulk_pause`, then a single write for the whole batch, and a
/// summary.
fn add_urls(name: &str, urls: &[String], identity: Option<&str>) -> anyhow::Result<String> {
    if let [url] = urls {
        let e = offline_playlists::entry_from_url(url, identity)?;
        let added = offline_playlists::add_entry(name, e, true)?;
        return Ok(if added { format!("Added to “{name}”") } else { format!("Already in “{name}”") });
    }
    let (mut entries, mut failed, mut last_err) = (vec![], 0_usize, None);
    for (i, url) in urls.iter().enumerate() {
        if i > 0 {
            bandcamp::bulk_pause();
        }
        match offline_playlists::entry_from_url(url, identity) {
            Ok(e) => entries.push(e),
            Err(e) => {
                failed += 1;
                last_err = Some(e);
            }
        }
    }
    if let (true, Some(e)) = (entries.is_empty(), last_err) {
        return Err(e);
    }
    let (added, already) = offline_playlists::add_entries(name, entries, true)?;
    let mut msg = format!("{added} album(s) added to “{name}”");
    if already > 0 {
        msg.push_str(&format!(", {already} already present"));
    }
    if failed > 0 {
        msg.push_str(&format!(", {failed} failed"));
    }
    Ok(msg)
}
