//! Tous les téléchargements mp3 de l'interface, dans le dossier de téléchargement configuré (`config::download_dir`) :
//! - un album seul (bouton de l'en-tête du lecteur, menu contextuel) : `download_page`. Un album déjà téléchargé demande d'abord
//!   confirmation (le retéléchargement remplace ses fichiers), qu'il soit dans le dossier configuré ou resté dans un ancien : il
//!   est alors retéléchargé DANS son dossier, sans créer de seconde copie ;
//! - un lot : `confirm_batch_download` (une confirmation), pour tous les albums d'un artiste (`confirm_artist_download`), toute la
//!   liste affichée de la Collection (`download_displayed`), résultats affichés de l'Explorer (`download_explorer_results`) ou les
//!   albums d'une playlist, locale ou du compte (`download_playlist_albums`). Les albums déjà présents sur le disque (dossier configuré
//!   ou ancien dossier, voir `offline::offline_roots`) sont ignorés ;
//! - le choix du dossier de téléchargement : `choose_download_dir`.
//!
//! Un album seul et un lot suivent le MÊME chemin (`start_download` puis `run_batch`, un album à la fois en arrière-plan), donc le
//! même affichage : un bandeau en haut de la fenêtre avec l'avancement (album, puis piste) et un bouton « Annuler » (effectif
//! après la piste en cours, sans rien laisser d'écrit pour l'album interrompu). Progression par `Event::BatchProgress`, fin
//! par `Event::BatchDone`.
//!
//! Un seul téléchargement (seul ou lot) à la fois : `ui.download.downloading` sert de verrou, pris par `try_lock` et relâché par
//! le gestionnaire de `Event::BatchDone` (voir `handlers`). La lecture de la page puis l'écriture sur disque ne sont
//! enchaînées qu'à un endroit : `download_one`.
//!
//! Deux fichiers : `mod.rs` (ici : points d'entrée, confirmations, verrou, bandeau) et `batch.rs` (thread de fond `run_batch`, `download_one`,
//! bilan `BatchSummary`).

mod batch;
#[cfg(test)]
mod tests;

use crate::prelude::*;
use batch::run_batch;
pub(crate) use batch::{progress_title, BatchSummary};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

/// Un téléchargement est-il déjà en cours (`ui.download.downloading`) ? Si oui, prévient l'utilisateur. À appeler AVANT d'ouvrir une
/// boîte de confirmation : inutile de demander une confirmation pour un téléchargement qui serait refusé.
fn notify_if_busy(ui: &Ui) -> bool {
    if ui.download.downloading.get() {
        let _ = ui.ev_tx.try_send(Event::Info("Un téléchargement est déjà en cours.".into()));
        return true;
    }
    false
}

/// Prend le verrou `ui.download.downloading` : un seul téléchargement à la fois (seul ou en lot). Si un autre est déjà en cours,
/// prévient l'utilisateur et renvoie `false`.
fn try_lock(ui: &Ui) -> bool {
    if notify_if_busy(ui) {
        return false;
    }
    ui.download.downloading.set(true);
    true
}

/// Télécharge l'album de la page `url` (album ou morceau), point d'entrée de tous les téléchargements d'un album seul (bouton de
/// l'en-tête, menu contextuel). Déjà téléchargé, dans le dossier de téléchargement ou dans un ancien : demande d'abord confirmation,
/// car le retéléchargement remplace ses fichiers, et il se fait dans la racine où l'album se trouve (pas de seconde copie).
pub(crate) fn download_page(ui: &Ui, url: String) {
    match ui.pages.offline_view.downloaded_page(&url) {
        None => start_download(vec![url], true, ui.pages.offline_view.download_dir(), ui),
        Some(page) => confirm_redownload(ui, url, page),
    }
}

/// Boîte de confirmation d'un retéléchargement : « Télécharger à nouveau » lance `start_download` dans `page.root`.
fn confirm_redownload(ui: &Ui, url: String, page: offline::DownloadedPage) {
    if notify_if_busy(ui) {
        return;
    }
    let current = ui.pages.offline_view.download_dir();
    let mut body = format!("Cet album est déjà téléchargé dans {}. Le télécharger à nouveau remplacera ses fichiers.", page.dir.display());
    if page.root != current {
        body.push_str(&format!(" Il reste dans son dossier actuel, qui n'est plus le dossier de téléchargement ({}).", current.display()));
    }
    let dialog = adw::MessageDialog::builder().transient_for(&ui.window).heading("Album déjà téléchargé").body(body.as_str()).build();
    dialog.add_responses(&[("cancel", "Annuler"), ("download", "Télécharger à nouveau")]);
    dialog.set_response_appearance("download", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let ui = ui.clone();
    dialog.connect_response(None, move |_, resp| {
        if resp == "download" {
            start_download(vec![url.clone()], true, page.root.clone(), &ui);
        }
    });
    dialog.present();
}

/// Choix du dossier de téléchargement mp3 (sélecteur de dossier) : enregistré dans ~/.config/bandoxyde/config.json.
/// Fermer le sélecteur n'change rien.
pub(crate) fn choose_download_dir(ui: &Ui) {
    let dlg = gtk::FileDialog::builder()
        .title("Dossier de téléchargement mp3")
        .modal(true)
        .initial_folder(&gtk::gio::File::for_path(ui.pages.offline_view.download_dir()))
        .build();
    let ev_tx = ui.ev_tx.clone();
    dlg.select_folder(Some(&ui.window), None::<&gtk::gio::Cancellable>, move |res| {
        let Ok(file) = res else { return };
        let Some(p) = file.path() else { return };
        // L'écriture de `config.json` (verrou, fsync) se fait dans un thread : le résultat revient par `Event::DownloadDirChanged`, dont un
        // succès relit l'onglet Téléchargés (`Event::OfflineAlbums`), donc met à jour le dossier gardé en mémoire.
        spawn_event(&ev_tx, move || {
            Event::DownloadDirChanged(match bandoxyde::config::set_download_dir(&p) {
                Ok(()) => Ok(format!("Dossier de téléchargement : {}", p.display())),
                Err(e) => Err(err_text(e)), // le gestionnaire de `Event::DownloadDirChanged` ajoute « Erreur : »
            })
        });
    });
}

/// Lance le téléchargement de `urls` (pages d'albums ou de morceaux, sans doublon ; une seule pour un album seul) dans `root`
/// (le dossier de téléchargement, ou la racine d'un album à retélécharger sur place), avec le bandeau d'avancement. `force` :
/// retélécharge aussi les albums déjà présents (album seul demandé ou confirmé) ; sinon ils sont ignorés, qu'ils soient dans `root`
/// ou dans une autre racine de lecture. Refusé si un autre téléchargement est en cours (revérifié ici : il a pu démarrer
/// pendant la confirmation) : le verrou `downloading` protège aussi le bandeau.
fn start_download(urls: Vec<String>, force: bool, root: PathBuf, ui: &Ui) {
    if !try_lock(ui) {
        return;
    }
    ui.download.batch_stop.store(false, Ordering::Relaxed);
    let title = if urls.len() == 1 {
        "Téléchargement : lecture de la page…".to_string()
    } else {
        format!("Téléchargement : préparation de {} album(s)…", urls.len())
    };
    ui.download.batch_banner.set_title(&title);
    ui.download.batch_banner.set_button_label(Some("Annuler"));
    ui.download.batch_banner.set_revealed(true);
    let identity = identity(&ui.state);
    let Ui { ev_tx, download: DownloadState { batch_stop: stop, .. }, .. } = ui.clone();
    thread::spawn(move || run_batch(urls, identity, root, stop, force, ev_tx));
}

/// Enlève les doublons de `urls` en gardant l'ordre.
fn dedup_urls(urls: Vec<String>) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    urls.into_iter().filter(|u| seen.insert(u.clone())).collect()
}

/// Texte de la confirmation d'un lot : `what` complète « Les N … » (ex. « album(s) de « X » »).
fn batch_body(count: usize, what: &str, dir: &Path) -> String {
    format!(
        "Les {count} {what} seront téléchargés en mp3, un par un, en arrière-plan, dans le dossier de téléchargement ({}). \
         Les albums déjà présents (dans ce dossier ou un ancien dossier de téléchargement) sont ignorés. Cela peut être long, et Bandcamp peut imposer des pauses. \
         Tu peux annuler à tout moment depuis le bandeau en haut de la fenêtre.",
        dir.display()
    )
}

/// Point d'entrée de tout lot : enlève les doublons, refuse s'il n'y a rien à télécharger ou si un téléchargement est déjà en
/// cours, demande confirmation (nombre d'albums, dossier, durée possible), puis lance `start_download`. `heading` est
/// le titre de la boîte ; `what` complète « Les N … » dans son texte.
fn confirm_batch_download(ui: &Ui, heading: &str, what: &str, urls: Vec<String>) {
    let urls = dedup_urls(urls);
    if urls.is_empty() {
        let _ = ui.ev_tx.try_send(Event::Info("Aucun album à télécharger.".into()));
        return;
    }
    if notify_if_busy(ui) {
        return;
    }
    let body = batch_body(urls.len(), what, &ui.pages.offline_view.download_dir());
    let dialog = adw::MessageDialog::builder().transient_for(&ui.window).heading(heading).body(body.as_str()).build();
    dialog.add_responses(&[("cancel", "Annuler"), ("download", "Télécharger")]);
    dialog.set_response_appearance("download", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let ui = ui.clone();
    dialog.connect_response(None, move |_, resp| {
        if resp == "download" {
            let root = ui.pages.offline_view.download_dir();
            start_download(urls.clone(), false, root, &ui);
        }
    });
    dialog.present();
}

/// Télécharge, après confirmation, les albums d'un artiste (menu d'une ligne de liste ou de l'Explorer).
pub(crate) fn confirm_artist_download(ui: &Ui, artist: &str, urls: Vec<String>) {
    confirm_batch_download(ui, &format!("Télécharger les albums de « {artist} » ?"), &format!("album(s) de « {artist} »"), urls);
}

/// Télécharge les éléments actuellement affichés dans `lv` (toute la liste si aucun filtre), après confirmation.
pub(crate) fn download_displayed(ui: &Ui, lv: &ListView) {
    let urls: Vec<String> = list_entries(&lv.filtered).filter_map(|o| o.borrow::<ListEntry>().url.clone()).collect();
    confirm_batch_download(ui, "Télécharger la liste ?", "élément(s) de la liste affichée (filtres compris)", urls);
}

/// Télécharge, après confirmation, les albums et morceaux affichés dans l'Explorer (résultats de la recherche ou du discover, filtre
/// Albums / Morceaux compris). Les artistes sont exclus : leurs albums se téléchargent par le menu de leur ligne. Même chemin que
/// la liste de la Collection (`download_displayed`) : confirmation, refus si un téléchargement est en cours, bandeau, bilan.
pub(crate) fn download_explorer_results(ui: &Ui, explorer_view: &ExplorerView) {
    let urls: Vec<String> = (0..explorer_view.shown.n_items())
        .filter_map(|i| explorer_view.shown.item(i).and_downcast::<glib::BoxedAnyObject>())
        .filter_map(|o| {
            let r = o.borrow::<ExplorerRow>();
            if r.kind != ItemKind::Artist && r.url.starts_with("https://") {
                Some(r.url.clone())
            } else {
                None
            }
        })
        .collect();
    let what = "album(s) ou morceau(x) affiché(s) dans l'Explorer (hors artistes)";
    confirm_batch_download(ui, "Télécharger les résultats ?", what, urls);
}

/// Télécharge, après confirmation, les albums d'une playlist (locale ou du compte). `what` la désigne dans le message
/// (« la playlist « X » ») ; `urls` : pages d'albums sans doublon (`offline_playlists::album_urls`, `Playlist::album_urls`).
pub(crate) fn download_playlist_albums(ui: &Ui, what: &str, urls: Vec<String>) {
    if urls.is_empty() {
        let _ = ui.ev_tx.try_send(Event::Info("Aucun album à télécharger dans cette playlist.".into()));
        return;
    }
    confirm_batch_download(ui, "Télécharger les albums de la playlist ?", &format!("album(s) de {what}"), urls);
}
