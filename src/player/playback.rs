//! Ce que l'interface demande au lecteur (`Playback`) et son implémentation pour `Player` : file, lecture, position, ordre,
//! sondage périodique (`Poll`) et enchaînement gapless.

use super::prefetch::{retry_prefetch, track_bytes, track_key};
use super::{Loaded, Player};
use crate::bandcamp::Track;
use crate::diag::{self, debug_enabled};
use crate::requests::{Nav, Progress};
use crate::sequence::RepeatMode;
use anyhow::{anyhow, Result};
use std::time::Duration;

/// Seuil (en secondes avant la fin) à partir duquel on enchaîne la piste suivante dans le
/// même sink (gapless) : la boucle d'interface sonde souvent, la marge est large.
const GAPLESS_AHEAD_SECS: f64 = 3.0;

/// Résultat du sondage périodique de la boucle d'interface (`Player::poll`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Poll {
    /// Lecture en cours (ou aucune piste chargée).
    Playing,
    /// La piste suivante, déjà en file dans le sink (gapless), vient de commencer.
    Advanced(usize),
    /// Le sink est vide : fin de la piste en cours (sans enchaînement) ou fin de file.
    Ended,
}

/// Décide de l'enchaînement gapless (fonction pure, testée) :
/// activé, piste suivante connue, assez proche de la fin de la piste en cours, et surtout pas en
/// mode « répéter le morceau » (la piste en cours doit alors se rejouer, pas laisser place à la suivante).
fn should_append_gapless(gapless: bool, has_next: bool, remaining_secs: f64, repeat: RepeatMode) -> bool {
    gapless && has_next && repeat != RepeatMode::One && remaining_secs <= GAPLESS_AHEAD_SECS
}

/// Ce que l'interface demande au lecteur : `Player` en production, un faux lecteur dans les tests du thread audio
/// (`bin/bandoxyde-gtk/audio.rs`), sans carte son. Les méthodes propres au client terminal (`play_index`, `next_skipping_errors`…)
/// restent des méthodes de `Player`.
pub trait Playback {
    fn set_queue(&mut self, tracks: Vec<Track>);
    fn enqueue(&mut self, tracks: Vec<Track>);
    fn set_identity(&mut self, identity: Option<String>);
    fn request_play(&mut self, index: usize) -> Progress;
    fn request_next(&mut self, auto: bool) -> Progress;
    fn request_previous(&mut self) -> Progress;
    fn poll_load(&mut self) -> Progress;
    fn is_loading(&self) -> bool;
    fn cancel_load(&mut self);
    fn stop(&mut self);
    fn has_sink(&self) -> bool;
    fn is_paused(&self) -> bool;
    fn toggle_pause(&mut self) -> bool;
    fn drain_skipped(&mut self) -> Vec<String>;
    fn seek(&mut self, secs: f64) -> Result<()>;
    fn position(&self) -> f64;
    fn set_volume(&mut self, v: f32);
    fn shuffle(&self) -> bool;
    fn set_shuffle(&mut self, on: bool);
    fn toggle_shuffle(&mut self) -> bool;
    fn repeat(&self) -> RepeatMode;
    fn set_repeat(&mut self, r: RepeatMode);
    fn cycle_repeat(&mut self) -> RepeatMode;
    fn poll(&mut self) -> Poll;
    fn prefetch_next(&self);
}

impl Playback for Player {
    /// Remplace la file (sans lancer la lecture).
    fn set_queue(&mut self, queue: Vec<Track>) {
        self.stop();
        self.requests.cancel(); // une demande en cours portait sur les indices de l'ancienne file
        self.queue = queue;
        self.current = 0;
        self.seq.reset(self.queue.len());
        self.prefetch.clear_slot();
        self.prefetch.clear_fails();
    }

    /// Ajoute des pistes à la fin de la file, sans interrompre la lecture ni changer la piste en cours.
    fn enqueue(&mut self, tracks: Vec<Track>) {
        let by = tracks.len();
        self.queue.extend(tracks);
        self.seq.extend(by);
    }

    /// Cookie de session (ou `None` après déconnexion), utilisé pour renouveler les flux expirés.
    fn set_identity(&mut self, identity: Option<String>) {
        self.identity = identity;
    }

    /// Arrête la lecture et abandonne la piste chaînée en gapless ; la file est conservée.
    fn stop(&mut self) {
        self.appended = None;
        if let Some(s) = self.sink.take() {
            s.stop();
        }
    }

    /// Une piste est chargée (en lecture ou en pause).
    fn has_sink(&self) -> bool {
        self.sink.is_some()
    }

    /// Volume absolu (0.0 – 1.5).
    fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.5);
        if let Some(s) = &self.sink {
            s.set_volume(self.volume);
        }
    }

    /// Demande la lecture de la piste `index` sans bloquer. Octets déjà pré-téléchargés : la piste démarre tout de suite
    /// (`Started`). Sinon le chargement (fichier ou réseau) part dans un fil (`Loading`), la lecture en cours continue
    /// (elle n'est interrompue qu'une fois la nouvelle piste prête : une adresse expirée ne coupe donc pas le son) et
    /// `poll_load` rendra le résultat. Une nouvelle demande abandonne la précédente.
    fn request_play(&mut self, index: usize) -> Progress {
        if index >= self.queue.len() {
            return Progress::Failed { error: anyhow!("index hors file"), auto: false };
        }
        self.drive(|requests, deck| requests.begin(deck, vec![(index, Nav::Forward)], false, false))
    }

    /// Demande la piste suivante, sans bloquer (voir `request_play`), en sautant celles dont le flux est illisible : elles sont
    /// ensuite lisibles par `drain_skipped`. `auto` : fin de piste (enchaînement automatique), où « répéter le morceau » rejoue la
    /// piste en cours.
    fn request_next(&mut self, auto: bool) -> Progress {
        let mut todo: Vec<(usize, Nav)> = Vec::new();
        if auto && self.seq.repeat() == RepeatMode::One && !self.queue.is_empty() {
            todo.push((self.current, Nav::Forward));
        }
        todo.extend(self.seq.candidates().into_iter().map(|i| (i, Nav::Forward)));
        if todo.is_empty() {
            return Progress::EndOfQueue { auto };
        }
        self.drive(|requests, deck| requests.begin(deck, todo, true, auto))
    }

    /// Demande la piste précédente, sans bloquer (voir `request_play`) : en lecture aléatoire, celle jouée juste avant (historique).
    fn request_previous(&mut self) -> Progress {
        match self.seq.back() {
            Some(i) => self.drive(|requests, deck| requests.begin(deck, vec![(i, Nav::Back)], false, false)),
            None => Progress::EndOfQueue { auto: false },
        }
    }

    /// Une demande de lecture attend-elle un téléchargement ?
    fn is_loading(&self) -> bool {
        self.requests.is_loading()
    }

    /// Abandonne la demande de lecture en attente (la lecture en cours n'est pas touchée).
    fn cancel_load(&mut self) {
        self.requests.cancel();
    }

    /// Reprend les téléchargements terminés, sans attendre. Renvoie la suite de la demande en cours : `Started`, `Failed`,
    /// `EndOfQueue`, ou `Loading` si la piste suivante à essayer doit elle aussi être téléchargée ; `Idle` s'il n'y a rien de nouveau.
    fn poll_load(&mut self) -> Progress {
        while let Ok(Loaded { ticket, result }) = self.loaded_rx.try_recv() {
            if let Some(step) = self.drive(|requests, deck| requests.finish(deck, ticket, result)) {
                return step;
            }
        }
        Progress::Idle
    }

    /// Pré-télécharge la piste suivante en arrière-plan (évite le blanc entre deux pistes).
    fn prefetch_next(&self) {
        // Si une piste est déjà enchaînée (gapless), la suivante à préparer est celle d'après.
        let expected = match &self.appended {
            Some((i, _)) => self.seq.after(*i),
            None => self.seq.peek(),
        };
        let Some(expected) = expected else { return };
        let Some(next_ref) = self.queue.get(expected) else { return };
        let key = track_key(next_ref);
        if self.prefetch.has(&key) {
            return;
        }
        if !retry_prefetch(self.prefetch.tries(&key)) {
            return; // URL morte : on arrête de réessayer en boucle
        }
        if !self.prefetch.begin(&key) {
            return; // déjà en cours de téléchargement
        }
        let next = next_ref.clone(); // le clone n'a lieu qu'ici, pas à chaque sondage
        let (pf, identity) = (self.prefetch.clone(), self.identity.clone());
        std::thread::spawn(move || {
            // Même une panique doit lever la réservation (`end`) : sinon la piste resterait « en cours » pour toujours.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| track_bytes(&next, identity.as_deref()))) {
                Ok(Ok((bytes, _))) => pf.put(key.clone(), bytes),
                _ => pf.bump(&key),
            }
            pf.end(&key);
        });
    }

    /// Se déplace dans la piste en cours (en secondes).
    fn seek(&mut self, secs: f64) -> Result<()> {
        if self.sink.is_none() {
            return Ok(());
        }
        let was_paused = self.is_paused();
        let mut secs = secs.max(0.0);
        if let Some(t) = self.current_track() {
            if t.duration_secs > 1.0 {
                secs = secs.min(t.duration_secs - 0.5); // évite de sauter la fin
            }
        }
        self.start_at(Duration::from_secs_f64(secs), was_paused)
    }

    /// Position de lecture dans la piste, en secondes.
    fn position(&self) -> f64 {
        self.sink.as_ref().map_or(0.0, |s| (self.base + s.get_pos()).as_secs_f64())
    }

    /// Vrai si une piste est chargée et en pause.
    fn is_paused(&self) -> bool {
        self.sink.as_ref().is_some_and(|s| s.is_paused())
    }

    /// Lecture aléatoire activée ?
    fn shuffle(&self) -> bool {
        self.seq.shuffle()
    }

    /// Active ou désactive l'aléatoire ; la prochaine piste est repréparée.
    fn set_shuffle(&mut self, on: bool) {
        self.seq.set_shuffle(on);
        self.prefetch_next();
    }

    /// Inverse l'aléatoire et renvoie le nouvel état.
    fn toggle_shuffle(&mut self) -> bool {
        self.set_shuffle(!self.seq.shuffle());
        self.seq.shuffle()
    }

    /// Mode de répétition courant.
    fn repeat(&self) -> RepeatMode {
        self.seq.repeat()
    }

    /// Change le mode de répétition ; la prochaine piste est repréparée (le bouclage de fin de file change).
    fn set_repeat(&mut self, r: RepeatMode) {
        self.seq.set_repeat(r);
        self.prefetch_next(); // le bouclage de fin de file change la « prochaine » piste
    }

    /// Passe au mode de répétition suivant (voir `RepeatMode::cycle`) et le renvoie.
    fn cycle_repeat(&mut self) -> RepeatMode {
        let r = self.seq.repeat().cycle();
        self.set_repeat(r);
        r
    }

    /// Vide la liste des pistes sautées par `next_skipping_errors`.
    fn drain_skipped(&mut self) -> Vec<String> {
        self.requests.drain_skipped()
    }

    /// Bascule pause / lecture ; renvoie vrai si le lecteur est en pause après l'appel.
    fn toggle_pause(&mut self) -> bool {
        match &self.sink {
            Some(s) if s.is_paused() => {
                s.play();
                false
            }
            Some(s) => {
                s.pause();
                true
            }
            None => false,
        }
    }

    /// Sondage périodique de la boucle d'interface :
    /// détecte le démarrage de la piste enchaînée en gapless et les fins de piste.
    fn poll(&mut self) -> Poll {
        if self.sink.is_none() {
            return Poll::Playing;
        }
        let len = self.sink.as_ref().map_or(0, |s| s.len());
        if self.appended.is_some() {
            // La source en file est devenue la source en cours (len est passé de 2 à 1).
            if let Some((i, bytes)) = self.appended.take_if(|_| len == 1) {
                self.current = i;
                self.keep_bytes(i, bytes);
                self.base = Duration::ZERO;
                self.seq.play(i);
                self.prefetch_next();
                if debug_enabled() {
                    diag::report("gapless", format_args!("transition sans blanc vers la piste {i}"));
                }
                return Poll::Advanced(i);
            }
            if len == 0 {
                self.appended = None;
                return Poll::Ended;
            }
            return Poll::Playing; // len == 2 : la piste en cours joue encore
        }
        let (empty, paused) = self.sink.as_ref().map_or((true, false), |s| (s.empty(), s.is_paused()));
        if empty {
            return Poll::Ended;
        }
        if !paused && self.gapless {
            let remaining = self.current_track().map(|t| t.duration_secs - self.position()).unwrap_or(0.0);
            let expected = self.seq.peek();
            if should_append_gapless(true, expected.is_some(), remaining, self.seq.repeat()) {
                if let Some(idx) = expected {
                    self.try_append(idx);
                }
            }
        }
        Poll::Playing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gapless_seuil_et_repeat_one() {
        use RepeatMode::*;
        assert!(should_append_gapless(true, true, 2.0, Off));
        assert!(should_append_gapless(true, true, 2.0, All));
        assert!(!should_append_gapless(true, true, 10.0, Off)); // trop tôt
        assert!(!should_append_gapless(true, false, 2.0, Off)); // pas de suivante
        assert!(!should_append_gapless(false, true, 2.0, Off)); // désactivé
                                                                // « répéter le morceau » : jamais d'enchaînement sur la piste suivante
        assert!(!should_append_gapless(true, true, 2.0, One));
    }
}
