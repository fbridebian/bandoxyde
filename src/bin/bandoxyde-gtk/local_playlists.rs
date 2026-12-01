//! Actions sur les playlists locales affichées dans l'onglet Playlists : télécharger leurs albums, renommer, supprimer, déplacer une
//! playlist ou une de ses entrées, retirer une entrée. Les lignes (`playlists_page.rs`) ne portent qu'une action GIO avec un nom ou un
//! couple (playlist, adresse) pour paramètre ; elles produisent une `LocalAction`, exécutée ici (`handle_local_action`).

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
    MovePlaylist(String, local::MoveDir),
    /// Monte ou descend une entrée dans sa playlist.
    MoveEntry { playlist: String, url: String, dir: local::MoveDir },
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
            let albums = ui.pl_view.local_albums(&name).unwrap_or_default();
            download_local(name, albums);
        }
        LocalAction::Rename(old) => rename_playlist_dialog(&ui.window, ev_tx, &old),
        LocalAction::Delete(name) => run_local(
            ev_tx,
            glib::clone!(
                #[strong]
                name,
                move || local::remove_playlist(&name)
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
                local::MoveDir::Up => "montée",
                local::MoveDir::Down => "descendue",
            };
            run_local(
                ev_tx,
                glib::clone!(
                    #[strong]
                    name,
                    move || local::move_playlist(&name, dir)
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
                local::MoveDir::Up => "Entrée montée",
                local::MoveDir::Down => "Entrée descendue",
            };
            run_local(
                ev_tx,
                move || local::move_entry(&playlist, &url, dir),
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
                move || local::remove_entry(&playlist, &url)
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
                        move || local::rename(&old, &new)
                    ),
                    move |()| format!("Playlist renommée en « {new} »"),
                );
            }
        ),
    );
    d.present();
}
