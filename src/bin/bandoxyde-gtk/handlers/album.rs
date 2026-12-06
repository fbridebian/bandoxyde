//! Chargement d'un album ou d'une playlist dans l'onglet Lecteur, et ajout à la file.

use crate::prelude::*;

/// Ajoute à la liste de l'onglet Lecteur les lignes des pistes `new`, qui occupent les places `start..` de la file.
fn append_track_rows(
    list: &gtk::ListBox,
    rows: &Rc<RefCell<Vec<(adw::ActionRow, gtk::Label)>>>,
    tx: &Sender<Cmd>,
    start: usize,
    new: &[Track],
) {
    for (k, t) in new.iter().enumerate() {
        let i = start + k;
        let subtitle = if t.album.is_empty() {
            format!("{} · {}", t.artist, fmt_duration(t.duration_secs))
        } else {
            format!("{} — {} · {}", t.artist, t.album, fmt_duration(t.duration_secs))
        };
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&t.title))
            .subtitle(glib::markup_escape_text(&subtitle))
            .activatable(true)
            .build();
        let num = gtk::Label::new(Some(&t.number.to_string()));
        num.add_css_class("dim-label");
        num.add_css_class("queue-num");
        num.set_width_chars(3);
        row.add_prefix(&num);
        let tx = tx.clone();
        row.connect_activated(move |_| {
            let _ = tx.send(Cmd::Play(i));
        });
        list.append(&row);
        rows.borrow_mut().push((row, num));
    }
}

/// Chargement d'un album ou d'une playlist dans l'onglet Lecteur.
pub(super) fn on_album(ui: &Ui, ev: Event) {
    let Ui { toasts, covers, queue: QueueView { album_header, .. }, playback: PlaybackState { header_url, current_page_url, .. }, .. } = ui;
    match ev {
        Event::Queue(Ok(album)) => enqueue_album(ui, album),
        Event::Queue(Err(msg)) => toasts.add_toast(toast(&msg)),
        Event::Tracks(Ok(album)) => load_album(ui, album),
        Event::Tracks(Err(msg)) => {
            ui.set_loading(false);
            toasts.add_toast(toast(&msg));
        }
        Event::AlbumInfo { url, result } => {
            // Une autre piste est passée entre-temps : on ignore.
            if url != *header_url.borrow() {
                return;
            }
            match result {
                Ok(info) => {
                    set_album(album_header, &info, covers);
                    // Les boutons de l'en-tête (♥, +, téléchargement) doivent viser l'album affiché.
                    *current_page_url.borrow_mut() = bandcamp::page_kind(&url).map(|_| url.clone()).unwrap_or_default();
                    sync_header_buttons(ui);
                }
                Err(msg) => toasts.add_toast(toast(&msg)),
            }
        }
        _ => {}
    }
}

/// Ajoute les pistes d'un album à la fin de la file (une file vide charge l'album comme d'habitude).
fn enqueue_album(ui: &Ui, album: Album) {
    let Ui {
        toasts,
        tx,
        playback: PlaybackState { header_url, .. },
        queue: QueueView { tracks, rows, list, search: queue_search, .. },
        ..
    } = ui;
    // File vide : rien à compléter, l'album est chargé et lu comme d'habitude.
    if tracks.borrow().is_empty() {
        return load_album(ui, album);
    }
    let start = tracks.borrow().len();
    // Les pistes d'un album chargé seul n'ont pas d'`album_url` (« l'album est déjà affiché en entier ») :
    // sans elle, `Event::Now` ne sait pas que l'en-tête doit changer quand la lecture passe d'un album
    // à l'autre. On la renseigne donc des deux côtés : pour les pistes déjà en file (album affiché
    // actuellement) et pour celles qu'on ajoute (leur propre album).
    {
        let shown = header_url.borrow().clone();
        if !shown.is_empty() {
            for t in tracks.borrow_mut().iter_mut().filter(|t| t.album_url.is_none()) {
                t.album_url = Some(shown.clone());
            }
        }
    }
    let new_url = album.info.url.clone();
    let mut added = album.tracks;
    for (k, t) in added.iter_mut().enumerate() {
        t.number = (start + k) as u32 + 1; // numérotation à la suite de la file
        if t.album_url.is_none() && !new_url.is_empty() {
            t.album_url = Some(new_url.clone());
        }
    }
    append_track_rows(list, rows, tx, start, &added);
    tracks.borrow_mut().extend(added.iter().cloned());
    sync_queue_buttons(ui);
    let n = added.len();
    let _ = tx.send(Cmd::Enqueue(added));
    queue_search.emit_by_name::<()>("search-changed", &[]); // le filtre de la file s'applique aussi aux nouvelles lignes
    toasts.add_toast(toast(&format!("{n} piste(s) ajoutée(s) à la file")));
}

/// Remplace la file par les pistes d'un album ou d'une playlist, et met l'en-tête à jour.
fn load_album(ui: &Ui, album: Album) {
    let Ui {
        covers,
        state,
        start_tab_pending,
        tx,
        queue: QueueView { list, album_header, tracks, rows, .. },
        playback: PlaybackState { album_art, header_url, current_page_url, .. },
        ..
    } = ui;
    let now_cover = &ui.bar.now_cover;
    let Album { info, tracks: new_tracks } = album;
    set_album(album_header, &info, covers);
    *header_url.borrow_mut() = info.url.clone();
    // Page album/morceau chargée (vide si playlist) : active le « + » de l'en-tête.
    *current_page_url.borrow_mut() = bandcamp::page_kind(&info.url).map(|_| info.url.clone()).unwrap_or_default();
    sync_header_buttons(ui);
    covers.show(now_cover, info.art_url.as_deref());
    *album_art.borrow_mut() = info.art_url.clone();
    ui.set_loading(false);
    // L'onglet affiché ne change pas : la barre du bas montre ce qui joue (un clic dessus ouvre le Lecteur).
    start_tab_pending.set(false); // lancer un album vaut choix d'onglet : la vérification de session ne doit plus déplacer la personne
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    rows.borrow_mut().clear();
    append_track_rows(list, rows, tx, 0, &new_tracks);
    *tracks.borrow_mut() = new_tracks.clone();
    sync_queue_buttons(ui);
    // Pré-chargement des infos d'album des premières pistes distinctes (lecture de playlist).
    {
        let identity = identity(state);
        let mut seen: HashSet<String> = HashSet::new();
        for t in &new_tracks {
            if let Some(au) = &t.album_url {
                if seen.insert(au.clone()) {
                    infocache::prefetch(au, identity.as_deref());
                }
                if seen.len() >= 3 {
                    break;
                }
            }
        }
    }
    let _ = tx.send(Cmd::Load(new_tracks));
}
