//! MPRIS : touches multimédia, applet du bureau, `playerctl`. Facultatif : l'application
//! fonctionne sans (pas de bus de session, etc.).

use crate::prelude::*;

/// Déclare le lecteur sur le bus D-Bus de session et relie ses commandes à celles du thread audio.
pub(crate) async fn setup(ui: &Ui) -> Option<MprisPlayer> {
    let Ui { tx, playback: PlaybackState { cur_pos, playing, .. }, .. } = ui.clone();
    let volume = ui.bar.volume.clone();

    match MprisPlayer::builder(APP_ID)
        .identity(APP_NAME)
        .desktop_entry(APP_ID)
        .can_play(true)
        .can_pause(true)
        .can_seek(true)
        .can_control(true)
        .build()
        .await
    {
        Ok(p) => {
            p.connect_play_pause(glib::clone!(
                #[strong]
                tx,
                move |_| {
                    let _ = tx.send(Cmd::Toggle);
                }
            ));
            p.connect_play(glib::clone!(
                #[strong]
                tx,
                #[strong]
                playing,
                move |_| {
                    if !playing.get() {
                        let _ = tx.send(Cmd::Toggle);
                    }
                }
            ));
            p.connect_pause(glib::clone!(
                #[strong]
                tx,
                #[strong]
                playing,
                move |_| {
                    if playing.get() {
                        let _ = tx.send(Cmd::Toggle);
                    }
                }
            ));
            p.connect_stop(glib::clone!(
                #[strong]
                tx,
                move |_| {
                    let _ = tx.send(Cmd::Stop);
                }
            ));
            p.connect_next(glib::clone!(
                #[strong]
                tx,
                move |_| {
                    let _ = tx.send(Cmd::Next);
                }
            ));
            p.connect_previous(glib::clone!(
                #[strong]
                tx,
                move |_| {
                    let _ = tx.send(Cmd::Prev);
                }
            ));
            p.connect_seek(glib::clone!(
                #[strong]
                tx,
                #[strong]
                cur_pos,
                move |_, offset| {
                    let target = cur_pos.get() + offset.as_micros() as f64 / 1_000_000.0;
                    let _ = tx.send(Cmd::Seek(target.max(0.0)));
                }
            ));
            p.connect_set_position(glib::clone!(
                #[strong]
                tx,
                move |_, _id, pos| {
                    let _ = tx.send(Cmd::Seek((pos.as_micros() as f64 / 1_000_000.0).max(0.0)));
                }
            ));
            p.connect_set_volume(glib::clone!(
                #[strong]
                volume,
                move |_, v| volume.set_value(v.clamp(0.0, 1.0))
            ));
            // L'applet/bureau peut changer shuffle/répétition : on reflète dans le lecteur.
            p.connect_set_shuffle(glib::clone!(
                #[strong]
                tx,
                move |_, on| {
                    let _ = tx.send(Cmd::SetShuffle(on));
                }
            ));
            p.connect_set_loop_status(glib::clone!(
                #[strong]
                tx,
                move |_, ls| {
                    let r = match ls {
                        LoopStatus::None => RepeatMode::Off,
                        LoopStatus::Track => RepeatMode::One,
                        LoopStatus::Playlist => RepeatMode::All,
                    };
                    let _ = tx.send(Cmd::SetRepeat(r));
                }
            ));
            glib::spawn_future_local(p.run());
            Some(p)
        }
        Err(e) => {
            eprintln!("[mpris] indisponible : {e}");
            None
        }
    }
}
