//! Loading an album or a playlist into the Player tab, and adding to the queue.

use crate::prelude::*;

/// Adds to the Player tab's list the rows of the tracks `new`, which take places `start..` of the queue.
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

/// Loading an album or a playlist into the Player tab.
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
            // Another track has been started in the meantime: ignored.
            if url != *header_url.borrow() {
                return;
            }
            match result {
                Ok(info) => {
                    set_album(album_header, &info, covers);
                    // The header buttons (♥, +, download) must target the displayed album.
                    *current_page_url.borrow_mut() = bandcamp::page_kind(&url).map(|_| url.clone()).unwrap_or_default();
                    sync_header_buttons(ui);
                }
                Err(msg) => toasts.add_toast(toast(&msg)),
            }
        }
        _ => {}
    }
}

/// Appends an album's tracks to the end of the queue (an empty queue loads the album as usual).
fn enqueue_album(ui: &Ui, album: Album) {
    let Ui {
        toasts,
        tx,
        playback: PlaybackState { header_url, .. },
        queue: QueueView { tracks, rows, list, search: queue_search, .. },
        ..
    } = ui;
    // Empty queue: nothing to complete, the album is loaded and played as usual.
    if tracks.borrow().is_empty() {
        return load_album(ui, album);
    }
    let start = tracks.borrow().len();
    // The tracks of an album loaded alone have no `album_url` (“the album is already shown in full”):
    // without it, `Event::Now` does not know that the header must change when playback moves from one album
    // to the next. It is therefore filled in on both sides: for the tracks already in the queue (album displayed
    // at the moment) and for those being added (their own album).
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
        t.number = (start + k) as u32 + 1; // numbering follows on from the queue
        if t.album_url.is_none() && !new_url.is_empty() {
            t.album_url = Some(new_url.clone());
        }
    }
    append_track_rows(list, rows, tx, start, &added);
    tracks.borrow_mut().extend(added.iter().cloned());
    sync_queue_buttons(ui);
    let n = added.len();
    let _ = tx.send(Cmd::Enqueue(added));
    queue_search.emit_by_name::<()>("search-changed", &[]); // the queue's filter also applies to the new rows
    toasts.add_toast(toast(&format!("{n} track(s) added to the queue")));
}

/// Replaces the queue with the tracks of an album or a playlist, and updates the header.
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
    // Album/track page loaded (empty for a playlist): enables the header's “+”.
    *current_page_url.borrow_mut() = bandcamp::page_kind(&info.url).map(|_| info.url.clone()).unwrap_or_default();
    sync_header_buttons(ui);
    covers.show(now_cover, info.art_url.as_deref());
    *album_art.borrow_mut() = info.art_url.clone();
    ui.set_loading(false);
    // The displayed tab does not change: the bottom bar shows what is playing (a click on it opens the Player).
    start_tab_pending.set(false); // starting an album counts as choosing a tab: the session check must no longer move the person
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    rows.borrow_mut().clear();
    append_track_rows(list, rows, tx, 0, &new_tracks);
    *tracks.borrow_mut() = new_tracks.clone();
    sync_queue_buttons(ui);
    // Preloading the album infos of the first distinct tracks (playlist playback).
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
