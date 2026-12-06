//! Événements de lecture : piste en cours, pause, position, volume, modes, fin de lecture (met aussi MPRIS à jour).

use crate::prelude::*;

/// Lecture : piste en cours, pause, position, volume, modes, fin de lecture (met aussi MPRIS à jour).
pub(super) async fn on_playback(ui: &Ui, mpris: &Option<MprisPlayer>, ev: Event) {
    let Ui { playback: PlaybackState { cur_pos, playing, seeking, .. }, .. } = ui;
    let PlayerBar { elapsed, progress, now_sub, play_btn, shuffle_btn, repeat_btn, .. } = ui.bar.as_ref();
    match ev {
        Event::Now(idx) => on_now(ui, mpris, idx).await,
        Event::Paused(p) => {
            playing.set(!p);
            play_btn.set_icon_name(if p { "media-playback-start-symbolic" } else { "media-playback-pause-symbolic" });
            if let Some(m) = &mpris {
                let _ = m.set_playback_status(if p { PlaybackStatus::Paused } else { PlaybackStatus::Playing }).await;
            }
        }
        Event::Position(p) => {
            cur_pos.set(p);
            if !seeking.get() {
                progress.set_value(p);
                elapsed.set_label(&fmt_duration(p));
            }
            if let Some(m) = &mpris {
                m.set_position(micros(p)); // pas de signal : les clients interrogent la position
            }
        }
        Event::Seeked(p) => {
            cur_pos.set(p);
            progress.set_value(p);
            elapsed.set_label(&fmt_duration(p));
            if let Some(m) = &mpris {
                let _ = m.seeked(micros(p)).await;
            }
        }
        Event::Volume(v) => {
            if let Some(m) = &mpris {
                let _ = m.set_volume(v).await;
            }
        }
        Event::Modes(shuffle, repeat) => {
            shuffle_btn.set_active(shuffle);
            repeat_btn.set_active(repeat != RepeatMode::Off);
            repeat_btn.set_icon_name(match repeat {
                RepeatMode::One => "media-playlist-repeat-song-symbolic",
                _ => "media-playlist-repeat-symbolic",
            });
            repeat_btn.set_tooltip_text(Some(&format!("{} (Ctrl+R)", repeat.label())));
            if let Some(m) = &mpris {
                let _ = m.set_shuffle(shuffle).await;
                let _ = m
                    .set_loop_status(match repeat {
                        RepeatMode::Off => LoopStatus::None,
                        RepeatMode::All => LoopStatus::Playlist,
                        RepeatMode::One => LoopStatus::Track,
                    })
                    .await;
            }
        }
        Event::Ended => {
            playing.set(false);
            cur_pos.set(0.0);
            play_btn.set_icon_name("media-playback-start-symbolic");
            now_sub.set_label(if ui.queue.tracks.borrow().is_empty() { "" } else { "Lecture terminée" }); // file vidée : rien à dire
            progress.set_value(0.0);
            elapsed.set_label("0:00");
            if let Some(m) = &mpris {
                let _ = m.set_playback_status(PlaybackStatus::Stopped).await;
            }
        }
        _ => {}
    }
}

/// Une nouvelle piste devient la piste en cours : lignes de la file, titre, pochette, en-tête de l'album, durée, MPRIS.
async fn on_now(ui: &Ui, mpris: &Option<MprisPlayer>, idx: usize) {
    let Ui {
        covers,
        state,
        ev_tx,
        queue: QueueView { tracks, rows, now_idx, .. },
        playback: PlaybackState { cur_pos, album_art, header_url, playing, .. },
        ..
    } = ui;
    let PlayerBar { elapsed, total, progress, now_title, now_sub, now_cover, play_btn, .. } = ui.bar.as_ref();
    now_idx.set(idx);
    // Clone : aucun borrow de `tracks` ne doit rester actif pendant les await MPRIS
    // ci-dessous (un borrow_mut d'un callback du main context paniquerait sinon).
    let tr: Vec<bandcamp::Track> = tracks.borrow().clone();
    for (j, (row, num)) in rows.borrow().iter().enumerate() {
        if let Some(t) = tr.get(j) {
            if j == idx {
                num.set_label("▶");
                row.add_css_class("queue-current");
            } else {
                num.set_label(&t.number.to_string());
                row.remove_css_class("queue-current");
            }
        }
    }
    scroll_to_current(ui); // la ligne jouée reste visible (pas de saut si elle l'est déjà)
    playing.set(true);
    cur_pos.set(0.0);
    play_btn.set_icon_name("media-playback-pause-symbolic");
    if let Some(t) = tr.get(idx) {
        now_title.set_label(&t.title);
        now_sub.set_label(&format!("{} — {}", t.artist, t.album));
        // Pochette de la piste en cours (dans une playlist, elle peut différer de l'album).
        let art = t.art_url.clone().or_else(|| album_art.borrow().clone());
        covers.show(now_cover, art.as_deref());
        // En lecture de playlist, l'en-tête reprend les infos complètes de l'album
        // de la piste en cours (date de sortie, tags, à propos, crédits, lien),
        // comme en lecture d'album direct.
        if let Some(au) = t.album_url.clone() {
            if au != *header_url.borrow() {
                *header_url.borrow_mut() = au.clone();
                let identity = identity(state);
                spawn_event(ev_tx, move || {
                    // Cache disque : instantané si déjà vu, sinon réseau + mise en cache.
                    let r = infocache::album_info(&au, identity.as_deref()).map_err(err_text);
                    Event::AlbumInfo { url: au, result: r }
                });
            }
        }
        // Pré-chargement des infos de l'album de la piste suivante (cache disque).
        if let Some(nt) = tr.get(idx + 1) {
            if let Some(nau) = nt.album_url.clone() {
                infocache::prefetch(&nau, state.identity.borrow().as_deref());
            }
        }
        progress.set_range(0.0, t.duration_secs.max(1.0));
        progress.set_value(0.0);
        elapsed.set_label("0:00");
        total.set_label(&fmt_duration(t.duration_secs));
        if let Some(m) = &mpris {
            let mut md = Metadata::builder()
                .title(t.title.clone())
                .artist([t.artist.clone()])
                .album(t.album.clone())
                .length(micros(t.duration_secs));
            if let Ok(id) = TrackId::try_from(format!("/io/github/bandoxyde/track/{idx}")) {
                md = md.trackid(id);
            }
            if let Some(u) = t.art_url.clone().or_else(|| album_art.borrow().clone()) {
                md = md.art_url(u);
            }
            let _ = m.set_metadata(md.build()).await;
            m.set_position(Time::ZERO);
            let _ = m.set_can_go_previous(idx > 0).await;
            let _ = m.set_can_go_next(idx + 1 < tr.len()).await;
            let _ = m.set_playback_status(PlaybackStatus::Playing).await;
        }
    }
}
