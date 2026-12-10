//! Playback order: next / previous, shuffle without repetition, repeat.
//!
//! Pure logic (no audio or network access): it is tested separately from the player.
//!
//! “Bag” shuffle: in each cycle, every track is played exactly once, in a
//! random order; a history allows going back (“previous”). The next cycle
//! only starts if repeat of the whole queue is enabled.

/// Repeat mode at the end of the queue / of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl RepeatMode {
    /// Next mode: Off → All → One → Off.
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
    /// Display label of the mode.
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "repeat off",
            Self::All => "repeat the whole queue",
            Self::One => "repeat the current track",
        }
    }
}

/// Pure playback order, without audio: current track, “bag” shuffle and repeat.
#[derive(Debug, Clone)]
pub struct Sequencer {
    n: usize,
    current: Option<usize>,
    shuffle: bool,
    repeat: RepeatMode,
    /// Shuffle: tracks left to play in this cycle. The NEXT one is at the end of the vector.
    upcoming: Vec<usize>,
    /// Shuffle: tracks already played (the last at the end), for “previous”.
    history: Vec<usize>,
    /// State of the pseudo-random generator (xorshift64*), specific to each instance: no global state.
    rng: u64,
}

impl Sequencer {
    /// Empty sequencer; `seed` initializes the pseudo-random generator of the “bag” order.
    pub fn new(seed: u64) -> Self {
        Self { n: 0, current: None, shuffle: false, repeat: RepeatMode::Off, upcoming: vec![], history: vec![], rng: seed | 1 }
    }

    fn rand_below(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        ((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as usize) % n
    }

    /// Indices `0..n` except `except`, in a random order (Fisher-Yates).
    fn shuffled_except(&mut self, except: Option<usize>) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.n).filter(|i| Some(*i) != except).collect();
        for i in (1..v.len()).rev() {
            let j = self.rand_below(i + 1);
            v.swap(i, j);
        }
        v
    }

    /// New queue of `n` tracks: no current track any more, history cleared.
    pub fn reset(&mut self, n: usize) {
        self.n = n;
        self.current = None;
        self.history.clear();
        self.upcoming = if self.shuffle { self.shuffled_except(None) } else { vec![] };
    }

    /// Index of the current track; `None` as long as none has been chosen.
    pub fn current(&self) -> Option<usize> {
        self.current
    }

    /// Shuffle enabled?
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    /// Current repeat mode.
    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    /// Turns shuffle on or off: the history is cleared and, on activation, a cycle is drawn (without the current track).
    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        self.history.clear();
        self.upcoming = if on { self.shuffled_except(self.current) } else { vec![] };
    }

    /// Changes the repeat mode; a new shuffle cycle is drawn if the previous one is exhausted and the queue repeats.
    pub fn set_repeat(&mut self, r: RepeatMode) {
        self.repeat = r;
        self.refill_if_needed();
    }

    /// New shuffle cycle when the previous one is exhausted and the queue repeats.
    /// The cycle contains ALL the tracks; only the immediate repetition of the current track
    /// is avoided (if it came first, it is swapped with another spot).
    fn refill_if_needed(&mut self) {
        if self.shuffle && self.upcoming.is_empty() && self.repeat == RepeatMode::All && self.n > 1 {
            let mut v = self.shuffled_except(None);
            let last = v.len() - 1;
            if v.last().copied() == self.current {
                let j = self.rand_below(last);
                v.swap(j, last);
            }
            self.upcoming = v;
        }
    }

    /// Appends `by` tracks at the end of the queue (indices `n..n+by`) without touching the current track or the history.
    /// Shuffle: each one is slipped into a random place in the rest of the cycle.
    pub fn extend(&mut self, by: usize) {
        let old = self.n;
        self.n += by;
        if self.shuffle {
            for i in old..self.n {
                let pos = self.rand_below(self.upcoming.len() + 1);
                self.upcoming.insert(pos, i);
            }
        }
        self.refill_if_needed();
    }

    /// Records that track `i` becomes the current track (playback actually started).
    pub fn play(&mut self, i: usize) {
        if i >= self.n {
            return;
        }
        if self.shuffle {
            if let Some(c) = self.current {
                if c != i {
                    self.history.push(c);
                }
            }
            self.upcoming.retain(|&x| x != i);
        }
        self.current = Some(i);
        self.refill_if_needed();
    }

    /// Track that follows `x` in the planned order (without modifying the state).
    pub fn after(&self, x: usize) -> Option<usize> {
        if self.n == 0 {
            return None;
        }
        if self.shuffle {
            // `x` is the current track: its successor is the next one in the bag.
            if self.current == Some(x) {
                return self.upcoming.last().copied().or_else(|| (self.repeat == RepeatMode::All && self.n == 1).then_some(x));
            }
            // Otherwise `upcoming` reads from end to start: the successor of `x` is just before it.
            if let Some(pos) = self.upcoming.iter().position(|&v| v == x) {
                return pos.checked_sub(1).map(|p| self.upcoming[p]);
            }
            return None;
        }
        if x + 1 < self.n {
            Some(x + 1)
        } else if self.repeat == RepeatMode::All {
            Some(0)
        } else {
            None
        }
    }

    /// Next track (“next” button and automatic chaining, outside `RepeatMode::One`).
    pub fn peek(&self) -> Option<usize> {
        match self.current {
            Some(c) => self.after(c),
            None if self.n == 0 => None,
            None if self.shuffle => self.upcoming.last().copied(),
            None => Some(0),
        }
    }

    /// Tracks to try, in order, to move on to the next one while skipping unreadable streams.
    /// End of queue without repeat: empty list.
    pub fn candidates(&mut self) -> Vec<usize> {
        let n = self.n;
        if n == 0 {
            return vec![];
        }
        let mut out: Vec<usize> = Vec::with_capacity(n);
        if self.shuffle {
            out.extend(self.upcoming.iter().rev().copied());
            if self.repeat == RepeatMode::All {
                // Next cycle: all the other tracks, then the current track as a last resort.
                let mut rest = self.shuffled_except(None);
                rest.retain(|i| !out.contains(i) && Some(*i) != self.current);
                out.extend(rest);
                if let Some(c) = self.current {
                    if !out.contains(&c) {
                        out.push(c);
                    }
                }
            }
        } else {
            let start = self.current.map_or(0, |c| c + 1);
            out.extend(start..n);
            if self.repeat == RepeatMode::All {
                out.extend(0..start.min(n));
            }
        }
        out
    }

    /// Target of “previous”. Shuffle: the track played just before (history);
    /// without history, or outside shuffle, we go back one track (the first one replays).
    pub fn back(&self) -> Option<usize> {
        if self.n == 0 {
            return None;
        }
        if self.shuffle {
            return self.history.last().copied().or(self.current);
        }
        Some(self.current.map_or(0, |c| c.saturating_sub(1)))
    }

    /// Records that “previous” did start track `i`. Shuffle: the track left
    /// becomes the next one again (“next” brings us back to it), without the history being rewritten.
    pub fn commit_back(&mut self, i: usize) {
        if i >= self.n {
            return;
        }
        if self.shuffle && self.current != Some(i) {
            self.history.pop();
            if let Some(c) = self.current {
                // It may already be in the bag (new cycle): never twice.
                self.upcoming.retain(|&x| x != c);
                self.upcoming.push(c);
            }
            self.upcoming.retain(|&x| x != i);
        }
        self.current = Some(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn seq(n: usize, shuffle: bool, repeat: RepeatMode) -> Sequencer {
        let mut s = Sequencer::new(0x1234_5678_9ABC_DEF1);
        s.set_repeat(repeat);
        s.set_shuffle(shuffle);
        s.reset(n);
        s
    }

    #[test]
    fn extend_appends_tracks_at_the_end_of_the_queue() {
        // Without shuffle: the queue continues with the new tracks, including after the last one.
        let mut s = seq(3, false, RepeatMode::Off);
        assert_eq!(walk(&mut s, 5), vec![0, 1, 2]);
        assert_eq!(s.peek(), None);
        s.extend(2);
        assert_eq!(s.peek(), Some(3));
        assert_eq!(walk(&mut s, 5), vec![3, 4]);
        // Shuffle: the new tracks join the current cycle, each only once.
        let mut s = seq(3, true, RepeatMode::Off);
        s.play(0);
        s.extend(2);
        let played = walk(&mut s, 10);
        assert_eq!(played.len(), 4);
        assert_eq!(played.into_iter().collect::<HashSet<_>>(), HashSet::from([1, 2, 3, 4]));
    }

    /// Plays `steps` tracks, always following `peek()`.
    fn walk(s: &mut Sequencer, steps: usize) -> Vec<usize> {
        let mut out = vec![];
        for _ in 0..steps {
            let Some(i) = s.peek() else { break };
            s.play(i);
            out.push(i);
        }
        out
    }

    #[test]
    fn sequential_order_and_end() {
        let mut s = seq(3, false, RepeatMode::Off);
        assert_eq!(s.peek(), Some(0)); // nothing played: we start at the beginning
        s.play(0);
        assert_eq!(s.peek(), Some(1));
        s.play(2);
        assert_eq!(s.peek(), None); // end of queue
        assert!(s.candidates().is_empty());
        assert_eq!(seq(0, false, RepeatMode::Off).peek(), None);
    }

    #[test]
    fn sequential_repeat_all_loops() {
        let mut s = seq(3, false, RepeatMode::All);
        s.play(2);
        assert_eq!(s.peek(), Some(0));
        let mut one = seq(1, false, RepeatMode::All);
        one.play(0);
        assert_eq!(one.peek(), Some(0)); // a single track: it replays
    }

    #[test]
    fn sequential_candidates_order_after_a_jump() {
        let mut s = seq(5, false, RepeatMode::Off);
        s.play(2);
        assert_eq!(s.candidates(), vec![3, 4]);
        s.set_repeat(RepeatMode::All);
        assert_eq!(s.candidates(), vec![3, 4, 0, 1, 2]); // the current track as a last resort
        let mut fresh = seq(3, false, RepeatMode::Off);
        assert_eq!(fresh.candidates(), vec![0, 1, 2]);
    }

    #[test]
    fn shuffle_plays_each_track_once_per_cycle() {
        for seed in 1..40u64 {
            let mut s = Sequencer::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            s.set_shuffle(true);
            s.reset(20);
            s.play(7); // start on track 7
            let mut played = vec![7];
            played.extend(walk(&mut s, 100));
            assert_eq!(played.len(), 20, "one cycle = each track once (seed {seed})");
            assert_eq!(played.iter().collect::<HashSet<_>>().len(), 20, "no repetition (seed {seed})");
            assert_eq!(s.peek(), None, "end of cycle without repeat");
        }
    }

    #[test]
    fn shuffle_repeat_all_new_cycle_without_immediate_repetition() {
        let mut s = seq(6, true, RepeatMode::All);
        let first_cycle = walk(&mut s, 6);
        assert_eq!(first_cycle.iter().collect::<HashSet<_>>().len(), 6);
        let last = *first_cycle.last().unwrap();
        let next = s.peek().expect("the next cycle must exist");
        assert_ne!(next, last, "the last track is not replayed right away");
        let second_cycle = walk(&mut s, 6);
        assert_eq!(second_cycle.iter().collect::<HashSet<_>>().len(), 6);
    }

    #[test]
    fn shuffle_repeat_all_complete_cycles_without_immediate_repetition() {
        for n in [2usize, 3, 5, 12] {
            let mut s = seq(n, true, RepeatMode::All);
            let plays = walk(&mut s, n * 6);
            assert_eq!(plays.len(), n * 6, "playback must never stop (n = {n})");
            for (k, cycle) in plays.chunks(n).enumerate() {
                assert_eq!(cycle.iter().collect::<HashSet<_>>().len(), n, "cycle {k} incomplete for n = {n}: {cycle:?}");
            }
            assert!(plays.windows(2).all(|w| w[0] != w[1]), "immediate repetition (n = {n}): {plays:?}");
        }
    }

    #[test]
    fn shuffle_repeat_all_single_track_replayed() {
        let mut s = seq(1, true, RepeatMode::All);
        s.play(0);
        assert_eq!(s.peek(), Some(0));
        let mut off = seq(1, true, RepeatMode::Off);
        off.play(0);
        assert_eq!(off.peek(), None);
    }

    #[test]
    fn jump_removes_the_track_from_the_bag() {
        let mut s = seq(10, true, RepeatMode::Off);
        s.play(3);
        let next = s.peek().unwrap();
        // The user jumps to a track other than the planned next one.
        let target = (0..10).find(|i| *i != 3 && *i != next).unwrap();
        s.play(target);
        let rest = walk(&mut s, 100);
        assert!(!rest.contains(&target) && !rest.contains(&3), "tracks already played excluded: {rest:?}");
        assert_eq!(rest.len(), 10 - 2);
    }

    #[test]
    fn back_uses_the_history_and_next_returns() {
        let mut s = seq(8, true, RepeatMode::Off);
        s.play(1);
        let b = s.peek().unwrap();
        s.play(b);
        let c = s.peek().unwrap();
        s.play(c);
        // previous: the track played just before
        assert_eq!(s.back(), Some(b));
        s.commit_back(b);
        assert_eq!(s.current(), Some(b));
        // “next” brings us back to the track left
        assert_eq!(s.peek(), Some(c));
        s.play(c);
        // and the history is consistent: previous gives back b, then 1
        assert_eq!(s.back(), Some(b));
        s.commit_back(b);
        assert_eq!(s.back(), Some(1));
        s.commit_back(1);
        // no more history: “previous” replays the current track
        assert_eq!(s.back(), Some(1));
    }

    #[test]
    fn sequential_back() {
        let mut s = seq(4, false, RepeatMode::Off);
        s.play(2);
        assert_eq!(s.back(), Some(1));
        s.commit_back(1);
        assert_eq!(s.current(), Some(1));
        s.play(0);
        assert_eq!(s.back(), Some(0)); // the first one replays
    }

    #[test]
    fn toggling_shuffle_midway() {
        let mut s = seq(6, false, RepeatMode::Off);
        s.play(2);
        s.set_shuffle(true);
        let rest = walk(&mut s, 100);
        assert_eq!(rest.len(), 5);
        assert!(!rest.contains(&2), "the current track is not replayed");
        s.set_shuffle(false);
        s.play(1);
        assert_eq!(s.peek(), Some(2)); // back to normal order from the current track
    }

    #[test]
    fn reset_for_a_new_queue() {
        let mut s = seq(5, true, RepeatMode::Off);
        walk(&mut s, 3);
        s.reset(3);
        assert_eq!(s.current(), None);
        s.play(1);
        let rest = walk(&mut s, 10);
        assert_eq!(rest.len(), 2);
        assert!(rest.iter().all(|i| *i < 3));
    }

    #[test]
    fn after_agrees_with_peek_and_the_second_in_queue() {
        let mut s = seq(9, true, RepeatMode::Off);
        s.play(4);
        let first = s.peek().unwrap();
        let second = s.after(first);
        s.play(first);
        assert_eq!(s.peek(), second, "what `after` announces is indeed the next track");
        let q = seq(4, false, RepeatMode::All);
        assert_eq!(q.after(3), Some(0));
        assert_eq!(q.after(1), Some(2));
    }

    #[test]
    fn shuffled_candidates_complete_list_without_duplicates() {
        let mut s = seq(7, true, RepeatMode::All);
        s.play(3);
        s.play(s.peek().unwrap());
        let c = s.candidates();
        assert_eq!(c.first().copied(), s.peek(), "the first candidate is the next one in the bag");
        assert_eq!(c.iter().collect::<HashSet<_>>().len(), c.len(), "no duplicates: {c:?}");
        assert!(c.iter().all(|i| *i < 7));
        assert_eq!(c.len(), 7, "repeat: all the tracks, the current one last");
        assert_eq!(c.last().copied(), s.current());
        let mut off = seq(7, true, RepeatMode::Off);
        off.play(0);
        assert_eq!(off.candidates().len(), 6, "without repeat: only those that remain");
    }

    /// Random walk of operations: the invariants must always hold.
    #[test]
    fn random_operations_keep_the_invariants() {
        for seed in 1..60u64 {
            let mut rng = Sequencer::new(seed.wrapping_mul(0xD134_2543_DE82_EF95));
            let mut s = Sequencer::new(seed ^ 0xABCD);
            s.reset(1 + rng.rand_below(12));
            for _ in 0..400 {
                match rng.rand_below(8) {
                    0 => {
                        if let Some(i) = s.peek() {
                            s.play(i)
                        }
                    }
                    1 => {
                        let n = s.n;
                        if n > 0 {
                            s.play(rng.rand_below(n))
                        }
                    }
                    2 => {
                        if let Some(i) = s.back() {
                            s.commit_back(i)
                        }
                    }
                    3 => s.set_shuffle(rng.rand_below(2) == 0),
                    4 => s.set_repeat([RepeatMode::Off, RepeatMode::All, RepeatMode::One][rng.rand_below(3)]),
                    5 => {
                        let n = 1 + rng.rand_below(12);
                        s.reset(n)
                    }
                    6 => s.extend(1 + rng.rand_below(4)),
                    _ => {
                        let _ = s.candidates();
                    }
                }
                let ups: HashSet<_> = s.upcoming.iter().collect();
                assert_eq!(ups.len(), s.upcoming.len(), "duplicate in the bag (seed {seed}): {:?}", s.upcoming);
                assert!(s.upcoming.iter().all(|i| *i < s.n), "index outside the queue in the bag");
                assert!(s.history.iter().all(|i| *i < s.n), "index outside the queue in the history");
                if let Some(c) = s.current {
                    assert!(c < s.n);
                }
                if let Some(p) = s.peek() {
                    assert!(p < s.n);
                }
            }
        }
    }
}
