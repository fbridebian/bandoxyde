//! Audio thread: owns the `Player` (rodio is not `Send`) and translates commands ↔ events.
//!
//! The loop (`audio_thread`) only receives: `handle_cmd` runs a command from the interface, `on_tick` polls the player
//! on each `TICK`, `on_load_progress` picks up finished track downloads. These three functions only talk to the player
//! through the `Playback` trait (defined in `player/playback.rs`): the tests (at the bottom) plug a fake player into it, with no sound card or GTK.
//!
//! The audio thread never does network: a playback request (`request_*`) whose bytes are not already there starts a
//! download in a separate thread and returns right away. Pause, volume, stop and seek therefore stay responsive during
//! the loading of a track (and during a Bandcamp “too many requests” pause); the current playback continues until
//! the new track is ready.

use crate::prelude::*;

/// Interval of the audio loop's periodic poll (timeout waiting for a command).
const TICK: Duration = Duration::from_millis(250);
/// Same while a track download is in progress: we take back control shortly after it ends, without waiting for a `TICK`.
const LOAD_POLL: Duration = Duration::from_millis(50);

/// Audio thread loop: it owns the `Player` (not `Send`), runs the interface's `Cmd`s and sends `Event`s back.
pub(crate) fn audio_thread(cmd_rx: mpsc::Receiver<Cmd>, ev_tx: async_channel::Sender<Event>) {
    // A panic here would silently cut playback: the user is warned (the thread does not restart).
    let _panic_guard = DoneGuard::on_panic(&ev_tx, || {
        Event::Error(format!("The audio player stopped ({INTERNAL_ERROR}). Restart the application to get playback back."))
    });
    let send = |e: Event| {
        let _ = ev_tx.send_blocking(e);
    };
    // The sound output may be missing at launch (sound server not started yet). The person is told, and the player is opened
    // again at the next command (the `Identity` commands that come first are kept and replayed): the application does not have
    // to be restarted once the sound server is there.
    let mut identity: Option<Option<String>> = None;
    let mut first = None;
    let mut player = loop {
        match Player::new(vec![]) {
            Ok(p) => break p,
            Err(e) => {
                send(Event::Error(err_text(e)));
                match next_playback_cmd(&cmd_rx, &mut identity) {
                    Some(cmd) => first = Some(cmd),
                    None => return,
                }
            }
        }
    };
    if let Some(id) = identity {
        run_cmd(&mut player, Cmd::Identity(id), &send);
    }
    if let Some(cmd) = first {
        run_cmd(&mut player, cmd, &send);
    }

    loop {
        // Has a track download just finished? (the player returns it without ever waiting for it)
        on_load_progress(&mut player, &send);
        let wait = if player.is_loading() { LOAD_POLL } else { TICK };
        match cmd_rx.recv_timeout(wait) {
            Ok(cmd) => run_cmd(&mut player, cmd, &send),
            Err(mpsc::RecvTimeoutError::Timeout) => on_tick(&mut player, &send),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Waits for the next command that needs a player. The `Identity` commands received meanwhile are only remembered (the last
/// one wins) in `identity`, to be replayed on the player once it exists. `None`: the interface is gone.
fn next_playback_cmd(cmd_rx: &mpsc::Receiver<Cmd>, identity: &mut Option<Option<String>>) -> Option<Cmd> {
    loop {
        match cmd_rx.recv().ok()? {
            Cmd::Identity(id) => *identity = Some(id),
            cmd => return Some(cmd),
        }
    }
}

/// Runs a command; the failure of a request of the person is reported with `Event::Error`.
fn run_cmd(player: &mut impl Playback, cmd: Cmd, send: &impl Fn(Event)) {
    if let Err(e) = handle_cmd(player, cmd, send) {
        send(Event::Error(err_text(e)));
    }
}

/// Tells the interface about the tracks the player just skipped (unreadable stream).
fn send_skipped(player: &mut impl Playback, send: &impl Fn(Event)) {
    for s in player.drain_skipped() {
        send(Event::Error(format!("Track skipped (unreadable stream): {s}")));
    }
}

/// Translates the progress of a playback request into events. The failure of a request made by the person is returned to the caller, who
/// reports it with `Event::Error` (the current playback continues); that of an automatic chaining stops the player and is
/// reported here.
fn report(player: &mut impl Playback, step: Progress, send: &impl Fn(Event)) -> anyhow::Result<()> {
    match step {
        // Nothing new, or download in progress: we will talk about it again when it is finished (`on_load_progress`).
        Progress::Idle | Progress::Loading => {}
        Progress::Started(i) => {
            send_skipped(player, send);
            send(Event::Now(i));
        }
        Progress::EndOfQueue { auto: true } => {
            player.stop();
            send(Event::Ended);
        }
        Progress::EndOfQueue { auto: false } => {}
        Progress::Failed { error, auto: true } => {
            player.stop(); // avoids replaying the error in a loop
            send(Event::Error(format!("{error:#}")));
        }
        Progress::Failed { error, auto: false } => return Err(error),
    }
    Ok(())
}

/// `report`, for a step nobody expects a return from (resuming a load, automatic chaining): the failure of a
/// request is reported here with `Event::Error`.
fn report_and_send_error(player: &mut impl Playback, step: Progress, send: &impl Fn(Event)) {
    if let Err(e) = report(player, step, send) {
        send(Event::Error(err_text(e)));
    }
}

/// Picks up the finished track downloads and announces what follows (track started, error, end of queue).
fn on_load_progress(player: &mut impl Playback, send: &impl Fn(Event)) {
    let step = player.poll_load();
    report_and_send_error(player, step, send);
}

/// Runs a command from the interface. A player error is returned to the caller, who reports it with `Event::Error`.
fn handle_cmd(player: &mut impl Playback, cmd: Cmd, send: &impl Fn(Event)) -> anyhow::Result<()> {
    match cmd {
        Cmd::Load(tracks) => {
            player.set_queue(tracks);
            let step = player.request_play(0);
            report(player, step, send)?;
        }
        Cmd::Enqueue(tracks) => player.enqueue(tracks),
        Cmd::Clear => {
            player.cancel_load(); // a track being downloaded must not start in an empty queue
            player.set_queue(vec![]); // also stops playback (see `Player::set_queue`)
            send(Event::Ended);
        }
        Cmd::Play(i) => {
            let step = player.request_play(i);
            report(player, step, send)?;
        }
        Cmd::Toggle => {
            if player.has_sink() {
                send(Event::Paused(player.toggle_pause()));
            }
        }
        Cmd::Stop => {
            player.cancel_load(); // a track being downloaded must not start after the stop
            player.stop();
            send(Event::Ended);
        }
        Cmd::Next => {
            let step = player.request_next(false);
            report(player, step, send)?;
        }
        Cmd::Prev => {
            let step = player.request_previous();
            report(player, step, send)?;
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
}

/// Periodic poll (on each `TICK` without a command): chained track, end of track or position to refresh.
fn on_tick(player: &mut impl Playback, send: &impl Fn(Event)) {
    match player.poll() {
        // Next track already chained in gapless: it just started.
        Poll::Advanced(i) => send(Event::Now(i)),
        // A playback request is waiting for its download: it decides what happens next (no chaining on top of it).
        Poll::Ended if player.is_loading() => {}
        Poll::Ended => on_track_ended(player, send),
        Poll::Playing => {
            if player.has_sink() && !player.is_paused() {
                player.prefetch_next(); // restarts if the preloading failed
                send(Event::Position(player.position()));
            }
        }
    }
}

/// End of track: automatic chaining (repeat One = replays the track), skipping unreadable streams; otherwise end of queue.
fn on_track_ended(player: &mut impl Playback, send: &impl Fn(Event)) {
    let step = player.request_next(true);
    report_and_send_error(player, step, send);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_before_the_player_exists_only_keep_the_last_identity() {
        let (tx, rx) = mpsc::channel();
        tx.send(Cmd::Identity(Some("a".into()))).unwrap();
        tx.send(Cmd::Identity(None)).unwrap();
        tx.send(Cmd::Identity(Some("b".into()))).unwrap();
        tx.send(Cmd::Play(3)).unwrap();
        tx.send(Cmd::Identity(Some("c".into()))).unwrap();
        let mut identity = None;
        assert!(matches!(next_playback_cmd(&rx, &mut identity), Some(Cmd::Play(3))));
        assert_eq!(identity, Some(Some("b".to_string())), "the identity sent after the command is for the next wait");
        // Interface gone: nothing more to wait for, the identity received meanwhile is kept.
        drop(tx);
        assert!(next_playback_cmd(&rx, &mut identity).is_none());
        assert_eq!(identity, Some(Some("c".to_string())));
    }

    /// Scripted reply of the fake player to a playback request.
    #[derive(Clone, Copy)]
    enum Reply {
        Started(usize),
        Loading,
        End,
        Fail,
    }

    impl Reply {
        fn progress(self, auto: bool) -> Progress {
            match self {
                Reply::Started(i) => Progress::Started(i),
                Reply::Loading => Progress::Loading,
                Reply::End => Progress::EndOfQueue { auto },
                Reply::Fail => Progress::Failed { error: anyhow::anyhow!("simulated failure"), auto },
            }
        }
    }

    /// Fake player: records the calls that change its state and returns scripted replies.
    struct Fake {
        calls: Vec<String>,
        sink: bool,
        paused: bool,
        shuffle: bool,
        repeat: RepeatMode,
        poll: Poll,
        /// Reply of `request_play`, `request_next` and `request_previous`.
        reply: Reply,
        /// Result of a finished download (returned only once by `poll_load`) and origin of the request (automatic?).
        late: Option<(Reply, bool)>,
        loading: bool,
        skipped: Vec<String>,
        /// `seek` fails.
        fail_seek: bool,
        prefetches: std::cell::Cell<u32>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                calls: vec![],
                sink: false,
                paused: false,
                shuffle: false,
                repeat: RepeatMode::Off,
                poll: Poll::Playing,
                reply: Reply::Started(0),
                late: None,
                loading: false,
                skipped: vec![],
                fail_seek: false,
                prefetches: std::cell::Cell::new(0),
            }
        }
    }

    impl Playback for Fake {
        fn set_queue(&mut self, _: Vec<Track>) {
            self.calls.push("set_queue".into());
        }
        fn enqueue(&mut self, _: Vec<Track>) {
            self.calls.push("enqueue".into());
        }
        fn set_identity(&mut self, id: Option<String>) {
            self.calls.push(format!("identity:{id:?}"));
        }
        fn request_play(&mut self, index: usize) -> Progress {
            self.calls.push(format!("play:{index}"));
            self.reply.progress(false)
        }
        fn request_next(&mut self, auto: bool) -> Progress {
            self.calls.push(format!("next:{auto}"));
            self.reply.progress(auto)
        }
        fn request_previous(&mut self) -> Progress {
            self.calls.push("prev".into());
            self.reply.progress(false)
        }
        fn poll_load(&mut self) -> Progress {
            match self.late.take() {
                Some((reply, auto)) => reply.progress(auto),
                None => Progress::Idle,
            }
        }
        fn is_loading(&self) -> bool {
            self.loading
        }
        fn cancel_load(&mut self) {
            self.calls.push("cancel".into());
        }
        fn stop(&mut self) {
            self.calls.push("stop".into());
        }
        fn has_sink(&self) -> bool {
            self.sink
        }
        fn is_paused(&self) -> bool {
            self.paused
        }
        fn toggle_pause(&mut self) -> bool {
            self.paused = !self.paused;
            self.paused
        }
        fn drain_skipped(&mut self) -> Vec<String> {
            std::mem::take(&mut self.skipped)
        }
        fn seek(&mut self, _: f64) -> anyhow::Result<()> {
            if self.fail_seek {
                anyhow::bail!("simulated failure")
            }
            Ok(())
        }
        fn position(&self) -> f64 {
            12.5
        }
        fn set_volume(&mut self, v: f32) {
            self.calls.push(format!("volume:{v}"));
        }
        fn shuffle(&self) -> bool {
            self.shuffle
        }
        fn set_shuffle(&mut self, on: bool) {
            self.shuffle = on;
        }
        fn toggle_shuffle(&mut self) -> bool {
            self.shuffle = !self.shuffle;
            self.shuffle
        }
        fn repeat(&self) -> RepeatMode {
            self.repeat
        }
        fn set_repeat(&mut self, r: RepeatMode) {
            self.repeat = r;
        }
        fn cycle_repeat(&mut self) -> RepeatMode {
            self.repeat = self.repeat.cycle();
            self.repeat
        }
        fn poll(&mut self) -> Poll {
            self.poll
        }
        fn prefetch_next(&self) {
            self.prefetches.set(self.prefetches.get() + 1);
        }
    }

    /// Short label of an event (`Event` is neither `Clone` nor `PartialEq`).
    fn tag(e: &Event) -> String {
        match e {
            Event::Now(i) => format!("now:{i}"),
            Event::Paused(p) => format!("paused:{p}"),
            Event::Position(p) => format!("pos:{p}"),
            Event::Seeked(p) => format!("seeked:{p}"),
            Event::Modes(s, r) => format!("modes:{s}:{r:?}"),
            Event::Ended => "ended".into(),
            Event::Error(m) => format!("error:{m}"),
            _ => "other".into(),
        }
    }

    /// Runs `cmd` on `p`; returns the emitted events and the result of `handle_cmd`.
    fn cmd(p: &mut Fake, cmd: Cmd) -> (Vec<String>, anyhow::Result<()>) {
        let log = RefCell::new(vec![]);
        let res = handle_cmd(p, cmd, &|e: Event| log.borrow_mut().push(tag(&e)));
        (log.into_inner(), res)
    }

    /// Runs an `on_tick` on `p`; returns the emitted events.
    fn tick(p: &mut Fake) -> Vec<String> {
        let log = RefCell::new(vec![]);
        on_tick(p, &|e: Event| log.borrow_mut().push(tag(&e)));
        log.into_inner()
    }

    /// Runs an `on_load_progress` on `p`; returns the emitted events.
    fn late(p: &mut Fake) -> Vec<String> {
        let log = RefCell::new(vec![]);
        on_load_progress(p, &|e: Event| log.borrow_mut().push(tag(&e)));
        log.into_inner()
    }

    #[test]
    fn load_replaces_the_queue_and_plays_the_first_track() {
        let mut p = Fake::new();
        let (ev, res) = cmd(&mut p, Cmd::Load(vec![]));
        assert!(res.is_ok());
        assert_eq!(p.calls, ["set_queue", "play:0"]);
        assert_eq!(ev, ["now:0"]);
    }

    #[test]
    fn clearing_the_queue_abandons_the_load_stops_and_announces_the_end() {
        let mut p = Fake::new();
        let (ev, res) = cmd(&mut p, Cmd::Clear);
        assert!(res.is_ok());
        assert_eq!(p.calls, ["cancel", "set_queue"]);
        assert_eq!(ev, ["ended"]);
    }

    #[test]
    fn player_error_returned_without_event() {
        let mut p = Fake::new();
        p.reply = Reply::Fail;
        p.fail_seek = true;
        let (ev, res) = cmd(&mut p, Cmd::Play(3));
        assert!(res.is_err());
        assert!(ev.is_empty(), "the error is reported by the caller, not by handle_cmd");
        assert!(cmd(&mut p, Cmd::Prev).1.is_err());
        assert!(cmd(&mut p, Cmd::Seek(1.0)).1.is_err());
    }

    #[test]
    fn pause_only_if_a_track_is_loaded() {
        let mut p = Fake::new();
        assert!(cmd(&mut p, Cmd::Toggle).0.is_empty());
        p.sink = true;
        assert_eq!(cmd(&mut p, Cmd::Toggle).0, ["paused:true"]);
        assert_eq!(cmd(&mut p, Cmd::Toggle).0, ["paused:false"]);
    }

    #[test]
    fn next_reports_the_skipped_tracks_then_the_new_one() {
        let mut p = Fake::new();
        p.reply = Reply::Started(2);
        p.skipped = vec!["Two".into()];
        assert_eq!(cmd(&mut p, Cmd::Next).0, ["error:Track skipped (unreadable stream): Two", "now:2"]);
        p.reply = Reply::End; // end of queue: nothing to announce
        assert!(cmd(&mut p, Cmd::Next).0.is_empty());
    }

    #[test]
    fn modes_announced_after_each_change() {
        let mut p = Fake::new();
        assert_eq!(cmd(&mut p, Cmd::ToggleShuffle).0, ["modes:true:Off"]);
        assert_eq!(cmd(&mut p, Cmd::CycleRepeat).0, ["modes:true:All"]);
        assert_eq!(cmd(&mut p, Cmd::SetShuffle(false)).0, ["modes:false:All"]);
        assert_eq!(cmd(&mut p, Cmd::SetRepeat(RepeatMode::One)).0, ["modes:false:One"]);
    }

    #[test]
    fn stop_seek_volume_and_identity() {
        let mut p = Fake::new();
        assert_eq!(cmd(&mut p, Cmd::Stop).0, ["ended"]);
        assert_eq!(cmd(&mut p, Cmd::Seek(30.0)).0, ["seeked:12.5"]);
        assert!(cmd(&mut p, Cmd::Volume(0.5)).0.is_empty());
        assert!(cmd(&mut p, Cmd::Identity(Some("x".into()))).0.is_empty());
        assert_eq!(p.calls, ["cancel", "stop", "volume:0.5", "identity:Some(\"x\")"], "the stop also abandons a load in progress");
    }

    #[test]
    fn download_in_progress_blocks_nothing_and_is_announced_when_it_ends() {
        let mut p = Fake::new();
        p.reply = Reply::Loading;
        let (ev, res) = cmd(&mut p, Cmd::Next);
        assert!(res.is_ok() && ev.is_empty(), "nothing to announce as long as the download lasts");
        assert!(late(&mut p).is_empty(), "no result for now");
        // The download finishes: the track is announced, only once.
        p.late = Some((Reply::Started(3), false));
        assert_eq!(late(&mut p), ["now:3"]);
        assert!(late(&mut p).is_empty());
        // Failure of a request made by the person: error reported, player not stopped.
        p.late = Some((Reply::Fail, false));
        assert_eq!(late(&mut p), ["error:simulated failure"]);
        assert!(p.calls.iter().all(|c| c.as_str() != "stop"));
        // Failure of an automatic chaining: the player stops.
        p.late = Some((Reply::Fail, true));
        assert_eq!(late(&mut p), ["error:simulated failure"]);
        assert_eq!(p.calls.last().map(String::as_str), Some("stop"));
        // End of queue at the end of an automatic chaining.
        p.late = Some((Reply::End, true));
        assert_eq!(late(&mut p), ["ended"]);
    }

    #[test]
    fn tick_gapless_chained_track() {
        let mut p = Fake::new();
        p.poll = Poll::Advanced(4);
        assert_eq!(tick(&mut p), ["now:4"]);
    }

    #[test]
    fn tick_end_of_track_chains_or_stops() {
        let mut p = Fake::new();
        p.poll = Poll::Ended;
        p.reply = Reply::Started(1);
        assert_eq!(tick(&mut p), ["now:1"]);
        assert_eq!(p.calls, ["next:true"], "no stop as long as tracks remain");
        p.reply = Reply::End;
        assert_eq!(tick(&mut p), ["ended"]);
        assert_eq!(p.calls, ["next:true", "next:true", "stop"]);
    }

    #[test]
    fn tick_chaining_error_stops_the_player() {
        let mut p = Fake::new();
        p.poll = Poll::Ended;
        p.reply = Reply::Fail;
        assert_eq!(tick(&mut p), ["error:simulated failure"]);
        assert_eq!(p.calls, ["next:true", "stop"], "stop, to avoid replaying the error in a loop");
    }

    #[test]
    fn tick_does_not_chain_during_a_load() {
        let mut p = Fake::new();
        p.poll = Poll::Ended;
        p.loading = true;
        assert!(tick(&mut p).is_empty());
        assert!(p.calls.is_empty(), "the waiting request decides what happens next");
    }

    #[test]
    fn tick_while_playing_sends_the_position_and_restarts_preloading() {
        let mut p = Fake::new();
        assert!(tick(&mut p).is_empty(), "nothing to say without a loaded track");
        p.sink = true;
        assert_eq!(tick(&mut p), ["pos:12.5"]);
        assert_eq!(p.prefetches.get(), 1);
        p.paused = true;
        assert!(tick(&mut p).is_empty(), "paused: no position or preloading");
        assert_eq!(p.prefetches.get(), 1);
    }
}
