//! Thread audio : possède le `Player` (rodio n'est pas `Send`) et traduit commandes ↔ événements.
//!
//! La boucle (`audio_thread`) ne fait que recevoir : `handle_cmd` exécute une commande de l'interface, `on_tick` sonde le lecteur
//! toutes les 250 ms. Les deux ne parlent au lecteur que par le trait `Playback` : les tests (en bas) y branchent un faux lecteur,
//! sans carte son ni GTK.

use crate::prelude::*;

/// Ce que `handle_cmd` et `on_tick` demandent au lecteur : `Player` en production, un faux dans les tests.
trait Playback {
    fn set_queue(&mut self, tracks: Vec<Track>);
    fn enqueue(&mut self, tracks: Vec<Track>);
    fn set_identity(&mut self, identity: Option<String>);
    fn play_index(&mut self, index: usize) -> anyhow::Result<()>;
    fn stop(&mut self);
    fn has_sink(&self) -> bool;
    fn is_paused(&self) -> bool;
    fn toggle_pause(&mut self) -> bool;
    fn next_skipping_errors(&mut self) -> anyhow::Result<bool>;
    fn next_auto_skipping_errors(&mut self) -> anyhow::Result<bool>;
    fn drain_skipped(&mut self) -> Vec<String>;
    fn previous(&mut self) -> anyhow::Result<()>;
    fn current_index(&self) -> usize;
    fn seek(&mut self, secs: f64) -> anyhow::Result<()>;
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
    fn set_queue(&mut self, tracks: Vec<Track>) {
        Player::set_queue(self, tracks)
    }
    fn enqueue(&mut self, tracks: Vec<Track>) {
        Player::enqueue(self, tracks)
    }
    fn set_identity(&mut self, identity: Option<String>) {
        Player::set_identity(self, identity)
    }
    fn play_index(&mut self, index: usize) -> anyhow::Result<()> {
        Player::play_index(self, index)
    }
    fn stop(&mut self) {
        Player::stop(self)
    }
    fn has_sink(&self) -> bool {
        Player::has_sink(self)
    }
    fn is_paused(&self) -> bool {
        Player::is_paused(self)
    }
    fn toggle_pause(&mut self) -> bool {
        Player::toggle_pause(self)
    }
    fn next_skipping_errors(&mut self) -> anyhow::Result<bool> {
        Player::next_skipping_errors(self)
    }
    fn next_auto_skipping_errors(&mut self) -> anyhow::Result<bool> {
        Player::next_auto_skipping_errors(self)
    }
    fn drain_skipped(&mut self) -> Vec<String> {
        Player::drain_skipped(self)
    }
    fn previous(&mut self) -> anyhow::Result<()> {
        Player::previous(self)
    }
    fn current_index(&self) -> usize {
        Player::current_index(self)
    }
    fn seek(&mut self, secs: f64) -> anyhow::Result<()> {
        Player::seek(self, secs)
    }
    fn position(&self) -> f64 {
        Player::position(self)
    }
    fn set_volume(&mut self, v: f32) {
        Player::set_volume(self, v)
    }
    fn shuffle(&self) -> bool {
        Player::shuffle(self)
    }
    fn set_shuffle(&mut self, on: bool) {
        Player::set_shuffle(self, on)
    }
    fn toggle_shuffle(&mut self) -> bool {
        Player::toggle_shuffle(self)
    }
    fn repeat(&self) -> RepeatMode {
        Player::repeat(self)
    }
    fn set_repeat(&mut self, r: RepeatMode) {
        Player::set_repeat(self, r)
    }
    fn cycle_repeat(&mut self) -> RepeatMode {
        Player::cycle_repeat(self)
    }
    fn poll(&mut self) -> Poll {
        Player::poll(self)
    }
    fn prefetch_next(&self) {
        Player::prefetch_next(self)
    }
}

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
        match cmd_rx.recv_timeout(TICK) {
            Ok(cmd) => {
                if let Err(e) = handle_cmd(&mut player, cmd, &send) {
                    send(Event::Error(format!("{e:#}")));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => on_tick(&mut player, &send),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Signale à l'interface les pistes que le lecteur vient de sauter (flux illisible).
fn send_skipped(player: &mut impl Playback, send: &impl Fn(Event)) {
    for s in player.drain_skipped() {
        send(Event::Error(format!("Piste sautée (flux illisible) : {s}")));
    }
}

/// Exécute une commande de l'interface. Une erreur du lecteur est renvoyée à l'appelant, qui la signale par `Event::Error`.
fn handle_cmd(player: &mut impl Playback, cmd: Cmd, send: &impl Fn(Event)) -> anyhow::Result<()> {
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
            send_skipped(player, send);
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
}

/// Intervalle du sondage périodique de la boucle audio (délai d'attente d'une commande).
const TICK: Duration = Duration::from_millis(250);

/// Sondage périodique (à chaque `TICK` sans commande) : piste enchaînée, fin de piste ou position à rafraîchir.
fn on_tick(player: &mut impl Playback, send: &impl Fn(Event)) {
    match player.poll() {
        // Piste suivante déjà enchaînée en gapless : elle vient de commencer.
        Poll::Advanced(i) => send(Event::Now(i)),
        Poll::Ended => on_track_ended(player, send),
        Poll::Playing => {
            if player.has_sink() && !player.is_paused() {
                player.prefetch_next(); // relance si le pré-chargement a échoué
                send(Event::Position(player.position()));
            }
        }
    }
}

/// Fin de piste : enchaînement automatique (repeat One = rejoue la piste), en sautant les flux illisibles ; fin de file sinon.
fn on_track_ended(player: &mut impl Playback, send: &impl Fn(Event)) {
    match player.next_auto_skipping_errors() {
        Ok(true) => {
            send_skipped(player, send);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Faux lecteur : enregistre les appels qui changent son état et rend des réponses programmées.
    struct Fake {
        calls: Vec<String>,
        current: usize,
        sink: bool,
        paused: bool,
        shuffle: bool,
        repeat: RepeatMode,
        poll: Poll,
        /// Réponse de `next_*_skipping_errors` : `Some(plus de pistes ?)`, `None` = erreur.
        next: Option<bool>,
        skipped: Vec<String>,
        /// `play_index`, `previous` et `seek` échouent.
        fail: bool,
        prefetches: std::cell::Cell<u32>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                calls: vec![],
                current: 0,
                sink: false,
                paused: false,
                shuffle: false,
                repeat: RepeatMode::Off,
                poll: Poll::Playing,
                next: Some(true),
                skipped: vec![],
                fail: false,
                prefetches: std::cell::Cell::new(0),
            }
        }
        fn result(&self) -> anyhow::Result<()> {
            if self.fail {
                anyhow::bail!("échec simulé")
            }
            Ok(())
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
        fn play_index(&mut self, index: usize) -> anyhow::Result<()> {
            self.calls.push(format!("play:{index}"));
            self.result()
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
        fn next_skipping_errors(&mut self) -> anyhow::Result<bool> {
            self.next.ok_or_else(|| anyhow::anyhow!("plus de piste lisible"))
        }
        fn next_auto_skipping_errors(&mut self) -> anyhow::Result<bool> {
            self.next_skipping_errors()
        }
        fn drain_skipped(&mut self) -> Vec<String> {
            std::mem::take(&mut self.skipped)
        }
        fn previous(&mut self) -> anyhow::Result<()> {
            self.result()
        }
        fn current_index(&self) -> usize {
            self.current
        }
        fn seek(&mut self, _: f64) -> anyhow::Result<()> {
            self.result()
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

    /// Libellé court d'un événement (`Event` n'est ni `Clone` ni `PartialEq`).
    fn tag(e: &Event) -> String {
        match e {
            Event::Now(i) => format!("now:{i}"),
            Event::Paused(p) => format!("paused:{p}"),
            Event::Position(p) => format!("pos:{p}"),
            Event::Seeked(p) => format!("seeked:{p}"),
            Event::Modes(s, r) => format!("modes:{s}:{r:?}"),
            Event::Ended => "ended".into(),
            Event::Error(m) => format!("error:{m}"),
            _ => "autre".into(),
        }
    }

    /// Exécute `cmd` sur `p` ; renvoie les événements émis et le résultat de `handle_cmd`.
    fn cmd(p: &mut Fake, cmd: Cmd) -> (Vec<String>, anyhow::Result<()>) {
        let log = RefCell::new(vec![]);
        let res = handle_cmd(p, cmd, &|e: Event| log.borrow_mut().push(tag(&e)));
        (log.into_inner(), res)
    }

    /// Exécute un `on_tick` sur `p` ; renvoie les événements émis.
    fn tick(p: &mut Fake) -> Vec<String> {
        let log = RefCell::new(vec![]);
        on_tick(p, &|e: Event| log.borrow_mut().push(tag(&e)));
        log.into_inner()
    }

    #[test]
    fn load_remplace_la_file_et_joue_la_premiere_piste() {
        let mut p = Fake::new();
        let (ev, res) = cmd(&mut p, Cmd::Load(vec![]));
        assert!(res.is_ok());
        assert_eq!(p.calls, ["set_queue", "play:0"]);
        assert_eq!(ev, ["now:0"]);
    }

    #[test]
    fn erreur_du_lecteur_remontee_sans_evenement() {
        let mut p = Fake::new();
        p.fail = true;
        let (ev, res) = cmd(&mut p, Cmd::Play(3));
        assert!(res.is_err());
        assert!(ev.is_empty(), "l'erreur est signalée par l'appelant, pas par handle_cmd");
        assert!(cmd(&mut p, Cmd::Prev).1.is_err());
        assert!(cmd(&mut p, Cmd::Seek(1.0)).1.is_err());
    }

    #[test]
    fn pause_seulement_si_une_piste_est_chargee() {
        let mut p = Fake::new();
        assert!(cmd(&mut p, Cmd::Toggle).0.is_empty());
        p.sink = true;
        assert_eq!(cmd(&mut p, Cmd::Toggle).0, ["paused:true"]);
        assert_eq!(cmd(&mut p, Cmd::Toggle).0, ["paused:false"]);
    }

    #[test]
    fn suivant_signale_les_pistes_sautees_puis_la_nouvelle() {
        let mut p = Fake::new();
        p.current = 2;
        p.skipped = vec!["Deux".into()];
        assert_eq!(cmd(&mut p, Cmd::Next).0, ["error:Piste sautée (flux illisible) : Deux", "now:2"]);
        p.next = Some(false); // fin de file : rien à annoncer
        assert!(cmd(&mut p, Cmd::Next).0.is_empty());
    }

    #[test]
    fn modes_annonces_apres_chaque_changement() {
        let mut p = Fake::new();
        assert_eq!(cmd(&mut p, Cmd::ToggleShuffle).0, ["modes:true:Off"]);
        assert_eq!(cmd(&mut p, Cmd::CycleRepeat).0, ["modes:true:All"]);
        assert_eq!(cmd(&mut p, Cmd::SetShuffle(false)).0, ["modes:false:All"]);
        assert_eq!(cmd(&mut p, Cmd::SetRepeat(RepeatMode::One)).0, ["modes:false:One"]);
    }

    #[test]
    fn stop_seek_volume_et_identite() {
        let mut p = Fake::new();
        assert_eq!(cmd(&mut p, Cmd::Stop).0, ["ended"]);
        assert_eq!(cmd(&mut p, Cmd::Seek(30.0)).0, ["seeked:12.5"]);
        assert!(cmd(&mut p, Cmd::Volume(0.5)).0.is_empty());
        assert!(cmd(&mut p, Cmd::Identity(Some("x".into()))).0.is_empty());
        assert_eq!(p.calls, ["stop", "volume:0.5", "identity:Some(\"x\")"]);
    }

    #[test]
    fn tick_piste_enchainee_en_gapless() {
        let mut p = Fake::new();
        p.poll = Poll::Advanced(4);
        assert_eq!(tick(&mut p), ["now:4"]);
    }

    #[test]
    fn tick_fin_de_piste_enchaine_ou_s_arrete() {
        let mut p = Fake::new();
        p.poll = Poll::Ended;
        p.current = 1;
        assert_eq!(tick(&mut p), ["now:1"]);
        assert!(p.calls.is_empty(), "pas d'arrêt tant qu'il reste des pistes");
        p.next = Some(false);
        assert_eq!(tick(&mut p), ["ended"]);
        assert_eq!(p.calls, ["stop"]);
    }

    #[test]
    fn tick_erreur_d_enchainement_arrete_le_lecteur() {
        let mut p = Fake::new();
        p.poll = Poll::Ended;
        p.next = None;
        assert_eq!(tick(&mut p), ["error:plus de piste lisible"]);
        assert_eq!(p.calls, ["stop"], "arrêt, pour ne pas rejouer l'erreur en boucle");
    }

    #[test]
    fn tick_en_lecture_envoie_la_position_et_relance_le_prechargement() {
        let mut p = Fake::new();
        assert!(tick(&mut p).is_empty(), "rien à dire sans piste chargée");
        p.sink = true;
        assert_eq!(tick(&mut p), ["pos:12.5"]);
        assert_eq!(p.prefetches.get(), 1);
        p.paused = true;
        assert!(tick(&mut p).is_empty(), "en pause : ni position ni pré-chargement");
        assert_eq!(p.prefetches.get(), 1);
    }
}
