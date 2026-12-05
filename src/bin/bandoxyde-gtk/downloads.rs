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
//! Un seul téléchargement (seul ou lot) à la fois : `Ui::downloading` sert de verrou, pris par `try_lock` et relâché par
//! le gestionnaire de `Event::BatchDone` (voir `handlers`). La lecture de la page puis l'écriture sur disque ne sont
//! enchaînées qu'à un endroit : `download_one`.

use crate::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Échecs de suite (hors page définitivement inaccessible) après lesquels un lot s'arrête.
const BATCH_MAX_FAILS: u32 = 5;

/// Bilan d'un téléchargement en lot, envoyé à l'interface à la fin (`Event::BatchDone`).
pub(crate) struct BatchSummary {
    pub(crate) downloaded: usize,
    /// Albums déjà présents sur le disque (dossier de téléchargement ou ancien dossier).
    pub(crate) skipped: usize,
    /// Albums en échec (détails dans le terminal, ligne `[batch]`).
    pub(crate) failed: usize,
    pub(crate) cancelled: bool,
    /// Cause de l'arrêt après des échecs répétés (réseau coupé, limitation de débit…) ou d'une erreur interne (panique).
    pub(crate) aborted: Option<String>,
    /// Albums téléchargés mais incomplets (certaines pistes en échec ; comptés aussi dans `downloaded`).
    pub(crate) partial: usize,
    /// Cause du dernier album en échec (affichée quand il n'y en a qu'un).
    pub(crate) failure: Option<String>,
    /// Message de fin du dernier album téléchargé (repris tel quel quand le lot n'en contenait qu'un).
    pub(crate) last_ok: Option<String>,
}

impl BatchSummary {
    /// Message de fin (toast). Un lot d'un seul album réussi reprend le message d'un album seul (titre, dossier, pistes).
    pub(crate) fn message(&self) -> String {
        let only_one_ok = self.downloaded == 1 && self.skipped == 0 && self.failed == 0 && !self.cancelled && self.aborted.is_none();
        if only_one_ok {
            if let Some(m) = &self.last_ok {
                return m.clone();
            }
        }
        let head = if self.cancelled {
            "Téléchargement annulé".to_string()
        } else if let Some(cause) = &self.aborted {
            format!("Téléchargement interrompu ({cause})")
        } else if self.downloaded == 0 && self.failed > 0 {
            "Téléchargement échoué".to_string()
        } else if self.failed > 0 || self.partial > 0 {
            "Téléchargement terminé avec des erreurs".to_string()
        } else {
            "Téléchargement terminé".to_string()
        };
        let mut parts = vec![];
        if self.downloaded > 0 {
            parts.push(format!("{} album(s) téléchargé(s)", self.downloaded));
        }
        if self.skipped > 0 {
            parts.push(format!("{} déjà présent(s)", self.skipped));
        }
        if self.partial > 0 {
            parts.push(format!("{} incomplet(s) (pistes manquantes, détails dans le terminal)", self.partial));
        }
        match (&self.failure, self.failed) {
            (_, 0) => {}
            (Some(cause), 1) => parts.push(format!("1 en échec ({cause})")),
            (_, n) => parts.push(format!("{n} en échec (détails dans le terminal)")),
        }
        if parts.is_empty() {
            parts.push("0 album(s) téléchargé(s)".to_string());
        }
        format!("{head} : {}.", parts.join(", "))
    }
}

/// Titre du bandeau pendant un téléchargement : « Téléchargement : <libellé> » pour un album seul, « Téléchargement 3/12 :
/// <libellé> » pour un lot.
pub(crate) fn progress_title(index: usize, total: usize, label: &str) -> String {
    if total <= 1 {
        format!("Téléchargement : {label}")
    } else {
        format!("Téléchargement {index}/{total} : {label}")
    }
}

/// Message de fin d'un album téléchargé : dossier et pistes obtenues, sur les pistes de la page s'il en manque.
fn album_message(title: &str, dir: &Path, saved: usize, total: usize) -> String {
    if saved >= total {
        format!("« {title} » téléchargé : {} ({saved} piste(s) mp3)", dir.display())
    } else {
        format!("« {title} » téléchargé en partie : {} ({saved} piste(s) sur {total}, détails dans le terminal)", dir.display())
    }
}

/// Un téléchargement est-il déjà en cours (`Ui::downloading`) ? Si oui, prévient l'utilisateur. À appeler AVANT d'ouvrir une
/// boîte de confirmation : inutile de demander une confirmation pour un téléchargement qui serait refusé.
fn notify_if_busy(ui: &Ui) -> bool {
    if ui.downloading.get() {
        let _ = ui.ev_tx.try_send(Event::Info("Un téléchargement est déjà en cours.".into()));
        return true;
    }
    false
}

/// Prend le verrou `Ui::downloading` : un seul téléchargement à la fois (seul ou en lot). Si un autre est déjà en cours,
/// prévient l'utilisateur et renvoie `false`.
fn try_lock(ui: &Ui) -> bool {
    if notify_if_busy(ui) {
        return false;
    }
    ui.downloading.set(true);
    true
}

/// Télécharge l'album de la page `url` dans `root` : lit la page (avec le cookie `identity` si connecté), puis écrit pistes,
/// pochette et infos. `report` reçoit le libellé de l'avancement : « Artiste – Album » une fois la page lue, puis
/// « … (piste n/N) » avant chaque piste. L'arrêt demandé (`stop`) est pris en compte entre deux pistes (`DownloadCancelled`).
/// Renvoie l'album et le rapport d'écriture (dossier, pistes obtenues et en échec). Appelé depuis un thread de fond.
fn download_one(
    url: &str,
    identity: Option<&str>,
    root: &Path,
    report: &dyn Fn(String),
    stop: &AtomicBool,
) -> anyhow::Result<(Album, offline::DownloadedAlbum)> {
    let album = bandcamp::fetch_album_auth(url, identity)?;
    let name = format!("{} – {}", album.info.artist, album.info.title);
    report(name.clone());
    let downloaded = offline::download_album_with(&album, root, &mut |n, total| {
        report(format!("{name} (piste {n}/{total})"));
        !stop.load(Ordering::Relaxed)
    })?;
    Ok((album, downloaded))
}

/// Télécharge l'album de la page `url` (album ou morceau), point d'entrée de tous les téléchargements d'un album seul (bouton de
/// l'en-tête, menu contextuel). Déjà téléchargé, dans le dossier de téléchargement ou dans un ancien : demande d'abord confirmation,
/// car le retéléchargement remplace ses fichiers, et il se fait dans la racine où l'album se trouve (pas de seconde copie).
pub(crate) fn download_page(ui: &Ui, url: String) {
    match ui.offline_view.downloaded_page(&url) {
        None => start_download(vec![url], true, ui.offline_view.download_dir(), ui),
        Some(page) => confirm_redownload(ui, url, page),
    }
}

/// Boîte de confirmation d'un retéléchargement : « Télécharger à nouveau » lance `start_download` dans `page.root`.
fn confirm_redownload(ui: &Ui, url: String, page: offline::DownloadedPage) {
    if notify_if_busy(ui) {
        return;
    }
    let current = ui.offline_view.download_dir();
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
        .initial_folder(&gtk::gio::File::for_path(ui.offline_view.download_dir()))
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
    ui.batch_stop.store(false, Ordering::Relaxed);
    let title = if urls.len() == 1 {
        "Téléchargement : lecture de la page…".to_string()
    } else {
        format!("Téléchargement : préparation de {} album(s)…", urls.len())
    };
    ui.batch_banner.set_title(&title);
    ui.batch_banner.set_button_label(Some("Annuler"));
    ui.batch_banner.set_revealed(true);
    let identity = identity(&ui.state);
    let (stop, ev_tx) = (ui.batch_stop.clone(), ui.ev_tx.clone());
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
    let body = batch_body(urls.len(), what, &ui.offline_view.download_dir());
    let dialog = adw::MessageDialog::builder().transient_for(&ui.window).heading(heading).body(body.as_str()).build();
    dialog.add_responses(&[("cancel", "Annuler"), ("download", "Télécharger")]);
    dialog.set_response_appearance("download", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let ui = ui.clone();
    dialog.connect_response(None, move |_, resp| {
        if resp == "download" {
            let root = ui.offline_view.download_dir();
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

/// Thread de fond : télécharge les albums l'un après l'autre (un seul pour un album seul). S'arrête sur demande (`stop`, vérifié
/// entre deux pistes : l'album interrompu n'est pas écrit) ou après `BATCH_MAX_FAILS` échecs de suite ; une page définitivement
/// inaccessible (404, album retiré…) ne compte pas comme une panne. `force` : voir `start_download`. Sans `force`, un album présent
/// dans n'importe quelle racine de lecture (`offline_roots`, lue ici : thread de fond) est ignoré.
fn run_batch(
    urls: Vec<String>,
    identity: Option<String>,
    root: PathBuf,
    stop: Arc<AtomicBool>,
    force: bool,
    ev_tx: async_channel::Sender<Event>,
) {
    let total = urls.len();
    let roots = offline::offline_roots();
    // Le bilan part à la destruction de la garde, même après une panique (cause « erreur interne » tant que la boucle
    // n'est pas allée au bout) : le bandeau et le verrou `downloading` sont toujours relâchés par `BatchDone`.
    let pessimistic = BatchSummary {
        downloaded: 0,
        skipped: 0,
        failed: 0,
        cancelled: false,
        aborted: Some(INTERNAL_ERROR.into()),
        partial: 0,
        failure: None,
        last_ok: None,
    };
    let mut summary = DoneGuard::new(&ev_tx, pessimistic, Event::BatchDone);
    let mut aborted: Option<String> = None;
    let (mut fails, mut last_error) = (0_u32, None::<String>);
    for (i, url) in urls.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }
        if !force && (offline::is_downloaded(url, &root) || roots.iter().any(|r| offline::is_downloaded(url, r))) {
            summary.skipped += 1;
            continue;
        }
        let _ = ev_tx.send_blocking(Event::BatchProgress { index: i + 1, total, label: url.clone() });
        let report = |label: String| {
            let _ = ev_tx.send_blocking(Event::BatchProgress { index: i + 1, total, label });
        };
        let result = (|| -> anyhow::Result<(String, bool)> {
            let (album, dl) = download_one(url, identity.as_deref(), &root, &report, &stop)?;
            Ok((album_message(&album.info.title, &dl.dir, dl.saved, album.tracks.len()), !dl.failed.is_empty()))
        })();
        match result {
            Ok((message, partial)) => {
                fails = 0;
                summary.downloaded += 1;
                summary.partial += usize::from(partial);
                summary.last_ok = Some(message);
            }
            Err(e) if e.downcast_ref::<offline::DownloadCancelled>().is_some() => {
                summary.cancelled = true; // album interrompu : ni téléchargé ni en échec
                break;
            }
            Err(e) => {
                let msg = err_text(e);
                eprintln!("[batch] {url} : {msg}");
                summary.failed += 1;
                summary.failure = Some(msg.clone());
                if !is_permanent_page_error(&msg) {
                    fails += 1;
                    last_error = Some(msg);
                }
                if fails >= BATCH_MAX_FAILS {
                    aborted = last_error.take();
                    break;
                }
            }
        }
        if i + 1 < total {
            bandcamp::bulk_pause(); // discret : Bandcamp limite le volume de requêtes (inutile après le dernier album)
        }
    }
    summary.aborted = aborted; // fin normale : le bilan est envoyé à la destruction de `summary`
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> BatchSummary {
        BatchSummary { downloaded: 12, skipped: 3, failed: 0, cancelled: false, aborted: None, partial: 0, failure: None, last_ok: None }
    }

    #[test]
    fn dedup_keeps_order_and_first_occurrence() {
        let urls = ["b", "a", "b", "c", "a"].map(String::from).to_vec();
        assert_eq!(dedup_urls(urls), ["b", "a", "c"]);
        assert!(dedup_urls(vec![]).is_empty());
    }

    #[test]
    fn batch_body_gives_count_subject_and_folder() {
        let body = batch_body(12, "album(s) de « X »", Path::new("/musique"));
        assert!(body.starts_with("Les 12 album(s) de « X » seront téléchargés"));
        assert!(body.contains("(/musique)") && body.contains("annuler"));
    }

    #[test]
    fn message_when_finished() {
        assert_eq!(summary().message(), "Téléchargement terminé : 12 album(s) téléchargé(s), 3 déjà présent(s).");
    }

    #[test]
    fn message_omits_empty_parts() {
        let s = BatchSummary { skipped: 0, ..summary() };
        assert_eq!(s.message(), "Téléchargement terminé : 12 album(s) téléchargé(s).");
    }

    #[test]
    fn single_album_batch_reuses_the_single_album_message() {
        let one = "« T » téléchargé : /x (3 piste(s) mp3)";
        let s = BatchSummary { downloaded: 1, skipped: 0, last_ok: Some(one.into()), ..summary() };
        assert_eq!(s.message(), one);
        // Dès qu'il y a autre chose à dire (album déjà présent, échec…), le bilan reprend.
        let s = BatchSummary { skipped: 1, ..s };
        assert!(s.message().starts_with("Téléchargement terminé : 1 album(s) téléchargé(s), 1 déjà présent(s)"));
    }

    #[test]
    fn batch_where_everything_failed_does_not_say_finished() {
        let s = BatchSummary { downloaded: 0, skipped: 0, failed: 2, ..summary() };
        assert_eq!(s.message(), "Téléchargement échoué : 2 en échec (détails dans le terminal).");
        let s = BatchSummary { failed: 1, failure: Some("HTTP 404".into()), ..s };
        assert_eq!(s.message(), "Téléchargement échoué : 1 en échec (HTTP 404).");
    }

    #[test]
    fn batch_with_partial_albums_or_failures_reports_errors() {
        let s = BatchSummary { partial: 1, ..summary() };
        let expected = "Téléchargement terminé avec des erreurs : 12 album(s) téléchargé(s), 3 déjà présent(s), 1 incomplet(s)";
        assert!(s.message().starts_with(expected));
        let s = BatchSummary { failed: 3, ..summary() };
        assert!(s.message().starts_with("Téléchargement terminé avec des erreurs") && s.message().contains("3 en échec"));
        let s = BatchSummary { downloaded: 0, skipped: 0, cancelled: true, ..summary() };
        assert_eq!(s.message(), "Téléchargement annulé : 0 album(s) téléchargé(s).");
    }

    #[test]
    fn progress_title_hides_the_counter_for_a_single_album() {
        assert_eq!(progress_title(1, 1, "A – B (piste 2/9)"), "Téléchargement : A – B (piste 2/9)");
        assert_eq!(progress_title(3, 12, "A – B"), "Téléchargement 3/12 : A – B");
    }

    #[test]
    fn album_message_says_how_many_tracks_were_obtained() {
        let dir = Path::new("/musique/A/T");
        assert_eq!(album_message("T", dir, 9, 9), "« T » téléchargé : /musique/A/T (9 piste(s) mp3)");
        let partial = "« T » téléchargé en partie : /musique/A/T (7 piste(s) sur 9, détails dans le terminal)";
        assert_eq!(album_message("T", dir, 7, 9), partial);
    }

    #[test]
    fn message_reports_failures_cancellation_and_abort() {
        let s = BatchSummary { failed: 2, cancelled: true, ..summary() };
        assert!(s.message().starts_with("Téléchargement annulé"));
        assert!(s.message().contains("2 en échec"));
        let s = BatchSummary { aborted: Some("HTTP 429".into()), ..summary() };
        assert!(s.message().contains("interrompu") && s.message().contains("HTTP 429"));
    }
}
