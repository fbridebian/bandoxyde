//! Playlists locales : actions de leurs lignes dans l'onglet Playlists (télécharger leurs albums, renommer, supprimer, déplacer une
//! playlist ou une de ses entrées, retirer une entrée) et ajout à une playlist. Les lignes (`playlists_page/rows.rs`) ne portent qu'une
//! action GIO avec un nom ou un couple (playlist, adresse) pour paramètre ; elles produisent une `LocalAction`, exécutée ici
//! (`handle_local_action`). `run_local` lance toute opération sur le fichier des playlists ; `add_local_popover` (« + », menus des
//! lignes) et `add_local_popover_multi` (plusieurs pages à la fois) choisissent la playlist qui reçoit des albums.

use crate::prelude::*;

/// Ce que l'on peut demander sur une playlist locale ou l'une de ses entrées (les entrées sont identifiées par leur adresse).
#[derive(Clone)]
pub(crate) enum LocalAction {
    /// Télécharge les albums de la playlist (nom).
    Download(String),
    /// Ouvre la boîte de dialogue « Renommer » (nom actuel).
    Rename(String),
    /// Supprime la playlist (nom).
    Delete(String),
    /// Monte ou descend la playlist (nom) dans la liste des playlists locales.
    MovePlaylist(String, offline_playlists::MoveDir),
    /// Monte ou descend une entrée dans sa playlist.
    MoveEntry { playlist: String, url: String, dir: offline_playlists::MoveDir },
    /// Retire une entrée de sa playlist.
    RemoveEntry { playlist: String, url: String },
}

/// Exécuteur des `LocalAction`, posé après coup par `wire_playlists` (il a besoin des `Actions`, construites après la page).
pub(crate) type LocalActionHook = Rc<RefCell<Option<Rc<dyn Fn(LocalAction)>>>>;

/// Exécute `action`. `download_local` : téléchargement des albums d'une playlist locale (`Actions::download_local`). Les opérations sur
/// le fichier JSON passent par `run_local` (thread de fond) ; seul un succès relit les playlists (voir `Event::Local`).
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
                    format!("Playlist « {name} » supprimée")
                } else {
                    format!("Playlist « {name} » introuvable : liste actualisée")
                }
            },
        ),
        LocalAction::MovePlaylist(name, dir) => {
            let moved = match dir {
                offline_playlists::MoveDir::Up => "montée",
                offline_playlists::MoveDir::Down => "descendue",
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
                        format!("« {name} » {moved}")
                    } else {
                        format!("Playlist « {name} » introuvable : liste actualisée")
                    }
                },
            );
        }
        LocalAction::MoveEntry { playlist, url, dir } => {
            let moved = match dir {
                offline_playlists::MoveDir::Up => "Entrée montée",
                offline_playlists::MoveDir::Down => "Entrée descendue",
            };
            run_local(
                ev_tx,
                move || offline_playlists::move_entry(&playlist, &url, dir),
                move |pos| {
                    if pos.is_some() {
                        moved.to_string()
                    } else {
                        "Entrée introuvable : liste actualisée".to_string()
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
                    format!("Retiré de « {playlist} »")
                } else {
                    "Entrée introuvable : liste actualisée".to_string()
                }
            },
        ),
    }
}

/// Boîte de dialogue « Renommer » d'une playlist locale.
fn rename_playlist_dialog(window: &adw::ApplicationWindow, ev_tx: &async_channel::Sender<Event>, old: &str) {
    let entry = gtk::Entry::builder().placeholder_text("Nouveau nom").text(old).build();
    let d = adw::MessageDialog::builder().transient_for(window).heading(format!("Renommer « {old} »")).extra_child(&entry).build();
    d.add_responses(&[("cancel", "Annuler"), ("ok", "Renommer")]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    let old = old.to_string();
    d.connect_response(
        None,
        glib::clone!(
            #[strong]
            ev_tx,
            move |_, r| {
                if r != "ok" {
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
                    move |()| format!("Playlist renommée en « {new} »"),
                );
            }
        ),
    );
    d.present();
}

/// Exécute une opération sur les fichiers de playlists locales (`op` : lecture, verrou, écriture) dans un thread, pour
/// ne jamais bloquer la fenêtre sur un disque lent, puis envoie le résultat à l'interface. `done` fabrique le message
/// de succès à partir de ce que renvoie `op` (par ex. « introuvable » quand rien n'a été trouvé à modifier).
/// Seul un succès relit les playlists (voir `Event::Local`) : un message « introuvable » en est un, pour réafficher l'état réel.
pub(crate) fn run_local<T: Send + 'static>(
    ev_tx: &async_channel::Sender<Event>,
    op: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    done: impl FnOnce(T) -> String + Send + 'static,
) {
    spawn_event(ev_tx, move || Event::Local(op().map(done).map_err(err_text)));
}

/// Popover « ajouter à une playlist locale » : choisir une playlist existante ou en
/// créer une (champ), puis ajout en arrière-plan (la page est relue pour l'aperçu). Il se détache seul de `parent` à sa fermeture
/// (`unparent_when_closed`) : l'appelant n'a qu'à le `popup()`.
pub(crate) fn add_local_popover(parent: &gtk::Button, url: String, ev_tx: async_channel::Sender<Event>, state: Rc<State>) -> gtk::Popover {
    let label = url.clone();
    add_local_popover_multi(parent, vec![url], &label, ev_tx, state)
}

/// Même popover pour plusieurs pages à la fois (tous les albums d'un artiste) ; `label` décrit ce qui sera ajouté.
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
    // Détaché du bouton à sa fermeture, quel que soit l'appelant : sinon chaque ouverture en laisserait un de plus accroché.
    unparent_when_closed(&pop);

    let title = gtk::Label::builder().xalign(0.0).build();
    title.add_css_class("heading");
    title.set_label("Ajouter à une playlist locale");
    let url_lbl = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
    url_lbl.add_css_class("dim-label");
    url_lbl.add_css_class("caption");
    url_lbl.set_label(label);
    url_lbl.set_tooltip_text(Some(label));

    // Playlists existantes : lues dans un thread, la liste se remplit dès que le fichier est lu (quelques ms).
    let model = gtk::StringList::new(&[]);
    let combo = adw::ComboRow::builder().title("Playlist existante").model(&model).build();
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
    let new_entry = gtk::Entry::builder().placeholder_text("…ou nouveau nom").width_request(170).build();
    let new_row = adw::ActionRow::builder().title("Nouvelle playlist").build();
    new_row.add_suffix(&new_entry);
    let rows = gtk::ListBox::new();
    rows.add_css_class("boxed-list");
    rows.set_selection_mode(gtk::SelectionMode::None);
    rows.append(&combo);
    rows.append(&new_row);

    let add_btn = gtk::Button::with_label("Ajouter");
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
                    let _ = ev_tx.try_send(Event::Local(Err("Choisis une playlist ou un nouveau nom.".to_string())));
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

/// Ajoute les pages `urls` à la playlist locale `name` (créée si absente). Une page : message simple ; plusieurs
/// (albums d'un artiste) : une requête par page, espacées par la cadence minimale des requêtes, et un bilan.
fn add_urls(name: &str, urls: &[String], identity: Option<&str>) -> anyhow::Result<String> {
    if let [url] = urls {
        let e = offline_playlists::entry_from_url(url, identity)?;
        let added = offline_playlists::add_entry(name, e, true)?;
        return Ok(if added { format!("Ajouté à « {name} »") } else { format!("Déjà présent dans « {name} »") });
    }
    let (mut added, mut already, mut failed, mut last_err) = (0_usize, 0_usize, 0_usize, None);
    for url in urls {
        match offline_playlists::entry_from_url(url, identity).and_then(|e| offline_playlists::add_entry(name, e, true)) {
            Ok(true) => added += 1,
            Ok(false) => already += 1,
            Err(e) => {
                failed += 1;
                last_err = Some(e);
            }
        }
    }
    if let (0, 0, Some(e)) = (added, already, last_err) {
        return Err(e);
    }
    let mut msg = format!("{added} album(s) ajouté(s) à « {name} »");
    if already > 0 {
        msg.push_str(&format!(", {already} déjà présent(s)"));
    }
    if failed > 0 {
        msg.push_str(&format!(", {failed} en erreur"));
    }
    Ok(msg)
}
