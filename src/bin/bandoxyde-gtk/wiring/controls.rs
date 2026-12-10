//! Wiring of the player bar: playback, volume, progress, “+” buttons and queue search.

use crate::prelude::*;

/// Delay after the last move of the progress slider before sending the position to the player.
const SEEK_DELAY: Duration = Duration::from_millis(200);

/// Sends `cmd` to the audio thread on each click on `btn`.
fn send_on_click(btn: &impl IsA<gtk::Button>, tx: &Sender<Cmd>, cmd: Cmd) {
    let tx = tx.clone();
    btn.connect_clicked(move |_| {
        let _ = tx.send(cmd.clone());
    });
}

/// Playback, shuffle, repeat buttons and keyboard shortcuts.
pub(crate) fn wire_playback(ui: &Ui) {
    let Ui { window, tx, .. } = ui.clone();
    let PlayerBar { prev_btn, play_btn, next_btn, shuffle_btn, repeat_btn, .. } = ui.bar.as_ref().clone();
    // --- Playback controls
    send_on_click(&play_btn, &tx, Cmd::Toggle);
    send_on_click(&next_btn, &tx, Cmd::Next);
    send_on_click(&prev_btn, &tx, Cmd::Prev);
    send_on_click(&shuffle_btn, &tx, Cmd::ToggleShuffle);
    send_on_click(&repeat_btn, &tx, Cmd::CycleRepeat);

    // Keyboard shortcuts: Ctrl+S = shuffle, Ctrl+R = cycle the repeat mode.
    {
        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Global);
        let mk = |key: gtk::gdk::Key, cmd: Cmd| {
            let action = gtk::CallbackAction::new(glib::clone!(
                #[strong]
                tx,
                move |_, _| {
                    let _ = tx.send(cmd.clone());
                    glib::Propagation::Proceed
                }
            ));
            gtk::Shortcut::new(Some(gtk::KeyvalTrigger::new(key, gtk::gdk::ModifierType::CONTROL_MASK)), Some(action))
        };
        keys.add_shortcut(mk(gtk::gdk::Key::s, Cmd::ToggleShuffle));
        keys.add_shortcut(mk(gtk::gdk::Key::r, Cmd::CycleRepeat));
        window.add_controller(keys);
    }
}

/// Volume: slider and mute button (a single entry point, `value_changed`).
pub(crate) fn wire_volume(ui: &Ui) {
    let Ui { tx, ev_tx, .. } = ui.clone();
    let PlayerBar { mute_btn, volume, .. } = ui.bar.as_ref().clone();
    // --- Volume (slider + mute): a single entry point, `value_changed`
    let pre_mute = Rc::new(Cell::new(1.0_f64));
    volume.connect_value_changed(glib::clone!(
        #[strong]
        tx,
        #[strong]
        ev_tx,
        #[strong]
        mute_btn,
        #[strong]
        pre_mute,
        move |s| {
            let v = s.value();
            if v > 0.001 {
                pre_mute.set(v);
            }
            mute_btn.set_icon_name(volume_icon(v));
            let _ = tx.send(Cmd::Volume(v as f32));
            let _ = ev_tx.try_send(Event::Volume(v)); // for MPRIS
        }
    ));
    mute_btn.connect_clicked(glib::clone!(
        #[strong]
        volume,
        #[strong]
        pre_mute,
        move |_| {
            if volume.value() > 0.001 {
                volume.set_value(0.0);
            } else {
                volume.set_value(pre_mute.get());
            }
        }
    ));
}

/// Progress bar: seek within the track, debounced.
pub(crate) fn wire_progress(ui: &Ui) {
    let Ui { tx, playback: PlaybackState { seeking, .. }, .. } = ui.clone();
    let PlayerBar { elapsed, progress, .. } = ui.bar.as_ref().clone();
    // --- Progress bar: `change_value` only fires on a user
    // action. We debounce so as to seek only once while dragging.
    let seek_gen = Rc::new(Cell::new(0_u32));
    progress.connect_change_value(glib::clone!(
        #[strong]
        tx,
        #[strong]
        seeking,
        #[strong]
        seek_gen,
        #[strong]
        elapsed,
        move |scale, _, value| {
            let value = value.clamp(0.0, scale.adjustment().upper());
            seeking.set(true);
            elapsed.set_label(&fmt_duration(value));
            let id = seek_gen.get().wrapping_add(1);
            seek_gen.set(id);
            glib::timeout_add_local_once(
                SEEK_DELAY,
                glib::clone!(
                    #[strong]
                    tx,
                    #[strong]
                    seeking,
                    #[strong]
                    seek_gen,
                    move || {
                        if seek_gen.get() == id {
                            let _ = tx.send(Cmd::Seek(value));
                            seeking.set(false);
                        }
                    }
                ),
            );
            glib::Propagation::Proceed
        }
    ));
}

/// “+” buttons: add to a local playlist (bottom bar and header).
pub(crate) fn wire_add_buttons(ui: &Ui) {
    let ui = ui.clone(); // owned value: `glib::clone!` does not apply to a reference
    let Ui {
        state, ev_tx, queue: QueueView { album_header, tracks, now_idx, .. }, playback: PlaybackState { current_page_url, .. }, ..
    } = ui.clone();
    let add_now_btn = ui.bar.add_now_btn.clone();
    // --- “+” in the bottom bar: adds the current track (its /track/… page if known,
    // otherwise the track's album) to a local playlist.
    add_now_btn.connect_clicked(glib::clone!(
        #[strong]
        tracks,
        #[strong]
        now_idx,
        #[strong]
        current_page_url,
        #[strong]
        state,
        #[strong]
        ev_tx,
        move |b| {
            let t = tracks.borrow().get(now_idx.get()).cloned();
            let cp = current_page_url.borrow().clone();
            let url = t
                .as_ref()
                .and_then(|t| t.url.clone().filter(|u| bandcamp::is_https(u)))
                .or_else(|| t.as_ref().and_then(|t| t.album_url.clone().filter(|u| bandcamp::is_https(u))))
                .or_else(|| (!cp.is_empty()).then_some(cp))
                .filter(|u| bandcamp::page_kind(u).is_some());
            if let Some(url) = url {
                add_local_popover(b, url, ev_tx.clone(), state.clone()).popup();
            }
        }
    ));
    // --- “+” in the header: adds the displayed album to a local playlist.
    album_header.add_btn.connect_clicked(glib::clone!(
        #[strong]
        current_page_url,
        #[strong]
        state,
        #[strong]
        ev_tx,
        move |b| {
            let url = current_page_url.borrow().clone();
            if bandcamp::page_kind(&url).is_some() {
                add_local_popover(b, url, ev_tx.clone(), state.clone()).popup();
            }
        }
    ));
    // --- ♥ in the header: adds the displayed album to the Bandcamp wishlist, or removes it if it is already there.
    // (Same action as the “Add to wishlist” entry of the context menus: see `toggle_wishlist`.)
    album_header.wish_btn.connect_clicked(glib::clone!(
        #[strong]
        ui,
        #[strong]
        album_header,
        #[strong]
        current_page_url,
        move |b| {
            let url = current_page_url.borrow().clone();
            let title = album_header.title.label().to_string();
            if toggle_wishlist(&ui, url, title) {
                b.set_sensitive(false); // re-enabled by `Event::Wishlisted`
            }
        }
    ));
}

/// Search in the playback queue.
pub(crate) fn wire_queue_search(ui: &Ui) {
    let Ui { queue: QueueView { search: queue_search, tracks, rows, .. }, .. } = ui.clone();
    // --- Search in the playback queue (filtered rows, case/accent insensitive)
    queue_search.connect_search_changed(glib::clone!(
        #[strong]
        tracks,
        #[strong]
        rows,
        move |s| {
            let q = text::fold(s.text().trim());
            let tr = tracks.borrow();
            for (i, (row, _)) in rows.borrow().iter().enumerate() {
                let Some(t) = tr.get(i) else { continue };
                let visible = q.is_empty() || text::words_match(&text::fold(&format!("{} {} {}", t.title, t.artist, t.album)), &q);
                row.set_visible(visible);
            }
        }
    ));
}
