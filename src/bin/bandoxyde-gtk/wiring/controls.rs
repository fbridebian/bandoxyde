//! Câblage de la barre du lecteur : lecture, volume, progression, boutons « + » et recherche dans la file.

use crate::prelude::*;

/// Délai après le dernier déplacement du curseur de progression avant d'envoyer la position au lecteur.
const SEEK_DELAY: Duration = Duration::from_millis(200);

/// Envoie `cmd` au thread audio à chaque clic sur `btn`.
fn send_on_click(btn: &impl IsA<gtk::Button>, tx: &Sender<Cmd>, cmd: Cmd) {
    let tx = tx.clone();
    btn.connect_clicked(move |_| {
        let _ = tx.send(cmd.clone());
    });
}

/// Boutons de lecture, lecture aléatoire, répétition et raccourcis clavier.
pub(crate) fn wire_playback(ui: &Ui) {
    let Ui { window, tx, .. } = ui.clone();
    let PlayerBar { prev_btn, play_btn, next_btn, shuffle_btn, repeat_btn, .. } = ui.bar.as_ref().clone();
    // --- Contrôles de lecture
    send_on_click(&play_btn, &tx, Cmd::Toggle);
    send_on_click(&next_btn, &tx, Cmd::Next);
    send_on_click(&prev_btn, &tx, Cmd::Prev);
    send_on_click(&shuffle_btn, &tx, Cmd::ToggleShuffle);
    send_on_click(&repeat_btn, &tx, Cmd::CycleRepeat);

    // Raccourcis clavier : Ctrl+S = shuffle, Ctrl+R = cycler la répétition.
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

/// Volume : curseur et bouton muet (un seul point d'entrée, `value_changed`).
pub(crate) fn wire_volume(ui: &Ui) {
    let Ui { tx, ev_tx, .. } = ui.clone();
    let PlayerBar { mute_btn, volume, .. } = ui.bar.as_ref().clone();
    // --- Volume (curseur + mute) : un seul point d'entrée, `value_changed`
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
            let _ = ev_tx.try_send(Event::Volume(v)); // pour MPRIS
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

/// Barre de progression : déplacement dans le morceau, temporisé.
pub(crate) fn wire_progress(ui: &Ui) {
    let Ui { tx, playback: PlaybackState { seeking, .. }, .. } = ui.clone();
    let PlayerBar { elapsed, progress, .. } = ui.bar.as_ref().clone();
    // --- Barre de progression : `change_value` ne se déclenche que sur action de
    // l'utilisateur. On temporise pour ne chercher qu'une fois quand on glisse.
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

/// Boutons « + » : ajout à une playlist locale (barre du bas et en-tête).
pub(crate) fn wire_add_buttons(ui: &Ui) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui {
        state, ev_tx, queue: QueueView { album_header, tracks, now_idx, .. }, playback: PlaybackState { current_page_url, .. }, ..
    } = ui.clone();
    let add_now_btn = ui.bar.add_now_btn.clone();
    // --- « + » barre du bas : ajoute le morceau en cours (sa page /track/… si connue,
    // sinon l'album du morceau) à une playlist locale.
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
                .and_then(|t| t.url.clone().filter(|u| u.starts_with("https://")))
                .or_else(|| t.as_ref().and_then(|t| t.album_url.clone().filter(|u| u.starts_with("https://"))))
                .or_else(|| (!cp.is_empty()).then_some(cp))
                .filter(|u| bandcamp::page_kind(u).is_some());
            if let Some(url) = url {
                add_local_popover(b, url, ev_tx.clone(), state.clone()).popup();
            }
        }
    ));
    // --- « + » de l'en-tête : ajoute l'album affiché à une playlist locale.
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
    // --- ♥ de l'en-tête : ajoute l'album affiché aux souhaits Bandcamp, ou l'en retire s'il y est déjà.
    // (Même action que l'entrée « Ajouter aux souhaits » des menus contextuels : voir `toggle_wishlist`.)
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
                b.set_sensitive(false); // réactivé par `Event::Wishlisted`
            }
        }
    ));
}

/// Recherche dans la file de lecture.
pub(crate) fn wire_queue_search(ui: &Ui) {
    let Ui { queue: QueueView { search: queue_search, tracks, rows, .. }, .. } = ui.clone();
    // --- Recherche dans la file de lecture (lignes filtrées, insensible casse/accents)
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
