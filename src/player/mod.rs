//! Audio player with a queue. Independent of the interface:
//! the GTK interface (in its audio thread) and the terminal client both use it as is.
//!
//! This file holds `Player`: the state, opening the audio output, loading tracks and seeking. The rest is in
//! two submodules:
//! - `playback.rs`: the `Playback` trait, its implementation for `Player`, `Poll` and gapless chaining;
//! - `prefetch.rs`: `AudioBytes`, pre-downloading the next track (`Prefetch`) and reading a track (`track_bytes`).

use crate::bandcamp::Track;
use crate::diag::{self, debug_enabled};
use crate::requests::{Deck, Nav, Requests};
use crate::sequence::Sequencer;
use anyhow::{anyhow, Context, Result};
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{cpal, Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

mod playback;
mod prefetch;

pub use crate::requests::Progress;
pub use crate::sequence::RepeatMode;
pub use playback::{Playback, Poll};
pub(crate) use prefetch::AudioBytes;
use prefetch::{track_bytes, track_key, Prefetch};

/// Result of loading a track (file or network), handed back to the player by the thread that did it (see `Player::poll_load`).
struct Loaded {
    /// Request it answers: if it has been abandoned in the meantime, the result is ignored.
    ticket: u64,
    result: Result<(AudioBytes, Option<String>)>,
}

/// Audio player (rodio): output, queue, current track and volume.
/// It lives in the audio thread (it is not `Send`, see `THREADS.md`).
pub struct Player {
    // `_stream` must stay alive, otherwise the sound stops.
    _stream: OutputStream,
    handle: OutputStreamHandle,
    device: cpal::Device,
    /// Frequency (Hz) at which the output is opened.
    stream_rate: u32,
    /// Number of channels of the opened output.
    stream_channels: u16,
    sink: Option<Sink>,
    queue: Vec<Track>,
    current: usize,
    volume: f32,
    /// Data of the current track, with its key (`track_key`): kept to seek without downloading again, and to replay the
    /// same track (repeat the track, click on the playing row) without reloading it. Empty key: bytes not to be reused.
    bytes: Option<(String, AudioBytes)>,
    /// Pre-downloaded next track: avoids the gap between two tracks (see `Prefetch`).
    prefetch: Arc<Prefetch>,
    /// Start position of the current sink (non-zero after a seek).
    base: Duration,
    /// Playback order: next, previous, shuffle, repeat (see `Sequencer`).
    seq: Sequencer,
    /// Session cookie, to renew an expired stream on an account-only page.
    identity: Option<String>,
    /// Next track already appended to the current sink (gapless): (index, bytes).
    /// It becomes the current track when `sink.len()` drops back to 1.
    appended: Option<(usize, AudioBytes)>,
    /// Gapless chaining enabled (can be disabled with BANDOXYDE_NOGAPLESS).
    gapless: bool,
    /// Playback requests: the request waiting on a load, the skipped tracks (see `requests.rs`).
    requests: Requests,
    /// Number of the live request (`Requests::live_ticket`): a loading thread compares it to its `ticket` before touching the network.
    live_ticket: Arc<AtomicU64>,
    /// Channel through which the loading threads return their result (read by `poll_load`).
    loaded_tx: mpsc::Sender<Loaded>,
    loaded_rx: mpsc::Receiver<Loaded>,
}

impl Player {
    /// Creates a player on the default audio output, with `queue` as its queue; fails if no output is available.
    pub fn new(queue: Vec<Track>) -> Result<Self> {
        let device = cpal::default_host().default_output_device().context("no audio output available")?;
        let cfg = device.default_output_config().context("cannot read the audio configuration")?;
        let stream_rate = cfg.sample_rate().0;
        let stream_channels = cfg.channels();
        let (_stream, handle) = OutputStream::try_from_device(&device).context("cannot open the audio output")?;
        // Seed of the shuffle order: nanoseconds (`now_secs()` is too coarse: two launches in the same second
        // would give the same order).
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        let mut seq = Sequencer::new(seed);
        seq.reset(queue.len());
        let (loaded_tx, loaded_rx) = mpsc::channel();
        let requests = Requests::default();
        let live_ticket = requests.live_ticket();
        Ok(Self {
            _stream,
            handle,
            device,
            stream_rate,
            stream_channels,
            sink: None,
            queue,
            current: 0,
            volume: 1.0,
            bytes: None,
            prefetch: Arc::new(Prefetch::default()),
            base: Duration::ZERO,
            seq,
            identity: None,
            appended: None,
            gapless: std::env::var_os("BANDOXYDE_NOGAPLESS").is_none(),
            requests,
            live_ticket,
            loaded_tx,
            loaded_rx,
        })
    }

    /// Whole queue.
    pub fn queue(&self) -> &[Track] {
        &self.queue
    }

    /// Index of the current track in the queue.
    pub fn current_index(&self) -> usize {
        self.current
    }

    /// Current track; `None` if the index designates no track (empty queue).
    pub fn current_track(&self) -> Option<&Track> {
        self.queue.get(self.current)
    }

    /// Plays track `index` of the queue, waiting for its download if needed (synchronous API: terminal client).
    /// The graphical interface uses `request_play`, which never blocks.
    pub fn play_index(&mut self, index: usize) -> Result<()> {
        let step = self.request_play(index);
        match self.settle(step) {
            Progress::Failed { error, .. } => Err(error),
            _ => Ok(()),
        }
    }

    /// Makes the request engine (`requests.rs`) work with this player. The engine is taken out of the player for the duration of the call:
    /// it thus borrows the whole player (`Deck`) without a borrow conflict. Nothing the engine calls reads `requests`.
    fn drive<R>(&mut self, f: impl FnOnce(&mut Requests, &mut Self) -> R) -> R {
        let mut requests = std::mem::take(&mut self.requests);
        let out = f(&mut requests, self);
        self.requests = requests;
        out
    }

    /// Waits for downloads to finish as long as the request stays in `Loading` (synchronous API).
    fn settle(&mut self, mut step: Progress) -> Progress {
        while matches!(step, Progress::Loading) {
            step = self.wait_load();
        }
        step
    }

    /// Blocks until the result of the current request's download.
    fn wait_load(&mut self) -> Progress {
        loop {
            match self.loaded_rx.recv() {
                Ok(Loaded { ticket, result }) => {
                    if let Some(step) = self.drive(|requests, deck| requests.finish(deck, ticket, result)) {
                        return step;
                    }
                }
                Err(_) => {
                    self.requests.cancel();
                    return Progress::Failed { error: anyhow!("download interrupted"), auto: false };
                }
            }
        }
    }

    /// Starts the track whose bytes are ready: it becomes the current track and replaces (and stops) the old one.
    fn start_loaded(&mut self, index: usize, nav: Nav, bytes: AudioBytes) -> Result<()> {
        self.keep_bytes(index, bytes);
        self.current = index;
        match nav {
            Nav::Forward => self.seq.play(index),
            Nav::Back => self.seq.commit_back(index),
        }
        let r = self.start_at(Duration::ZERO, false);
        if r.is_err() {
            // Undecodable bytes: they are kept (as before) but will not be used to replay this track.
            if let Some((key, _)) = self.bytes.as_mut() {
                key.clear();
            }
        }
        self.prefetch_next();
        r
    }

    /// Keeps the bytes of queue track `index`, with its key.
    fn keep_bytes(&mut self, index: usize, bytes: AudioBytes) {
        let key = self.queue.get(index).map(track_key).unwrap_or_default();
        self.bytes = Some((key, bytes));
    }

    /// (Re)starts the current track at `start`, possibly paused.
    fn start_at(&mut self, start: Duration, paused: bool) -> Result<()> {
        let bytes = self.bytes.as_ref().map(|(_, b)| b.clone()).context("no track loaded")?;
        let source = Decoder::new(Cursor::new(bytes)).context("cannot decode mp3")?;

        // Quality: if the track does not have the output's frequency, rodio resamples
        // with linear interpolation (audible). So we reopen the output at the track's
        // native frequency and let PipeWire/ALSA convert with a better algorithm.
        let rate = source.sample_rate();
        if rate != self.stream_rate {
            self.stop();
            self.reopen_at_rate(rate);
        }
        if debug_enabled() {
            let q = self.current_track().map(|t| t.quality.clone()).unwrap_or_default();
            diag::report("audio", format_args!("{q} · track {rate} Hz, output {} Hz", self.stream_rate));
        }

        let sink = Sink::try_new(&self.handle)?;
        sink.set_volume(self.volume);
        if paused {
            sink.pause();
        }
        // `skip_duration` decodes and discards the beginning: reliable for mp3, fast in release.
        sink.append(source.skip_duration(start));
        if let Some(old) = self.sink.replace(sink) {
            old.stop();
        }
        // New sink = fresh queue: any chained (gapless) track dies with the old one.
        self.appended = None;
        self.base = start;
        Ok(())
    }

    /// Reopens the output at `rate` Hz if the device accepts it (otherwise we keep the current one).
    fn reopen_at_rate(&mut self, rate: u32) {
        let Ok(configs) = self.device.supported_output_configs() else { return };
        let best = configs
            .filter(|c| c.channels() == 2 && c.min_sample_rate().0 <= rate && rate <= c.max_sample_rate().0)
            .max_by_key(|c| (c.sample_format() == cpal::SampleFormat::F32) as u8);
        let Some(range) = best else { return };
        let config = range.with_sample_rate(cpal::SampleRate(rate));
        let channels = config.channels();
        if let Ok((stream, handle)) = OutputStream::try_from_device_config(&self.device, config) {
            self._stream = stream;
            self.handle = handle;
            self.stream_rate = rate;
            self.stream_channels = channels;
        }
    }

    /// Automatic chaining at the end of a track, skipping unreadable streams (synchronous API: terminal client):
    /// repeat One replays the current track, otherwise we advance (wrapping around if repeat = All). See `request_next`.
    pub fn next_auto_skipping_errors(&mut self) -> Result<bool> {
        self.next_sync(true)
    }

    /// Advances to the next track, skipping those whose stream is unreadable (expired address and
    /// impossible to renew…). `Ok(false)` = end of queue; the skipped titles are then readable
    /// via `drain_skipped`. Synchronous API (terminal client); see `request_next`.
    pub fn next_skipping_errors(&mut self) -> Result<bool> {
        self.next_sync(false)
    }

    fn next_sync(&mut self, auto: bool) -> Result<bool> {
        let step = self.request_next(auto);
        match self.settle(step) {
            Progress::Started(_) => Ok(true),
            Progress::Failed { error, .. } => Err(error),
            _ => Ok(false),
        }
    }

    /// Previous track: in shuffle, the one played just before (history). Synchronous API (terminal client);
    /// see `request_previous`.
    pub fn previous(&mut self) -> Result<()> {
        let step = self.request_previous();
        match self.settle(step) {
            Progress::Failed { error, .. } => Err(error),
            _ => Ok(()),
        }
    }

    /// Adds `delta` to the volume (clamped to 0.0–1.5) and returns the new volume.
    pub fn change_volume(&mut self, delta: f32) -> f32 {
        self.volume = (self.volume + delta).clamp(0.0, 1.5);
        if let Some(s) = &self.sink {
            s.set_volume(self.volume);
        }
        self.volume
    }

    /// Appends track `idx` to the current sink (gapless), if its bytes are
    /// preloaded and its format exactly matches the opened output — otherwise, we
    /// let the sink drain and the classic chaining (`request_next`)
    /// resumes with a reopening of the output if needed.
    fn try_append(&mut self, idx: usize) {
        if self.appended.is_some() {
            return;
        }
        let Some(key) = self.queue.get(idx).map(track_key) else { return };
        let Some(bytes) = self.prefetch.peek_for(&key) else { return };
        let Ok(src) = Decoder::new(Cursor::new(bytes.clone())) else { return };
        if src.sample_rate() != self.stream_rate || src.channels() != self.stream_channels {
            return;
        }
        let Some(sink) = self.sink.as_ref() else { return };
        sink.append(src);
        if debug_enabled() {
            diag::report("gapless", format_args!("track {idx} appended to the current sink"));
        }
        self.prefetch.take_for(&key); // the bytes are now in the sink
        self.appended = Some((idx, bytes));
        self.prefetch_next(); // prepares the track after
    }
}

/// What the playback request engine (`requests.rs`) asks of the player.
impl Deck for Player {
    type Bytes = AudioBytes;

    fn track(&self, index: usize) -> Option<Track> {
        self.queue.get(index).cloned()
    }

    /// Only bytes already in memory are taken here: the pre-download buffer, or the current track (repeat the track,
    /// click on the playing row). The audio thread does neither network nor file reads (a slow mount, a NAS, would block it
    /// like the network): local file and download go through `spawn_load`.
    fn ready_bytes(&mut self, track: &Track) -> Option<AudioBytes> {
        let key = track_key(track);
        if let Some(bytes) = self.prefetch.take_for(&key) {
            return Some(bytes);
        }
        self.bytes.as_ref().filter(|(k, _)| *k == key).map(|(_, b)| b.clone())
    }

    /// Loads `track` (local file or network) in a thread; the result comes back through `loaded_rx` (see `poll_load`).
    fn spawn_load(&mut self, ticket: u64, track: Track) {
        let (tx, identity, prefetch) = (self.loaded_tx.clone(), self.identity.clone(), self.prefetch.clone());
        let live = self.live_ticket.clone();
        std::thread::spawn(move || {
            // Request replaced or cancelled since the thread was launched: its result would be ignored, so don't download the track.
            let abandoned = || live.load(Ordering::SeqCst) != ticket;
            // A panic must not leave the request waiting forever: it becomes an ordinary error.
            let load = || {
                if abandoned() {
                    return Err(anyhow!("request abandoned"));
                }
                match prefetch.take_or_wait(&track_key(&track)) {
                    // This track is being pre-downloaded: we wait for that download instead of starting a second one.
                    Some(bytes) => Ok((bytes, None)),
                    // The wait may have been long: check again before opening a connection.
                    None if abandoned() => Err(anyhow!("request abandoned")),
                    None => track_bytes(&track, identity.as_deref()),
                }
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(load))
                .unwrap_or_else(|_| Err(anyhow!("internal error during loading")));
            let _ = tx.send(Loaded { ticket, result });
        });
    }

    fn start(&mut self, index: usize, nav: Nav, bytes: AudioBytes) -> Result<()> {
        self.start_loaded(index, nav, bytes)
    }

    fn renew_url(&mut self, index: usize, url: String) {
        if let Some(t) = self.queue.get_mut(index) {
            t.stream_url = url; // keeps the renewed address for later
        }
    }
}
