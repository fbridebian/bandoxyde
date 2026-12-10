//! Playback request engine: independent of audio, hence tested without a sound card.
//!
//! A request lists tracks to try in order (the chosen track, or the “next” candidates). The engine takes the
//! first one, starts it if its bytes are already in memory, otherwise asks for it to be loaded (file read or
//! download, in a separate thread) and returns control (`Progress::Loading`): the result comes back later through `Requests::finish`.
//! An unreadable track is skipped if the request allows it, and the next one tried. What the engine cannot do (access to the
//! queue, the bytes, the sink) is provided by the `Deck` trait, which `Player` implements.
//!
//! Each request has a number (`ticket`): the result of a load for an abandoned request (new request, cancellation) is
//! ignored when it arrives.

use crate::bandcamp::Track;
use anyhow::{anyhow, Result};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Progress of a playback request (`Player::request_play`, `request_next`, `request_previous`) or of its load (`poll_load`).
#[derive(Debug)]
pub enum Progress {
    /// Nothing new (no load finished, or result of an abandoned request).
    Idle,
    /// The track must be loaded: the current playback continues, `poll_load` will return the result.
    Loading,
    /// A track started (its index in the queue). The tracks skipped on the way can be read with `drain_skipped`.
    Started(usize),
    /// No more tracks to play. `auto`: the request came from the end of a track (automatic chaining).
    EndOfQueue { auto: bool },
    /// The requested playback failed (unreadable stream, or all the tracks tried are unreadable). `auto`: see `EndOfQueue`.
    Failed { error: anyhow::Error, auto: bool },
}

/// Direction of the navigation that starts a track (to keep the shuffle history up to date).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Nav {
    Forward,
    Back,
}

/// What the engine needs: access to the queue, the bytes and the sink.
pub(crate) trait Deck {
    /// Bytes of a track ready to play (shared, never copied).
    type Bytes;
    /// Queue track `index`, if it still exists.
    fn track(&self, index: usize) -> Option<Track>;
    /// Bytes of `track` already in memory (pre-downloaded), without I/O. `None`: `spawn_load` is needed.
    fn ready_bytes(&mut self, track: &Track) -> Option<Self::Bytes>;
    /// Starts the load of `track` (file or network) in a thread: the result comes back through `Requests::finish(ticket, …)`.
    fn spawn_load(&mut self, ticket: u64, track: Track);
    /// Starts track `index`: it becomes the current track and replaces (and stops) the old one.
    fn start(&mut self, index: usize, nav: Nav, bytes: Self::Bytes) -> Result<()>;
    /// Keeps the renewed stream address of track `index`.
    fn renew_url(&mut self, index: usize, url: String);
}

/// Current request: tracks to try, in order. The first is the one being loaded.
struct Pending {
    ticket: u64,
    todo: VecDeque<(usize, Nav)>,
    /// True: an unreadable track is skipped and the next one tried; false: the failure is returned as is.
    skip_errors: bool,
    /// True: the request comes from the end of a track (automatic chaining), not from a command by the person.
    auto: bool,
}

/// State of the playback requests: the pending request, the number of the last one, the skipped tracks.
#[derive(Default)]
pub(crate) struct Requests {
    pending: Option<Pending>,
    ticket: u64,
    /// Shared copy of the live request's number (see `live_ticket`): that of the last request, changed by a cancellation.
    live: Arc<AtomicU64>,
    skipped: Vec<String>,
}

impl Requests {
    /// Is a request waiting for a load?
    pub(crate) fn is_loading(&self) -> bool {
        self.pending.is_some()
    }

    /// Number of the live request, readable from a loading thread: as long as it equals the thread's `ticket`, the request has been neither
    /// replaced nor cancelled. A thread whose number has changed has no reason to touch the network any more; its result would be ignored.
    pub(crate) fn live_ticket(&self) -> Arc<AtomicU64> {
        self.live.clone()
    }

    /// Abandons the pending request (the current playback is not touched).
    pub(crate) fn cancel(&mut self) {
        self.pending = None;
        self.ticket += 1; // no running thread carries the live number any more
        self.live.store(self.ticket, Ordering::SeqCst);
    }

    /// Titles of the tracks skipped by the last request (unreadable stream), cleared on the way.
    pub(crate) fn drain_skipped(&mut self) -> Vec<String> {
        std::mem::take(&mut self.skipped)
    }

    /// Opens a request: `todo` = tracks to try in order. It abandons the previous one.
    pub(crate) fn begin<D: Deck>(&mut self, deck: &mut D, todo: Vec<(usize, Nav)>, skip_errors: bool, auto: bool) -> Progress {
        self.ticket += 1;
        self.live.store(self.ticket, Ordering::SeqCst);
        self.skipped.clear();
        self.pending = Some(Pending { ticket: self.ticket, todo: todo.into(), skip_errors, auto });
        self.advance(deck)
    }

    /// Handles the result of a load (bytes, renewed stream address). `None`: it was answering an abandoned request.
    pub(crate) fn finish<D: Deck>(&mut self, deck: &mut D, ticket: u64, result: Result<(D::Bytes, Option<String>)>) -> Option<Progress> {
        let (index, nav) = match &self.pending {
            Some(p) if p.ticket == ticket => p.todo.front().copied()?,
            _ => return None,
        };
        let started = match result {
            Ok((bytes, fresh)) => {
                if let Some(url) = fresh {
                    deck.renew_url(index, url);
                }
                deck.start(index, nav, bytes)
            }
            Err(e) => Err(e),
        };
        match started {
            Ok(()) => {
                self.pending = None;
                Some(Progress::Started(index))
            }
            Err(e) => Some(self.fail_front(&*deck, index, e).unwrap_or_else(|| self.advance(deck))),
        }
    }

    /// Moves the current request forward to its next step: a track starts, a load is launched, or no more
    /// tracks are left to try.
    fn advance<D: Deck>(&mut self, deck: &mut D) -> Progress {
        loop {
            let (ticket, auto, next) = match &self.pending {
                Some(p) => (p.ticket, p.auto, p.todo.front().copied()),
                None => return Progress::Idle,
            };
            let Some((index, nav)) = next else {
                self.pending = None;
                return if self.skipped.is_empty() {
                    Progress::EndOfQueue { auto }
                } else {
                    Progress::Failed { error: anyhow!("unreadable tracks: {}", self.skipped.join("; ")), auto }
                };
            };
            let Some(track) = deck.track(index) else {
                self.drop_front(); // the index designates nothing any more (queue replaced)
                continue;
            };
            let Some(bytes) = deck.ready_bytes(&track) else {
                deck.spawn_load(ticket, track);
                return Progress::Loading;
            };
            match deck.start(index, nav, bytes) {
                Ok(()) => {
                    self.pending = None;
                    return Progress::Started(index);
                }
                Err(e) => {
                    if let Some(done) = self.fail_front(&*deck, index, e) {
                        return done;
                    }
                }
            }
        }
    }

    /// Records the failure of track `index`, at the head of the request. `Some`: final failure (the error is returned as is);
    /// `None`: the track is skipped (its title will go to `drain_skipped`), up to the caller to try the next one.
    fn fail_front<D: Deck>(&mut self, deck: &D, index: usize, error: anyhow::Error) -> Option<Progress> {
        let (skip, auto) = self.pending.as_ref().map_or((false, false), |p| (p.skip_errors, p.auto));
        if !skip {
            self.pending = None;
            return Some(Progress::Failed { error, auto });
        }
        let title = deck.track(index).map(|t| t.title).unwrap_or_default();
        self.skipped.push(format!("{title} ({error:#})"));
        self.drop_front();
        None
    }

    /// Removes the track at the head from the current request.
    fn drop_front(&mut self) {
        if let Some(p) = self.pending.as_mut() {
            p.todo.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Fake player: tracks numbered 0 to `tracks - 1` whose bytes are their own number.
    #[derive(Default)]
    struct FakeDeck {
        tracks: usize,
        /// Tracks whose bytes are already in memory.
        ready: HashSet<usize>,
        /// Tracks that refuse to start (cannot be decoded).
        broken: HashSet<usize>,
        started: Vec<(usize, Nav)>,
        spawned: Vec<(u64, usize)>,
        renewed: Vec<(usize, String)>,
    }

    fn fake(tracks: usize, ready: &[usize], broken: &[usize]) -> FakeDeck {
        FakeDeck { tracks, ready: ready.iter().copied().collect(), broken: broken.iter().copied().collect(), ..Default::default() }
    }

    impl Deck for FakeDeck {
        type Bytes = usize;
        fn track(&self, index: usize) -> Option<Track> {
            (index < self.tracks).then(|| Track {
                number: index as u32,
                title: format!("T{index}"),
                artist: "A".into(),
                album: "B".into(),
                duration_secs: 1.0,
                stream_url: format!("u{index}"),
                quality: "mp3-128".into(),
                url: None,
                art_url: None,
                album_url: None,
                local_file: None,
            })
        }
        fn ready_bytes(&mut self, track: &Track) -> Option<usize> {
            let i = track.number as usize;
            self.ready.contains(&i).then_some(i)
        }
        fn spawn_load(&mut self, ticket: u64, track: Track) {
            self.spawned.push((ticket, track.number as usize));
        }
        fn start(&mut self, index: usize, nav: Nav, _: usize) -> Result<()> {
            if self.broken.contains(&index) {
                return Err(anyhow!("unreadable stream"));
            }
            self.started.push((index, nav));
            Ok(())
        }
        fn renew_url(&mut self, index: usize, url: String) {
            self.renewed.push((index, url));
        }
    }

    const FWD: Nav = Nav::Forward;

    #[test]
    fn live_ticket_follows_the_last_request_and_its_cancellation() {
        let mut d = fake(3, &[], &[]); // no track ready: each request starts a load
        let mut r = Requests::default();
        let live = r.live_ticket();
        r.begin(&mut d, vec![(0, FWD)], false, false);
        let first_ticket = d.spawned[0].0;
        assert_eq!(live.load(Ordering::SeqCst), first_ticket, "the current request is the live one");
        r.begin(&mut d, vec![(1, FWD)], false, false);
        let second = d.spawned[1].0;
        assert_ne!(live.load(Ordering::SeqCst), first_ticket, "a new request abandons the previous one");
        assert_eq!(live.load(Ordering::SeqCst), second);
        r.cancel();
        assert_ne!(live.load(Ordering::SeqCst), second, "a cancellation abandons the current request");
    }

    #[test]
    fn track_already_ready_starts_immediately() {
        let mut d = fake(3, &[1], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(1, FWD)], false, false), Progress::Started(1)));
        assert_eq!(d.started, [(1, FWD)]);
        assert!(d.spawned.is_empty());
        assert!(!r.is_loading());
    }

    #[test]
    fn track_to_load_starts_when_loading_ends() {
        let mut d = fake(3, &[], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(2, FWD)], false, false), Progress::Loading));
        assert!(r.is_loading());
        assert_eq!(d.spawned, [(1, 2)]);
        assert!(d.started.is_empty(), "nothing starts before the load finishes");
        let step = r.finish(&mut d, 1, Ok((2, Some("fresh".into()))));
        assert!(matches!(step, Some(Progress::Started(2))));
        assert_eq!(d.started, [(2, FWD)]);
        assert_eq!(d.renewed, [(2, "fresh".to_string())]);
        assert!(!r.is_loading());
    }

    #[test]
    fn failure_of_a_user_request_does_not_try_the_next() {
        let mut d = fake(3, &[0, 1], &[0]);
        let mut r = Requests::default();
        let step = r.begin(&mut d, vec![(0, FWD), (1, FWD)], false, false);
        assert!(matches!(&step, Progress::Failed { auto: false, error } if error.to_string() == "unreadable stream"));
        assert!(d.started.is_empty());
        assert!(!r.is_loading());
    }

    #[test]
    fn unreadable_track_skipped_then_next_started() {
        let mut d = fake(3, &[0, 1], &[0]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD), (1, FWD)], true, true), Progress::Started(1)));
        assert_eq!(d.started, [(1, FWD)]);
        assert_eq!(r.drain_skipped(), ["T0 (unreadable stream)"]);
        assert!(r.drain_skipped().is_empty(), "cleared on the way");
    }

    #[test]
    fn all_unreadable_fails_with_the_titles_and_the_origin_of_the_request() {
        let mut d = fake(2, &[0, 1], &[0, 1]);
        let mut r = Requests::default();
        let step = r.begin(&mut d, vec![(0, FWD), (1, FWD)], true, true);
        assert!(matches!(&step, Progress::Failed { auto: true, error } if error.to_string().starts_with("unreadable tracks: T0 (")));
        assert!(!r.is_loading());
    }

    #[test]
    fn nothing_to_try_or_index_outside_queue_end_of_queue() {
        let mut d = fake(3, &[], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![], true, true), Progress::EndOfQueue { auto: true }));
        assert!(matches!(r.begin(&mut d, vec![(9, FWD)], true, false), Progress::EndOfQueue { auto: false }));
        assert!(!r.is_loading());
    }

    #[test]
    fn failed_load_skips_the_track_and_loads_the_next() {
        let mut d = fake(3, &[], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD), (1, FWD)], true, false), Progress::Loading));
        // Track 0 is not found: track 1 is loaded in turn, in the same request.
        let step = r.finish(&mut d, 1, Err(anyhow!("404")));
        assert!(matches!(step, Some(Progress::Loading)));
        assert_eq!(d.spawned, [(1, 0), (1, 1)]);
        let step = r.finish(&mut d, 1, Ok((1, None)));
        assert!(matches!(step, Some(Progress::Started(1))));
        assert_eq!(r.drain_skipped(), ["T0 (404)"]);
    }

    #[test]
    fn result_of_an_abandoned_request_ignored() {
        let mut d = fake(3, &[], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD)], false, false), Progress::Loading));
        assert!(matches!(r.begin(&mut d, vec![(1, FWD)], false, false), Progress::Loading));
        assert!(r.finish(&mut d, 1, Ok((0, None))).is_none(), "the first request has been replaced");
        assert!(d.started.is_empty() && r.is_loading());
        assert!(matches!(r.finish(&mut d, 2, Ok((1, None))), Some(Progress::Started(1))));
        assert_eq!(d.started, [(1, FWD)]);
    }

    #[test]
    fn cancellation_ignores_the_upcoming_result() {
        let mut d = fake(2, &[], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD)], false, false), Progress::Loading));
        r.cancel();
        assert!(!r.is_loading());
        assert!(r.finish(&mut d, 1, Ok((0, None))).is_none());
        assert!(d.started.is_empty());
    }

    #[test]
    fn failure_at_start_after_loading_is_a_track_failure() {
        let mut d = fake(2, &[], &[0]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD)], false, false), Progress::Loading));
        let step = r.finish(&mut d, 1, Ok((0, None)));
        assert!(matches!(&step, Some(Progress::Failed { auto: false, .. })));
        assert!(!r.is_loading());
    }

    #[test]
    fn new_request_starts_from_scratch() {
        let mut d = fake(3, &[0, 1, 2], &[0]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD), (1, FWD)], true, false), Progress::Started(1)));
        assert!(matches!(r.begin(&mut d, vec![(2, Nav::Back)], false, false), Progress::Started(2)));
        assert!(r.drain_skipped().is_empty(), "the tracks skipped by the previous request are forgotten");
        assert_eq!(d.started, [(1, FWD), (2, Nav::Back)]);
    }
}
