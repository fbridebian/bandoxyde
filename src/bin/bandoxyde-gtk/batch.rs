//! Téléchargement mp3 en lot, en tâche de fond : tous les albums d'un artiste (menu des artistes) ou toute la liste
//! affichée de la Collection (bouton de la barre). Un seul album à la fois, avec un bandeau de progression
//! et un bouton « Annuler » ; les albums déjà présents sur le disque sont ignorés.

use crate::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// Bilan d'un téléchargement en lot, envoyé à l'interface à la fin (`Event::BatchDone`).
pub(crate) struct BatchSummary {
    pub(crate) downloaded: usize,
    /// Albums déjà présents dans le dossier de téléchargement.
    pub(crate) skipped: usize,
    /// Albums en échec (détails dans le terminal, ligne `[batch]`).
    pub(crate) failed: usize,
    pub(crate) cancelled: bool,
    /// Cause de l'arrêt après des échecs répétés (réseau coupé, limitation de débit…).
    pub(crate) aborted: Option<String>,
}

impl BatchSummary {
    /// Message de fin (toast).
    pub(crate) fn message(&self) -> String {
        let head = if self.cancelled {
            "Téléchargement annulé".to_string()
        } else if let Some(cause) = &self.aborted {
            format!("Téléchargement interrompu après des échecs répétés ({cause})")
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

/// Lance le téléchargement de `urls` (pages d'albums ou de morceaux) dans le dossier par défaut.
pub(crate) fn start_batch_download(urls: Vec<String>, ui: &Ui) {
    start_batch_download_in(urls, bandoxyde::config::download_dir(), ui);
}

/// Lance le téléchargement de `urls` (pages d'albums ou de morceaux) dans le dossier `root`.
/// Refusé si un autre téléchargement est en cours : le bandeau et `downloading` servent de verrou.
pub(crate) fn start_batch_download_in(urls: Vec<String>, root: std::path::PathBuf, ui: &Ui) {
    let mut seen: HashSet<String> = HashSet::new();
    let urls: Vec<String> = urls.into_iter().filter(|u| seen.insert(u.clone())).collect();
    if urls.is_empty() {
        let _ = ui.ev_tx.try_send(Event::Info("Aucun album à télécharger.".into()));
        return;
    }
    if ui.downloading.get() {
        let _ = ui.ev_tx.try_send(Event::Info("Un téléchargement est déjà en cours.".into()));
        return;
    }
    ui.downloading.set(true);
    ui.batch_stop.store(false, Ordering::Relaxed);
    ui.batch_banner.set_title(&format!("Téléchargement : préparation de {} album(s)…", urls.len()));
    ui.batch_banner.set_button_label(Some("Annuler"));
    ui.batch_banner.set_revealed(true);
    let identity = ui.state.identity.borrow().clone();
    let (stop, ev_tx) = (ui.batch_stop.clone(), ui.ev_tx.clone());
    thread::spawn(move || run_batch(urls, identity, root, stop, ev_tx));
}

/// Télécharge les éléments actuellement affichés dans `lv` (toute la liste si aucun filtre), après confirmation
/// puis choix du dossier de destination (comme le bouton de téléchargement de l'écran de lecture).
pub(crate) fn download_displayed(ui: &Ui, lv: &ListView) {
    let urls: Vec<String> = (0..lv.filtered.n_items())
        .filter_map(|i| lv.filtered.item(i).and_downcast::<glib::BoxedAnyObject>())
        .filter_map(|o| o.borrow::<Item>().url.clone())
        .collect();
    if urls.is_empty() {
        let _ = ui.ev_tx.try_send(Event::Info("Aucun album à télécharger.".into()));
        return;
    }
    let body = format!(
        "Les {} élément(s) de la liste affichée (filtres compris) seront téléchargés en mp3, un par un, en arrière-plan, \
         dans le dossier que tu vas choisir. \
         Les albums déjà présents dans ce dossier sont ignorés. Cela peut être long, et Bandcamp peut imposer des pauses. \
         Tu peux annuler à tout moment depuis le bandeau en haut de la fenêtre.",
        urls.len()
    );
    let dialog = adw::MessageDialog::builder().transient_for(&ui.window).heading("Télécharger la liste ?").body(body).build();
    dialog.add_responses(&[("cancel", "Annuler"), ("download", "Choisir le dossier…")]);
    dialog.set_response_appearance("download", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let ui = ui.clone();
    dialog.connect_response(None, move |_, resp| {
        if resp == "download" {
            choose_folder_and_download(urls.clone(), &ui);
        }
    });
    dialog.present();
}

/// Demande le dossier de destination (initialement le dossier par défaut), puis lance le téléchargement en lot.
/// Fermer le sélecteur annule sans rien télécharger.
fn choose_folder_and_download(urls: Vec<String>, ui: &Ui) {
    if ui.downloading.get() {
        let _ = ui.ev_tx.try_send(Event::Info("Un téléchargement est déjà en cours.".into()));
        return;
    }
    let dlg = gtk::FileDialog::builder()
        .title("Dossier de téléchargement (mp3)")
        .modal(true)
        .initial_folder(&gtk::gio::File::for_path(bandoxyde::config::download_dir()))
        .build();
    let ui2 = ui.clone();
    dlg.select_folder(Some(&ui.window), None::<&gtk::gio::Cancellable>, move |res| {
        let Ok(file) = res else { return };
        let Some(dest) = file.path() else { return };
        start_batch_download_in(urls, dest, &ui2);
    });
}

/// Thread de fond : télécharge les albums l'un après l'autre. S'arrête sur demande (`stop`, vérifié entre deux
/// albums) ou après 5 échecs de suite ; une page définitivement inaccessible (404, album retiré…) ne compte pas
/// comme une panne.
fn run_batch(
    urls: Vec<String>,
    identity: Option<String>,
    root: std::path::PathBuf,
    stop: Arc<AtomicBool>,
    ev_tx: async_channel::Sender<Event>,
) {
    let total = urls.len();
    let mut summary = BatchSummary { downloaded: 0, skipped: 0, failed: 0, cancelled: false, aborted: None };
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
            let album = bandcamp::fetch_album_auth(url, identity.as_deref())?;
            let label = format!("{} – {}", album.info.artist, album.info.title);
            let _ = ev_tx.send_blocking(Event::BatchProgress { index: i + 1, total, label });
            offline::download_album(&album, &root, identity.as_deref())?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                fails = 0;
                summary.downloaded += 1;
            }
            Err(e) => {
                let msg = format!("{e:#}");
                eprintln!("[batch] {url} : {msg}");
                summary.failed += 1;
                if !is_permanent_page_error(&msg) {
                    fails += 1;
                    last_error = Some(msg);
                }
                if fails >= 5 {
                    summary.aborted = last_error.take();
                    break;
                }
            }
        }
        thread::sleep(Duration::from_millis(1000)); // discret : Bandcamp limite le volume de requêtes
    }
    let _ = ev_tx.send_blocking(Event::BatchDone(summary));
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
