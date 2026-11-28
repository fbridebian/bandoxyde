//! Tous les téléchargements mp3 de l'interface, dans le dossier de téléchargement configuré (`config::download_dir`) :
//! - un album seul (bouton de l'en-tête du lecteur, menu contextuel) : `start_single_download`, résultat par `Event::DownloadDone` ;
//! - un lot en tâche de fond (tous les albums d'un artiste, ou toute la liste affichée de la Collection) :
//!   `start_batch_download`, un album à la fois avec un bandeau de progression et un bouton « Annuler » ; les albums
//!   déjà présents sur le disque sont ignorés. Progression par `Event::BatchProgress`, fin par `Event::BatchDone` ;
//! - les albums d'une playlist, locale ou du compte : `download_playlist_albums` (confirmation, puis le même lot) ;
//! - le choix du dossier de téléchargement : `choose_download_dir`.
//!
//! Un seul téléchargement (seul ou lot) à la fois : `Ui::downloading` sert de verrou, pris par `try_lock` et relâché par
//! le gestionnaire de `Event::DownloadDone` / `Event::BatchDone` (voir `handlers`). La lecture de la page puis l'écriture
//! sur disque ne sont enchaînées qu'à un endroit : `download_one`.

use crate::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Pause entre deux albums d'un lot, en plus de la cadence minimale des requêtes (`MIN_REQ_INTERVAL`, `bandcamp/http.rs`) :
/// Bandcamp limite aussi le volume de requêtes.
const BATCH_ALBUM_PAUSE: Duration = Duration::from_secs(1);
/// Échecs de suite (hors page définitivement inaccessible) après lesquels un lot s'arrête.
const BATCH_MAX_FAILS: u32 = 5;

/// Bilan d'un téléchargement en lot, envoyé à l'interface à la fin (`Event::BatchDone`).
pub(crate) struct BatchSummary {
    pub(crate) downloaded: usize,
    /// Albums déjà présents dans le dossier de téléchargement.
    pub(crate) skipped: usize,
    /// Albums en échec (détails dans le terminal, ligne `[batch]`).
    pub(crate) failed: usize,
    pub(crate) cancelled: bool,
    /// Cause de l'arrêt après des échecs répétés (réseau coupé, limitation de débit…) ou d'une erreur interne (panique).
    pub(crate) aborted: Option<String>,
}

impl BatchSummary {
    /// Message de fin (toast).
    pub(crate) fn message(&self) -> String {
        let head = if self.cancelled {
            "Téléchargement annulé".to_string()
        } else if let Some(cause) = &self.aborted {
            format!("Téléchargement interrompu ({cause})")
        } else {
            "Téléchargement terminé".to_string()
        };
        let mut parts = vec![format!("{} album(s) téléchargé(s)", self.downloaded)];
        if self.skipped > 0 {
            parts.push(format!("{} déjà présent(s)", self.skipped));
        }
        if self.failed > 0 {
            parts.push(format!("{} en échec (détails dans le terminal)", self.failed));
        }
        format!("{head} : {}.", parts.join(", "))
    }
}

/// Prend le verrou `Ui::downloading` : un seul téléchargement à la fois (seul ou en lot). Si un autre est déjà en cours,
/// prévient l'utilisateur et renvoie `false`.
fn try_lock(ui: &Ui) -> bool {
    if ui.downloading.get() {
        let _ = ui.ev_tx.try_send(Event::Info("Un téléchargement est déjà en cours.".into()));
        return false;
    }
    ui.downloading.set(true);
    true
}

/// Télécharge l'album de la page `url` dans `root` : lit la page (avec le cookie `identity` si connecté), puis écrit pistes,
/// pochette et infos. `on_fetched` est appelé une fois la page lue, avant le téléchargement des pistes (le lot s'en sert
/// pour afficher « Artiste – Album »). Renvoie l'album et son dossier. Appelé depuis un thread de fond.
fn download_one(url: &str, identity: Option<&str>, root: &Path, on_fetched: impl FnOnce(&Album)) -> anyhow::Result<(Album, PathBuf)> {
    let album = bandcamp::fetch_album_auth(url, identity)?;
    on_fetched(&album);
    let dir = offline::download_album(&album, root)?;
    Ok((album, dir))
}

/// Télécharge l'album `url` (page d'album ou de morceau) en arrière-plan. Le résultat arrive par `Event::DownloadDone`, qui
/// relâche le verrou. Avec `skip_if_present`, un album déjà présent sur le disque n'est pas retéléchargé.
pub(crate) fn start_single_download(url: String, ui: &Ui, skip_if_present: bool) {
    if !try_lock(ui) {
        return;
    }
    let _ = ui.ev_tx.try_send(Event::Info("Téléchargement lancé…".into()));
    let identity = identity(&ui.state);
    let ev_tx = ui.ev_tx.clone();
    thread::spawn(move || {
        // Relâche le verrou `downloading` même si le thread panique (voir `guard`).
        let mut done = DoneGuard::new(&ev_tx, Err(INTERNAL_ERROR.to_string()), Event::DownloadDone);
        let r = (|| -> anyhow::Result<String> {
            let root = bandoxyde::config::download_dir();
            if skip_if_present && offline::is_downloaded(&url, &root) {
                return Ok(format!("Déjà téléchargé dans {}", root.display()));
            }
            let (album, dir) = download_one(&url, identity.as_deref(), &root, |_| {})?;
            Ok(format!("« {} » téléchargé : {} ({} piste(s) mp3)", album.info.title, dir.display(), album.tracks.len()))
        })();
        *done = r.map_err(err_text);
    });
}

/// Choix du dossier de téléchargement mp3 (sélecteur de dossier) : enregistré dans ~/.config/bandoxyde/config.json.
/// Fermer le sélecteur n'change rien.
pub(crate) fn choose_download_dir(ui: &Ui) {
    let dlg = gtk::FileDialog::builder()
        .title("Dossier de téléchargement mp3")
        .modal(true)
        .initial_folder(&gtk::gio::File::for_path(bandoxyde::config::download_dir()))
        .build();
    let ev_tx = ui.ev_tx.clone();
    dlg.select_folder(Some(&ui.window), None::<&gtk::gio::Cancellable>, move |res| {
        let Ok(file) = res else { return };
        let Some(p) = file.path() else { return };
        let msg = match bandoxyde::config::set_download_dir(&p) {
            Ok(()) => Ok(format!("Dossier de téléchargement : {}", p.display())),
            Err(e) => Err(format!("Erreur : {e:#}")),
        };
        let _ = ev_tx.send_blocking(Event::Toast(msg));
    });
}

/// Lance le téléchargement en lot de `urls` (pages d'albums ou de morceaux) dans le dossier de téléchargement.
/// Refusé si un autre téléchargement est en cours : le verrou `downloading` protège aussi le bandeau.
pub(crate) fn start_batch_download(urls: Vec<String>, ui: &Ui) {
    let root = bandoxyde::config::download_dir();
    let mut seen: HashSet<String> = HashSet::new();
    let urls: Vec<String> = urls.into_iter().filter(|u| seen.insert(u.clone())).collect();
    if urls.is_empty() {
        let _ = ui.ev_tx.try_send(Event::Info("Aucun album à télécharger.".into()));
        return;
    }
    if !try_lock(ui) {
        return;
    }
    ui.batch_stop.store(false, Ordering::Relaxed);
    ui.batch_banner.set_title(&format!("Téléchargement : préparation de {} album(s)…", urls.len()));
    ui.batch_banner.set_button_label(Some("Annuler"));
    ui.batch_banner.set_revealed(true);
    let identity = identity(&ui.state);
    let (stop, ev_tx) = (ui.batch_stop.clone(), ui.ev_tx.clone());
    thread::spawn(move || run_batch(urls, identity, root, stop, ev_tx));
}

/// Télécharge les éléments actuellement affichés dans `lv` (toute la liste si aucun filtre), après confirmation,
/// dans le dossier de téléchargement.
pub(crate) fn download_displayed(ui: &Ui, lv: &ListView) {
    let urls: Vec<String> = list_entries(&lv.filtered).filter_map(|o| o.borrow::<ListEntry>().url.clone()).collect();
    if urls.is_empty() {
        let _ = ui.ev_tx.try_send(Event::Info("Aucun album à télécharger.".into()));
        return;
    }
    let body = format!(
        "Les {} élément(s) de la liste affichée (filtres compris) seront téléchargés en mp3, un par un, en arrière-plan, \
         dans le dossier de téléchargement ({}). \
         Les albums déjà présents dans ce dossier sont ignorés. Cela peut être long, et Bandcamp peut imposer des pauses. \
         Tu peux annuler à tout moment depuis le bandeau en haut de la fenêtre.",
        urls.len(),
        bandoxyde::config::download_dir().display()
    );
    confirm_batch(ui, "Télécharger la liste ?", &body, urls);
}

/// Télécharge, après confirmation, les albums d'une playlist (locale ou du compte). `what` la désigne dans le message
/// (« la playlist « X » ») ; `urls` : pages d'albums sans doublon (`local::album_urls`, `Playlist::album_urls`).
pub(crate) fn download_playlist_albums(ui: &Ui, what: &str, urls: Vec<String>) {
    if urls.is_empty() {
        let _ = ui.ev_tx.try_send(Event::Info("Aucun album à télécharger dans cette playlist.".into()));
        return;
    }
    if ui.downloading.get() {
        let _ = ui.ev_tx.try_send(Event::Info("Un téléchargement est déjà en cours.".into()));
        return;
    }
    let body = format!(
        "Les {} album(s) de {what} seront téléchargés en mp3 (les flux de Bandcamp), un par un, en arrière-plan, \
         dans le dossier de téléchargement ({}). \
         Les albums déjà présents dans ce dossier sont ignorés. Cela peut être long, et Bandcamp peut imposer des pauses. \
         Tu peux annuler à tout moment depuis le bandeau en haut de la fenêtre.",
        urls.len(),
        bandoxyde::config::download_dir().display()
    );
    confirm_batch(ui, "Télécharger les albums de la playlist ?", &body, urls);
}

/// Boîte de confirmation d'un téléchargement en lot : « Télécharger » lance `start_batch_download` sur `urls`.
fn confirm_batch(ui: &Ui, heading: &str, body: &str, urls: Vec<String>) {
    let dialog = adw::MessageDialog::builder().transient_for(&ui.window).heading(heading).body(body).build();
    dialog.add_responses(&[("cancel", "Annuler"), ("download", "Télécharger")]);
    dialog.set_response_appearance("download", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let ui = ui.clone();
    dialog.connect_response(None, move |_, resp| {
        if resp == "download" {
            start_batch_download(urls.clone(), &ui);
        }
    });
    dialog.present();
}

/// Thread de fond : télécharge les albums l'un après l'autre. S'arrête sur demande (`stop`, vérifié entre deux
/// albums) ou après `BATCH_MAX_FAILS` échecs de suite ; une page définitivement inaccessible (404, album retiré…) ne compte pas
/// comme une panne.
fn run_batch(urls: Vec<String>, identity: Option<String>, root: PathBuf, stop: Arc<AtomicBool>, ev_tx: async_channel::Sender<Event>) {
    let total = urls.len();
    // Le bilan part à la destruction de la garde, même après une panique (cause « erreur interne » tant que la boucle
    // n'est pas allée au bout) : le bandeau et le verrou `downloading` sont toujours relâchés par `BatchDone`.
    let pessimistic = BatchSummary { downloaded: 0, skipped: 0, failed: 0, cancelled: false, aborted: Some(INTERNAL_ERROR.into()) };
    let mut summary = DoneGuard::new(&ev_tx, pessimistic, Event::BatchDone);
    let mut aborted: Option<String> = None;
    let (mut fails, mut last_error) = (0_u32, None::<String>);
    for (i, url) in urls.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }
        if offline::is_downloaded(url, &root) {
            summary.skipped += 1;
            continue;
        }
        let _ = ev_tx.send_blocking(Event::BatchProgress { index: i + 1, total, label: url.clone() });
        let result = (|| -> anyhow::Result<()> {
            download_one(url, identity.as_deref(), &root, |album| {
                let label = format!("{} – {}", album.info.artist, album.info.title);
                let _ = ev_tx.send_blocking(Event::BatchProgress { index: i + 1, total, label });
            })?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                fails = 0;
                summary.downloaded += 1;
            }
            Err(e) => {
                let msg = err_text(e);
                eprintln!("[batch] {url} : {msg}");
                summary.failed += 1;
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
        thread::sleep(BATCH_ALBUM_PAUSE); // discret : Bandcamp limite le volume de requêtes
    }
    summary.aborted = aborted; // fin normale : le bilan est envoyé à la destruction de `summary`
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> BatchSummary {
        BatchSummary { downloaded: 12, skipped: 3, failed: 0, cancelled: false, aborted: None }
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
    fn message_reports_failures_cancellation_and_abort() {
        let s = BatchSummary { failed: 2, cancelled: true, ..summary() };
        assert!(s.message().starts_with("Téléchargement annulé"));
        assert!(s.message().contains("2 en échec"));
        let s = BatchSummary { aborted: Some("HTTP 429".into()), ..summary() };
        assert!(s.message().contains("interrompu") && s.message().contains("HTTP 429"));
    }
}
