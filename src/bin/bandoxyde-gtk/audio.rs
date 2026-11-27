//! Thread audio : possède le `Player` (rodio n'est pas `Send`) et traduit commandes ↔ événements.

use crate::prelude::*;

/// Boucle du thread audio : elle possède le `Player` (pas `Send`), exécute les `Cmd` de l'interface et lui renvoie des `Event`.
pub(crate) fn audio_thread(cmd_rx: mpsc::Receiver<Cmd>, ev_tx: async_channel::Sender<Event>) {
    // Une panique ici couperait la lecture sans rien dire : on prévient l'utilisateur (le thread ne redémarre pas).
    let _panic_guard = DoneGuard::on_panic(&ev_tx, || {
        Event::Error(format!("Le lecteur audio s'est arrêté ({INTERNAL_ERROR}). Redémarre l'application pour retrouver la lecture."))
    });
    let send = |e: Event| {
        let _ = ev_tx.send_blocking(e);
    };
    let mut player = match Player::new(vec![]) {
        Ok(p) => p,
        Err(e) => return send(Event::Error(format!("{e:#}"))),
    };

    loop {
        match cmd_rx.recv_timeout(Duration::from_millis(250)) {
            Ok(cmd) => {
                let res: anyhow::Result<()> = (|| {
                    match cmd {
                        Cmd::Load(tracks) => {
                            player.set_queue(tracks);
                            player.play_index(0)?;
                            send(Event::Now(0));
                        }
                        Cmd::Enqueue(tracks) => player.enqueue(tracks),
                        Cmd::Play(i) => {
                            player.play_index(i)?;
                            send(Event::Now(i));
                        }
                        Cmd::Toggle => {
                            if player.has_sink() {
                                send(Event::Paused(player.toggle_pause()));
                            }
                        }
                        Cmd::Stop => {
                            player.stop();
                            send(Event::Ended);
                        }
                        Cmd::Next => {
                            let more = player.next_skipping_errors()?;
                            for s in player.drain_skipped() {
                                send(Event::Error(format!("Piste sautée (flux illisible) : {s}")));
                            }
                            if more {
                                send(Event::Now(player.current_index()));
                            }
                        }
                        Cmd::Prev => {
                            player.previous()?;
                            send(Event::Now(player.current_index()));
                        }
                        Cmd::Seek(secs) => {
                            player.seek(secs)?;
                            send(Event::Seeked(player.position()));
                        }
                        Cmd::Volume(v) => player.set_volume(v),
                        Cmd::ToggleShuffle => {
                            let on = player.toggle_shuffle();
                            send(Event::Modes(on, player.repeat()));
                        }
                        Cmd::CycleRepeat => {
                            let r = player.cycle_repeat();
                            send(Event::Modes(player.shuffle(), r));
                        }
                        Cmd::SetShuffle(on) => {
                            player.set_shuffle(on);
                            send(Event::Modes(on, player.repeat()));
                        }
                        Cmd::SetRepeat(r) => {
                            player.set_repeat(r);
                            send(Event::Modes(player.shuffle(), r));
                        }
                        Cmd::Identity(id) => player.set_identity(id),
                    }
                    Ok(())
                })();
                if let Err(e) = res {
                    send(Event::Error(format!("{e:#}")));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                match player.poll() {
                    // Piste suivante déjà enchaînée en gapless : elle vient de commencer.
                    Poll::Advanced(i) => {
                        send(Event::Now(i));
                    }
                    Poll::Ended => {
                        // Enchaînement automatique des pistes (repeat One = rejoue la piste),
                        // en sautant les flux illisibles.
                        match player.next_auto_skipping_errors() {
                            Ok(true) => {
                                for s in player.drain_skipped() {
                                    send(Event::Error(format!("Piste sautée (flux illisible) : {s}")));
                                }
                                send(Event::Now(player.current_index()));
                            }
                            Ok(false) => {
                                player.stop();
                                send(Event::Ended);
                            }
                            Err(e) => {
                                player.stop(); // évite de rejouer l'erreur en boucle
                                send(Event::Error(format!("{e:#}")));
                            }
                        }
                    }
                    Poll::Playing => {
                        if player.has_sink() && !player.is_paused() {
                            player.prefetch_next(); // relance si le pré-chargement a échoué
                            send(Event::Position(player.position()));
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}
