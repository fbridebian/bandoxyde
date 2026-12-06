use super::batch::album_message;
use super::*;

fn summary() -> BatchSummary {
    BatchSummary { downloaded: 12, skipped: 3, failed: 0, cancelled: false, aborted: None, partial: 0, failure: None, last_ok: None }
}

#[test]
fn dedoublonnage_garde_l_ordre_et_la_premiere_occurrence() {
    let urls = ["b", "a", "b", "c", "a"].map(String::from).to_vec();
    assert_eq!(dedup_urls(urls), ["b", "a", "c"]);
    assert!(dedup_urls(vec![]).is_empty());
}

#[test]
fn corps_du_lot_donne_nombre_sujet_et_dossier() {
    let body = batch_body(12, "album(s) de « X »", Path::new("/musique"));
    assert!(body.starts_with("Les 12 album(s) de « X » seront téléchargés"));
    assert!(body.contains("(/musique)") && body.contains("annuler"));
}

#[test]
fn message_quand_c_est_termine() {
    assert_eq!(summary().message(), "Téléchargement terminé : 12 album(s) téléchargé(s), 3 déjà présent(s).");
}

#[test]
fn message_omet_les_parties_vides() {
    let s = BatchSummary { skipped: 0, ..summary() };
    assert_eq!(s.message(), "Téléchargement terminé : 12 album(s) téléchargé(s).");
}

#[test]
fn lot_d_un_album_reprend_le_message_d_album_seul() {
    let one = "« T » téléchargé : /x (3 piste(s) mp3)";
    let s = BatchSummary { downloaded: 1, skipped: 0, last_ok: Some(one.into()), ..summary() };
    assert_eq!(s.message(), one);
    // Dès qu'il y a autre chose à dire (album déjà présent, échec…), le bilan reprend.
    let s = BatchSummary { skipped: 1, ..s };
    assert!(s.message().starts_with("Téléchargement terminé : 1 album(s) téléchargé(s), 1 déjà présent(s)"));
}

#[test]
fn lot_tout_en_echec_ne_dit_pas_termine() {
    let s = BatchSummary { downloaded: 0, skipped: 0, failed: 2, ..summary() };
    assert_eq!(s.message(), "Téléchargement échoué : 2 en échec (détails dans le terminal).");
    let s = BatchSummary { failed: 1, failure: Some("HTTP 404".into()), ..s };
    assert_eq!(s.message(), "Téléchargement échoué : 1 en échec (HTTP 404).");
}

#[test]
fn lot_avec_albums_partiels_ou_echecs_signale_les_erreurs() {
    let s = BatchSummary { partial: 1, ..summary() };
    let expected = "Téléchargement terminé avec des erreurs : 12 album(s) téléchargé(s), 3 déjà présent(s), 1 incomplet(s)";
    assert!(s.message().starts_with(expected));
    let s = BatchSummary { failed: 3, ..summary() };
    assert!(s.message().starts_with("Téléchargement terminé avec des erreurs") && s.message().contains("3 en échec"));
    let s = BatchSummary { downloaded: 0, skipped: 0, cancelled: true, ..summary() };
    assert_eq!(s.message(), "Téléchargement annulé : 0 album(s) téléchargé(s).");
}

#[test]
fn titre_de_progression_sans_compteur_pour_un_album_seul() {
    assert_eq!(progress_title(1, 1, "A – B (piste 2/9)"), "Téléchargement : A – B (piste 2/9)");
    assert_eq!(progress_title(3, 12, "A – B"), "Téléchargement 3/12 : A – B");
}

#[test]
fn message_d_album_dit_combien_de_pistes_obtenues() {
    let dir = Path::new("/musique/A/T");
    assert_eq!(album_message("T", dir, 9, 9), "« T » téléchargé : /musique/A/T (9 piste(s) mp3)");
    let partial = "« T » téléchargé en partie : /musique/A/T (7 piste(s) sur 9, détails dans le terminal)";
    assert_eq!(album_message("T", dir, 7, 9), partial);
}

#[test]
fn message_signale_echecs_annulation_et_abandon() {
    let s = BatchSummary { failed: 2, cancelled: true, ..summary() };
    assert!(s.message().starts_with("Téléchargement annulé"));
    assert!(s.message().contains("2 en échec"));
    let s = BatchSummary { aborted: Some("HTTP 429".into()), ..summary() };
    assert!(s.message().contains("interrompu") && s.message().contains("HTTP 429"));
}
