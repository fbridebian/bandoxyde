//! Onglet Téléchargés, actions sur les dossiers d'albums : lire et ajouter à la file (depuis le disque), ouvrir le dossier,
//! supprimer du disque (avec confirmation).

use crate::prelude::*;
use std::path::{Path, PathBuf};

/// Lit sur le disque (fil de fond) les albums de `dirs` et n'en fait qu'un : tel quel s'il n'y en a qu'un, sinon une file réunie
/// sous `name` (tous les albums d'un artiste). Un album illisible est sauté ; aucun lisible : l'erreur du dernier.
fn read_dirs(name: &str, dirs: &[PathBuf]) -> Result<Album, String> {
    let mut albums = vec![];
    let mut last_err = None;
    for d in dirs {
        match offline::album_from_dir(d) {
            Ok(a) => albums.push(a),
            Err(e) => last_err = Some(err_text(e)),
        }
    }
    if dirs.len() == 1 && albums.len() == 1 {
        return Ok(albums.remove(0));
    }
    offline::combine_albums(name, albums).ok_or_else(|| last_err.unwrap_or_else(|| "aucun album lisible".into()))
}

/// Charge des albums depuis le disque, en arrière-plan, et envoie le résultat dans l'événement construit par `wrap`
/// (`Event::Tracks` pour lire, `Event::Queue` pour ajouter à la file). Un échec devient un message d'erreur.
fn load_dirs(ev_tx: &async_channel::Sender<Event>, name: String, dirs: Vec<PathBuf>, wrap: fn(Result<Album, String>) -> Event) {
    spawn_event(ev_tx, move || match read_dirs(&name, &dirs) {
        Ok(album) => wrap(Ok(album)),
        Err(msg) => Event::Error(msg),
    });
}

/// Lit des albums depuis le disque (un seul album, ou tous ceux d'un artiste réunis en une file sous `name`).
pub(crate) fn play_dirs(ev_tx: &async_channel::Sender<Event>, name: String, dirs: Vec<PathBuf>) {
    load_dirs(ev_tx, name, dirs, Event::Tracks);
}

/// Ajoute des albums du disque à la fin de la file en cours, sans la remplacer.
pub(crate) fn enqueue_dirs(ev_tx: &async_channel::Sender<Event>, name: String, dirs: Vec<PathBuf>) {
    load_dirs(ev_tx, name, dirs, Event::Queue);
}

/// Demande confirmation, puis supprime du disque l'album téléchargé dans `dir` (en arrière-plan).
/// Le résultat arrive par `Event::OfflineAlbumsChanged`, qui affiche un message et reconstruit la liste.
pub(crate) fn confirm_delete_album(window: &gtk::Window, ev_tx: &async_channel::Sender<Event>, title: &str, dir: &Path) {
    let body = format!(
        "« {title} » et ses fichiers mp3 seront effacés du disque ({}). Cette action est irréversible ; tu pourras toujours le retélécharger plus tard.",
        dir.display()
    );
    let dialog = adw::MessageDialog::builder().transient_for(window).heading("Supprimer cet album ?").body(body).build();
    dialog.add_responses(&[("cancel", "Annuler"), ("delete", "Supprimer")]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (title, dir) = (title.to_string(), dir.to_path_buf());
    dialog.connect_response(
        None,
        glib::clone!(
            #[strong]
            ev_tx,
            move |_, resp| {
                if resp != "delete" {
                    return;
                }
                spawn_event(
                    &ev_tx,
                    glib::clone!(
                        #[strong]
                        title,
                        #[strong]
                        dir,
                        move || {
                            let r = offline::delete_album(&dir, &offline::offline_roots())
                                .map(|()| format!("« {title} » supprimé du disque."))
                                .map_err(err_text);
                            Event::OfflineAlbumsChanged(r)
                        }
                    ),
                );
            }
        ),
    );
    dialog.present();
}

/// Ouvre le dossier `dir` dans le gestionnaire de fichiers (application par défaut des dossiers). `window` : fenêtre parente.
pub(crate) fn open_folder(window: Option<&gtk::Window>, ev_tx: &async_channel::Sender<Event>, dir: &Path) {
    let ev_tx = ev_tx.clone();
    let file = gtk::gio::File::for_path(dir);
    gtk::FileLauncher::new(Some(&file)).launch(window, None::<&gtk::gio::Cancellable>, move |res| {
        if res.is_err() {
            let _ = ev_tx.try_send(Event::Error("Impossible d'ouvrir le dossier dans le gestionnaire de fichiers.".into()));
        }
    });
}

/// Demande confirmation, puis supprime du disque tous les albums téléchargés de l'artiste (en arrière-plan).
/// Le résultat arrive par `Event::OfflineAlbumsChanged`, qui affiche un message et reconstruit la liste.
pub(crate) fn confirm_delete_artist(window: &gtk::Window, ev_tx: &async_channel::Sender<Event>, artist: &str, dirs: &[PathBuf]) {
    let body = format!(
        "Les {} album(s) téléchargé(s) de « {artist} » et leurs fichiers mp3 seront effacés du disque. \
         Cette action est irréversible ; tu pourras toujours les retélécharger plus tard.",
        dirs.len()
    );
    let dialog = adw::MessageDialog::builder().transient_for(window).heading("Supprimer les albums de cet artiste ?").body(body).build();
    dialog.add_responses(&[("cancel", "Annuler"), ("delete", "Tout supprimer")]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (artist, dirs) = (artist.to_string(), dirs.to_vec());
    dialog.connect_response(
        None,
        glib::clone!(
            #[strong]
            ev_tx,
            move |_, resp| {
                if resp != "delete" {
                    return;
                }
                spawn_event(
                    &ev_tx,
                    glib::clone!(
                        #[strong]
                        artist,
                        #[strong]
                        dirs,
                        move || {
                            let (deleted, errors) = offline::delete_albums(&dirs, &offline::offline_roots());
                            let r = if errors.is_empty() {
                                Ok(format!("{deleted} album(s) de « {artist} » supprimé(s) du disque."))
                            } else {
                                let failed = errors.len();
                                Err(format!("{deleted} album(s) de « {artist} » supprimé(s), {failed} en échec : {}", errors.join(" ; ")))
                            };
                            Event::OfflineAlbumsChanged(r)
                        }
                    ),
                );
            }
        ),
    );
    dialog.present();
}
