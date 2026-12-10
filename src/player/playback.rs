//! What the interface asks of the player (`Playback`) and its implementation for `Player`: queue, playback, position, order,
//! periodic poll (`Poll`) and gapless chaining.

use super::prefetch::{retry_prefetch, track_bytes, track_key};
use super::{Loaded, Player};
use crate::bandcamp::Track;
use crate::diag::{self, debug_enabled};
use crate::requests::{Nav, Progress};
use crate::sequence::RepeatMode;
use anyhow::{anyhow, Result};
use std::time::Duration;

/// Threshold (in seconds before the end) from which the next track is chained into the
/// same sink (gapless): the interface loop polls often, so the margin is wide.
const GAPLESS_AHEAD_SECS: f64 = 3.0;

/// Result of the interface loop's periodic poll (`Player::poll`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Poll {
    /// Playing (or no track loaded).
    Playing,
    /// The next track, already queued in the sink (gapless), has just started.
    Advanced(usize),
    /// The sink is empty: end of the current track (without chaining) or end of queue.
    Ended,
}

/// Decides on gapless chaining (pure function, tested):
/// enabled, next track known, close enough to the end of the current track, and above all not in
/// “repeat the track” mode (the current track must then replay, not give way to the next one).
fn should_append_gapless(gapless: bool, has_next: bool, remaining_secs: f64, repeat: RepeatMode) -> bool {
    gapless && has_next && repeat != RepeatMode::One && remaining_secs <= GAPLESS_AHEAD_SECS
}

/// What the interface asks of the player: `Player` in production, a fake player in the audio thread tests
/// (`bin/bandoxyde-gtk/audio.rs`), without a sound card. The methods specific to the terminal client (`play_index`, `next_skipping_errors`…)
/// remain methods of `Player`.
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
    /// Replaces the queue (without starting playback).
    fn set_queue(&mut self, queue: Vec<Track>) {
        self.stop();
        self.requests.cancel(); // a pending request referred to the old queue's indices
        self.queue = queue;
        self.current = 0;
        self.seq.reset(self.queue.len());
        self.prefetch.clear_slot();
        self.prefetch.clear_fails();
    }

    /// Appends tracks to the end of the queue, without interrupting playback or changing the current track.
    fn enqueue(&mut self, tracks: Vec<Track>) {
        let by = tracks.len();
        self.queue.extend(tracks);
        self.seq.extend(by);
    }

    /// Session cookie (or `None` after logout), used to renew expired streams.
    fn set_identity(&mut self, identity: Option<String>) {
        self.identity = identity;
    }

    /// Stops playback and abandons the track chained in gapless; the queue is kept.
    fn stop(&mut self) {
        self.appended = None;
        if let Some(s) = self.sink.take() {
            s.stop();
        }
    }

    /// A track is loaded (playing or paused).
    fn has_sink(&self) -> bool {
        self.sink.is_some()
    }

    /// Absolute volume (0.0 – 1.5).
    fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.5);
        if let Some(s) = &self.sink {
            s.set_volume(self.volume);
        }
    }

    /// Requests playback of track `index` without blocking. Bytes already pre-downloaded: the track starts right away
    /// (`Started`). Otherwise the load (file or network) goes off in a thread (`Loading`), the current playback continues
    /// (it is only interrupted once the new track is ready: an expired address therefore does not cut the sound) and
    /// `poll_load` will return the result. A new request abandons the previous one.
    fn request_play(&mut self, index: usize) -> Progress {
        if index >= self.queue.len() {
            return Progress::Failed { error: anyhow!("index outside the queue"), auto: false };
        }
        self.drive(|requests, deck| requests.begin(deck, vec![(index, Nav::Forward)], false, false))
    }

    /// Requests the next track, without blocking (see `request_play`), skipping those whose stream is unreadable: they are
    /// then readable through `drain_skipped`. `auto`: end of track (automatic chaining), where “repeat the track” replays the
    /// current track.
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

    /// Requests the previous track, without blocking (see `request_play`): in shuffle, the one played just before (history).
    fn request_previous(&mut self) -> Progress {
        match self.seq.back() {
            Some(i) => self.drive(|requests, deck| requests.begin(deck, vec![(i, Nav::Back)], false, false)),
            None => Progress::EndOfQueue { auto: false },
        }
    }

    /// Is a playback request waiting for a download?
    fn is_loading(&self) -> bool {
        self.requests.is_loading()
    }

    /// Abandons the pending playback request (the current playback is not touched).
    fn cancel_load(&mut self) {
        self.requests.cancel();
    }

    /// Picks up finished downloads, without waiting. Returns the continuation of the current request: `Started`, `Failed`,
    /// `EndOfQueue`, or `Loading` if the next track to try must also be downloaded; `Idle` if there is nothing new.
    fn poll_load(&mut self) -> Progress {
        while let Ok(Loaded { ticket, result }) = self.loaded_rx.try_recv() {
            if let Some(step) = self.drive(|requests, deck| requests.finish(deck, ticket, result)) {
                return step;
            }
        }
        Progress::Idle
    }

    /// Pre-downloads the next track in the background (avoids the gap between two tracks).
    fn prefetch_next(&self) {
        // If a track is already chained (gapless), the next one to prepare is the one after.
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
            return; // dead URL: stop retrying in a loop
        }
        if !self.prefetch.begin(&key) {
            return; // already being downloaded
        }
        let next = next_ref.clone(); // the clone happens only here, not on every poll
        let (pf, identity) = (self.prefetch.clone(), self.identity.clone());
        std::thread::spawn(move || {
            // Even a panic must lift the reservation (`end`): otherwise the track would stay “in progress” forever.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| track_bytes(&next, identity.as_deref()))) {
                Ok(Ok((bytes, _))) => pf.put(key.clone(), bytes),
                _ => pf.bump(&key),
            }
            pf.end(&key);
        });
    }

    /// Seeks within the current track (in seconds).
    fn seek(&mut self, secs: f64) -> Result<()> {
        if self.sink.is_none() {
            return Ok(());
        }
        let was_paused = self.is_paused();
        let mut secs = secs.max(0.0);
        if let Some(t) = self.current_track() {
            if t.duration_secs > 1.0 {
                secs = secs.min(t.duration_secs - 0.5); // avoids jumping past the end
            }
        }
        self.start_at(Duration::from_secs_f64(secs), was_paused)
    }

    /// Playback position in the track, in seconds.
    fn position(&self) -> f64 {
        self.sink.as_ref().map_or(0.0, |s| (self.base + s.get_pos()).as_secs_f64())
    }

    /// True if a track is loaded and paused.
    fn is_paused(&self) -> bool {
        self.sink.as_ref().is_some_and(|s| s.is_paused())
    }

    /// Shuffle enabled?
    fn shuffle(&self) -> bool {
        self.seq.shuffle()
    }

    /// Turns shuffle on or off; the next track is prepared again.
    fn set_shuffle(&mut self, on: bool) {
        self.seq.set_shuffle(on);
        self.prefetch_next();
    }

    /// Toggles shuffle and returns the new state.
    fn toggle_shuffle(&mut self) -> bool {
        self.set_shuffle(!self.seq.shuffle());
        self.seq.shuffle()
    }

    /// Current repeat mode.
    fn repeat(&self) -> RepeatMode {
        self.seq.repeat()
    }

    /// Changes the repeat mode; the next track is prepared again (the end-of-queue wrap-around changes).
    fn set_repeat(&mut self, r: RepeatMode) {
        self.seq.set_repeat(r);
        self.prefetch_next(); // the end-of-queue wrap-around changes the “next” track
    }

    /// Moves to the next repeat mode (see `RepeatMode::cycle`) and returns it.
    fn cycle_repeat(&mut self) -> RepeatMode {
        let r = self.seq.repeat().cycle();
        self.set_repeat(r);
        r
    }

    /// Clears the list of tracks skipped by `next_skipping_errors`.
    fn drain_skipped(&mut self) -> Vec<String> {
        self.requests.drain_skipped()
    }

    /// Toggles pause / play; returns true if the player is paused after the call.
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

    /// Periodic poll of the interface loop:
    /// detects the start of the track chained in gapless and the ends of tracks.
    fn poll(&mut self) -> Poll {
        if self.sink.is_none() {
            return Poll::Playing;
        }
        let len = self.sink.as_ref().map_or(0, |s| s.len());
        if self.appended.is_some() {
            // The queued source has become the current source (len went from 2 to 1).
            if let Some((i, bytes)) = self.appended.take_if(|_| len == 1) {
                self.current = i;
                self.keep_bytes(i, bytes);
                self.base = Duration::ZERO;
                self.seq.play(i);
                self.prefetch_next();
                if debug_enabled() {
                    diag::report("gapless", format_args!("gapless transition to track {i}"));
                }
                return Poll::Advanced(i);
            }
            if len == 0 {
                self.appended = None;
                return Poll::Ended;
            }
            return Poll::Playing; // len == 2: the current track is still playing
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
    fn gapless_threshold_and_repeat_one() {
        use RepeatMode::*;
        assert!(should_append_gapless(true, true, 2.0, Off));
        assert!(should_append_gapless(true, true, 2.0, All));
        assert!(!should_append_gapless(true, true, 10.0, Off)); // too early
        assert!(!should_append_gapless(true, false, 2.0, Off)); // no next track
        assert!(!should_append_gapless(false, true, 2.0, Off)); // disabled
                                                                // “repeat the track”: never chain onto the next track
        assert!(!should_append_gapless(true, true, 2.0, One));
    }
}
