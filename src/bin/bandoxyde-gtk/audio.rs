//! Thread audio : possède le `Player` (rodio n'est pas `Send`) et traduit commandes ↔ événements.
//!
//! La boucle (`audio_thread`) ne fait que recevoir : `handle_cmd` exécute une commande de l'interface, `on_tick` sonde le lecteur
//! à chaque `TICK`, `on_load_progress` reprend les téléchargements de pistes terminés. Ces trois fonctions ne parlent au lecteur que
//! par le trait `Playback` (défini dans `player/playback.rs`) : les tests (en bas) y branchent un faux lecteur, sans carte son ni GTK.
//!
//! Le thread audio ne fait jamais de réseau : une demande de lecture (`request_*`) dont les octets ne sont pas déjà là lance un
//! téléchargement dans un fil à part et rend aussitôt la main. Pause, volume, arrêt et déplacement restent donc réactifs pendant
//! le chargement d'une piste (et pendant une pause « trop de requêtes » de Bandcamp) ; la lecture en cours continue jusqu'à ce
//! que la nouvelle piste soit prête.

use crate::prelude::*;

/// Intervalle du sondage périodique de la boucle audio (délai d'attente d'une commande).
const TICK: Duration = Duration::from_millis(250);
/// Idem tant qu'un téléchargement de piste est en cours : on reprend la main peu après sa fin, sans attendre un `TICK`.
const LOAD_POLL: Duration = Duration::from_millis(50);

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
        Err(e) => return send(Event::Error(err_text(e))),
    };

    loop {
        // Un téléchargement de piste vient-il de se terminer ? (le lecteur le rend sans jamais l'attendre)
        on_load_progress(&mut player, &send);
        let wait = if player.is_loading() { LOAD_POLL } else { TICK };
        match cmd_rx.recv_timeout(wait) {
            Ok(cmd) => {
                if let Err(e) = handle_cmd(&mut player, cmd, &send) {
                    send(Event::Error(err_text(e)));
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

/// Traduit en événements l'avancement d'une demande de lecture. L'échec d'une demande de la personne est renvoyé à l'appelant, qui
/// le signale par `Event::Error` (la lecture en cours continue) ; celui d'un enchaînement automatique arrête le lecteur et est
/// signalé ici.
fn report(player: &mut impl Playback, step: Progress, send: &impl Fn(Event)) -> anyhow::Result<()> {
    match step {
        // Rien de nouveau, ou téléchargement en cours : on en reparlera quand il sera terminé (`on_load_progress`).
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
            player.stop(); // évite de rejouer l'erreur en boucle
            send(Event::Error(format!("{error:#}")));
        }
        Progress::Failed { error, auto: false } => return Err(error),
    }
    Ok(())
}

/// `report`, pour une étape que personne n'attend en retour (reprise d'un chargement, enchaînement automatique) : l'échec d'une
/// demande est signalé ici par `Event::Error`.
fn report_and_send_error(player: &mut impl Playback, step: Progress, send: &impl Fn(Event)) {
    if let Err(e) = report(player, step, send) {
        send(Event::Error(err_text(e)));
    }
}

/// Reprend les téléchargements de pistes terminés et annonce la suite (piste démarrée, erreur, fin de file).
fn on_load_progress(player: &mut impl Playback, send: &impl Fn(Event)) {
    let step = player.poll_load();
    report_and_send_error(player, step, send);
}

/// Exécute une commande de l'interface. Une erreur du lecteur est renvoyée à l'appelant, qui la signale par `Event::Error`.
fn handle_cmd(player: &mut impl Playback, cmd: Cmd, send: &impl Fn(Event)) -> anyhow::Result<()> {
    match cmd {
        Cmd::Load(tracks) => {
            player.set_queue(tracks);
            let step = player.request_play(0);
            report(player, step, send)?;
        }
        Cmd::Enqueue(tracks) => player.enqueue(tracks),
        Cmd::Clear => {
            player.cancel_load(); // une piste en cours de téléchargement ne doit pas démarrer dans une file vide
            player.set_queue(vec![]); // arrête aussi la lecture (voir `Player::set_queue`)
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
            player.cancel_load(); // une piste en cours de téléchargement ne doit pas démarrer après l'arrêt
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

/// Sondage périodique (à chaque `TICK` sans commande) : piste enchaînée, fin de piste ou position à rafraîchir.
fn on_tick(player: &mut impl Playback, send: &impl Fn(Event)) {
    match player.poll() {
        // Piste suivante déjà enchaînée en gapless : elle vient de commencer.
        Poll::Advanced(i) => send(Event::Now(i)),
        // Une demande de lecture attend son téléchargement : c'est elle qui décide de la suite (pas d'enchaînement par-dessus).
        Poll::Ended if player.is_loading() => {}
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
    let step = player.request_next(true);
    report_and_send_error(player, step, send);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Réponse programmée du faux lecteur à une demande de lecture.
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
                Reply::Fail => Progress::Failed { error: anyhow::anyhow!("échec simulé"), auto },
            }
        }
    }

    /// Faux lecteur : enregistre les appels qui changent son état et rend des réponses programmées.
    struct Fake {
        calls: Vec<String>,
        sink: bool,
        paused: bool,
        shuffle: bool,
        repeat: RepeatMode,
        poll: Poll,
        /// Réponse de `request_play`, `request_next` et `request_previous`.
        reply: Reply,
        /// Résultat d'un téléchargement terminé (rendu une seule fois par `poll_load`) et origine de la demande (automatique ?).
        late: Option<(Reply, bool)>,
        loading: bool,
        skipped: Vec<String>,
        /// `seek` échoue.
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
                anyhow::bail!("échec simulé")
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

    /// Exécute un `on_load_progress` sur `p` ; renvoie les événements émis.
    fn late(p: &mut Fake) -> Vec<String> {
        let log = RefCell::new(vec![]);
        on_load_progress(p, &|e: Event| log.borrow_mut().push(tag(&e)));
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
    fn vider_la_file_abandonne_le_chargement_arrete_et_annonce_la_fin() {
        let mut p = Fake::new();
        let (ev, res) = cmd(&mut p, Cmd::Clear);
        assert!(res.is_ok());
        assert_eq!(p.calls, ["cancel", "set_queue"]);
        assert_eq!(ev, ["ended"]);
    }

    #[test]
    fn erreur_du_lecteur_remontee_sans_evenement() {
        let mut p = Fake::new();
        p.reply = Reply::Fail;
        p.fail_seek = true;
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
        p.reply = Reply::Started(2);
        p.skipped = vec!["Deux".into()];
        assert_eq!(cmd(&mut p, Cmd::Next).0, ["error:Piste sautée (flux illisible) : Deux", "now:2"]);
        p.reply = Reply::End; // fin de file : rien à annoncer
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
        assert_eq!(p.calls, ["cancel", "stop", "volume:0.5", "identity:Some(\"x\")"], "l'arrêt abandonne aussi un chargement en cours");
    }

    #[test]
    fn telechargement_en_cours_ne_bloque_rien_et_est_annonce_a_sa_fin() {
        let mut p = Fake::new();
        p.reply = Reply::Loading;
        let (ev, res) = cmd(&mut p, Cmd::Next);
        assert!(res.is_ok() && ev.is_empty(), "rien à annoncer tant que le téléchargement dure");
        assert!(late(&mut p).is_empty(), "aucun résultat pour l'instant");
        // Le téléchargement se termine : la piste est annoncée, une seule fois.
        p.late = Some((Reply::Started(3), false));
        assert_eq!(late(&mut p), ["now:3"]);
        assert!(late(&mut p).is_empty());
        // Échec d'une demande de la personne : erreur signalée, lecteur non arrêté.
        p.late = Some((Reply::Fail, false));
        assert_eq!(late(&mut p), ["error:échec simulé"]);
        assert!(p.calls.iter().all(|c| c.as_str() != "stop"));
        // Échec d'un enchaînement automatique : le lecteur s'arrête.
        p.late = Some((Reply::Fail, true));
        assert_eq!(late(&mut p), ["error:échec simulé"]);
        assert_eq!(p.calls.last().map(String::as_str), Some("stop"));
        // Fin de file au bout d'un enchaînement automatique.
        p.late = Some((Reply::End, true));
        assert_eq!(late(&mut p), ["ended"]);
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
        p.reply = Reply::Started(1);
        assert_eq!(tick(&mut p), ["now:1"]);
        assert_eq!(p.calls, ["next:true"], "pas d'arrêt tant qu'il reste des pistes");
        p.reply = Reply::End;
        assert_eq!(tick(&mut p), ["ended"]);
        assert_eq!(p.calls, ["next:true", "next:true", "stop"]);
    }

    #[test]
    fn tick_erreur_d_enchainement_arrete_le_lecteur() {
        let mut p = Fake::new();
        p.poll = Poll::Ended;
        p.reply = Reply::Fail;
        assert_eq!(tick(&mut p), ["error:échec simulé"]);
        assert_eq!(p.calls, ["next:true", "stop"], "arrêt, pour ne pas rejouer l'erreur en boucle");
    }

    #[test]
    fn tick_n_enchaine_pas_pendant_un_chargement() {
        let mut p = Fake::new();
        p.poll = Poll::Ended;
        p.loading = true;
        assert!(tick(&mut p).is_empty());
        assert!(p.calls.is_empty(), "la demande en attente décide de la suite");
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
