//! Travail de fond des téléchargements : `run_batch` (thread qui télécharge les albums l'un après l'autre), `download_one` (lecture de la page
//! puis écriture sur disque : le seul endroit où les deux s'enchaînent), le bilan `BatchSummary` (message de fin) et les textes d'avancement.
//! Les entrées (confirmations, verrou `downloading`, bandeau) sont dans `mod.rs`.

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
pub(super) fn album_message(title: &str, dir: &Path, saved: usize, total: usize) -> String {
    if saved >= total {
        format!("« {title} » téléchargé : {} ({saved} piste(s) mp3)", dir.display())
    } else {
        format!("« {title} » téléchargé en partie : {} ({saved} piste(s) sur {total}, détails dans le terminal)", dir.display())
    }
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

/// Thread de fond : télécharge les albums l'un après l'autre (un seul pour un album seul). S'arrête sur demande (`stop`, vérifié
/// entre deux pistes : l'album interrompu n'est pas écrit) ou après `BATCH_MAX_FAILS` échecs de suite ; une page définitivement
/// inaccessible (404, album retiré…) ne compte pas comme une panne. `force` : voir `start_download`. Sans `force`, un album présent
/// dans n'importe quelle racine de lecture (`offline_roots`, lue ici : thread de fond) est ignoré.
pub(super) fn run_batch(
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
