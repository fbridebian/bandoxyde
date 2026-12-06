//! Lecteur audio avec file d'attente. Indépendant de l'interface :
//! la future UI GTK (et MPRIS) pourra l'utiliser telle quelle.
//!
//! Ce fichier porte `Player` : l'état, l'ouverture de la sortie audio, le chargement des pistes et les déplacements. Le reste est dans
//! deux sous-modules :
//! - `playback.rs` : le trait `Playback`, son implémentation pour `Player`, `Poll` et l'enchaînement gapless ;
//! - `prefetch.rs` : `AudioBytes`, le pré-téléchargement de la piste suivante (`Prefetch`) et la lecture d'une piste (`track_bytes`).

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

/// Résultat du chargement d'une piste (fichier ou réseau), rendu au lecteur par le fil qui l'a fait (voir `Player::poll_load`).
struct Loaded {
    /// Demande à laquelle il répond : si elle a été abandonnée entre-temps, le résultat est ignoré.
    ticket: u64,
    result: Result<(AudioBytes, Option<String>)>,
}

/// Lecteur audio (rodio) : sortie, file d'attente, piste en cours et volume.
/// Il vit dans le thread audio (il n'est pas `Send`, voir `THREADS.md`).
pub struct Player {
    // `_stream` doit rester en vie, sinon le son s'arrête.
    _stream: OutputStream,
    handle: OutputStreamHandle,
    device: cpal::Device,
    /// Fréquence (Hz) à laquelle la sortie est ouverte.
    stream_rate: u32,
    /// Nombre de canaux de la sortie ouverte.
    stream_channels: u16,
    sink: Option<Sink>,
    queue: Vec<Track>,
    current: usize,
    volume: f32,
    /// Données de la piste en cours, avec sa clé (`track_key`) : gardées pour se déplacer sans retélécharger, et pour rejouer la
    /// même piste (répéter le morceau, clic sur la ligne jouée) sans la recharger. Clé vide : octets à ne pas réutiliser.
    bytes: Option<(String, AudioBytes)>,
    /// Piste suivante pré-téléchargée : évite le blanc entre deux pistes (voir `Prefetch`).
    prefetch: Arc<Prefetch>,
    /// Position de départ du sink actuel (non nulle après un déplacement).
    base: Duration,
    /// Ordre de lecture : suivant, précédent, lecture aléatoire, répétition (voir `Sequencer`).
    seq: Sequencer,
    /// Cookie de session, pour renouveler un flux expiré sur une page réservée au compte.
    identity: Option<String>,
    /// Piste suivante déjà ajoutée au sink en cours (gapless) : (index, octets).
    /// Elle devient la piste en cours quand `sink.len()` retombe à 1.
    appended: Option<(usize, AudioBytes)>,
    /// Enchaînement gapless activé (désactivable avec BANDOXYDE_NOGAPLESS).
    gapless: bool,
    /// Demandes de lecture : la demande en attente d'un chargement, les pistes sautées (voir `requests.rs`).
    requests: Requests,
    /// Numéro de la demande vivante (`Requests::live_ticket`) : un fil de chargement le compare à son `ticket` avant de toucher au réseau.
    live_ticket: Arc<AtomicU64>,
    /// Canal par lequel les fils de chargement rendent leur résultat (lu par `poll_load`).
    loaded_tx: mpsc::Sender<Loaded>,
    loaded_rx: mpsc::Receiver<Loaded>,
}

impl Player {
    /// Crée un lecteur sur la sortie audio par défaut, avec `queue` pour file ; échoue si aucune sortie n'est disponible.
    pub fn new(queue: Vec<Track>) -> Result<Self> {
        let device = cpal::default_host().default_output_device().context("aucune sortie audio disponible")?;
        let cfg = device.default_output_config().context("configuration audio illisible")?;
        let stream_rate = cfg.sample_rate().0;
        let stream_channels = cfg.channels();
        let (_stream, handle) = OutputStream::try_from_device(&device).context("ouverture de la sortie audio impossible")?;
        // Graine de l'ordre aléatoire : nanosecondes (`now_secs()` est trop grossier : deux lancements dans la même seconde
        // donneraient le même ordre).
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

    /// File d'attente complète.
    pub fn queue(&self) -> &[Track] {
        &self.queue
    }

    /// Indice de la piste courante dans la file.
    pub fn current_index(&self) -> usize {
        self.current
    }

    /// Piste courante ; `None` si l'indice ne désigne aucune piste (file vide).
    pub fn current_track(&self) -> Option<&Track> {
        self.queue.get(self.current)
    }

    /// Joue la piste `index` de la file, en attendant son téléchargement s'il le faut (API synchrone : client terminal).
    /// L'interface graphique utilise `request_play`, qui ne bloque jamais.
    pub fn play_index(&mut self, index: usize) -> Result<()> {
        let step = self.request_play(index);
        match self.settle(step) {
            Progress::Failed { error, .. } => Err(error),
            _ => Ok(()),
        }
    }

    /// Fait travailler le moteur des demandes (`requests.rs`) avec ce lecteur. Le moteur est sorti du lecteur le temps de l'appel :
    /// il emprunte ainsi le lecteur en entier (`Deck`) sans conflit d'emprunt. Rien de ce que le moteur appelle ne lit `requests`.
    fn drive<R>(&mut self, f: impl FnOnce(&mut Requests, &mut Self) -> R) -> R {
        let mut requests = std::mem::take(&mut self.requests);
        let out = f(&mut requests, self);
        self.requests = requests;
        out
    }

    /// Attend la fin des téléchargements tant que la demande reste en `Loading` (API synchrone).
    fn settle(&mut self, mut step: Progress) -> Progress {
        while matches!(step, Progress::Loading) {
            step = self.wait_load();
        }
        step
    }

    /// Bloque jusqu'au résultat du téléchargement de la demande en cours.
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
                    return Progress::Failed { error: anyhow!("téléchargement interrompu"), auto: false };
                }
            }
        }
    }

    /// Démarre la piste dont les octets sont prêts : elle devient la piste en cours et remplace (et stoppe) l'ancienne.
    fn start_loaded(&mut self, index: usize, nav: Nav, bytes: AudioBytes) -> Result<()> {
        self.keep_bytes(index, bytes);
        self.current = index;
        match nav {
            Nav::Forward => self.seq.play(index),
            Nav::Back => self.seq.commit_back(index),
        }
        let r = self.start_at(Duration::ZERO, false);
        if r.is_err() {
            // Octets indécodables : on les garde (comme avant) mais ils ne serviront pas à rejouer cette piste.
            if let Some((key, _)) = self.bytes.as_mut() {
                key.clear();
            }
        }
        self.prefetch_next();
        r
    }

    /// Retient les octets de la piste `index` de la file, avec sa clé.
    fn keep_bytes(&mut self, index: usize, bytes: AudioBytes) {
        let key = self.queue.get(index).map(track_key).unwrap_or_default();
        self.bytes = Some((key, bytes));
    }

    /// (Re)lance la piste en cours à `start`, éventuellement en pause.
    fn start_at(&mut self, start: Duration, paused: bool) -> Result<()> {
        let bytes = self.bytes.as_ref().map(|(_, b)| b.clone()).context("aucune piste chargée")?;
        let source = Decoder::new(Cursor::new(bytes)).context("décodage mp3 impossible")?;

        // Qualité : si la piste n'a pas la fréquence de la sortie, rodio rééchantillonne
        // par interpolation linéaire (audible). On rouvre donc la sortie à la fréquence
        // native de la piste et on laisse PipeWire/ALSA convertir avec un meilleur algorithme.
        let rate = source.sample_rate();
        if rate != self.stream_rate {
            self.stop();
            self.reopen_at_rate(rate);
        }
        if debug_enabled() {
            let q = self.current_track().map(|t| t.quality.clone()).unwrap_or_default();
            diag::report("audio", format_args!("{q} · piste {rate} Hz, sortie {} Hz", self.stream_rate));
        }

        let sink = Sink::try_new(&self.handle)?;
        sink.set_volume(self.volume);
        if paused {
            sink.pause();
        }
        // `skip_duration` décode et jette le début : fiable pour du mp3, rapide en release.
        sink.append(source.skip_duration(start));
        if let Some(old) = self.sink.replace(sink) {
            old.stop();
        }
        // Nouveau sink = file neuve : l'éventuelle piste enchaînée (gapless) meurt avec l'ancien.
        self.appended = None;
        self.base = start;
        Ok(())
    }

    /// Rouvre la sortie à `rate` Hz si l'appareil l'accepte (sinon, on garde l'actuelle).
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

    /// Enchaînement automatique en fin de piste, en sautant les flux illisibles (API synchrone : client terminal) :
    /// repeat One rejoue le morceau en cours, sinon on avance (avec bouclage si repeat = All). Voir `request_next`.
    pub fn next_auto_skipping_errors(&mut self) -> Result<bool> {
        self.next_sync(true)
    }

    /// Avance à la piste suivante en sautant celles dont le flux est illisible (adresse expirée et
    /// impossible à renouveler…). `Ok(false)` = fin de file ; les titres sautés sont ensuite lisibles
    /// via `drain_skipped`. API synchrone (client terminal) ; voir `request_next`.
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

    /// Piste précédente : en lecture aléatoire, celle jouée juste avant (historique). API synchrone (client terminal) ;
    /// voir `request_previous`.
    pub fn previous(&mut self) -> Result<()> {
        let step = self.request_previous();
        match self.settle(step) {
            Progress::Failed { error, .. } => Err(error),
            _ => Ok(()),
        }
    }

    /// Ajoute `delta` au volume (borné à 0,0–1,5) et renvoie le nouveau volume.
    pub fn change_volume(&mut self, delta: f32) -> f32 {
        self.volume = (self.volume + delta).clamp(0.0, 1.5);
        if let Some(s) = &self.sink {
            s.set_volume(self.volume);
        }
        self.volume
    }

    /// Ajoute la piste `idx` à la suite dans le sink en cours (gapless), si ses octets sont
    /// préchargés et si son format correspond exactement à la sortie ouverte — sinon, on
    /// laisse le sink se vider et l'enchaînement classique (`request_next`)
    /// reprendra avec réouverture de la sortie si besoin.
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
            diag::report("gapless", format_args!("piste {idx} ajoutée à la suite dans le sink courant"));
        }
        self.prefetch.take_for(&key); // les octets sont désormais dans le sink
        self.appended = Some((idx, bytes));
        self.prefetch_next(); // prépare la piste d'après
    }
}

/// Ce que le moteur des demandes de lecture (`requests.rs`) demande au lecteur.
impl Deck for Player {
    type Bytes = AudioBytes;

    fn track(&self, index: usize) -> Option<Track> {
        self.queue.get(index).cloned()
    }

    /// Seuls des octets déjà en mémoire sont pris ici : le tampon de pré-téléchargement, ou la piste en cours (répéter le morceau,
    /// clic sur la ligne jouée). Le thread audio ne fait ni réseau ni lecture de fichier (un montage lent, un NAS, le bloquerait
    /// comme le réseau) : fichier local et téléchargement passent par `spawn_load`.
    fn ready_bytes(&mut self, track: &Track) -> Option<AudioBytes> {
        let key = track_key(track);
        if let Some(bytes) = self.prefetch.take_for(&key) {
            return Some(bytes);
        }
        self.bytes.as_ref().filter(|(k, _)| *k == key).map(|(_, b)| b.clone())
    }

    /// Charge `track` (fichier local ou réseau) dans un fil ; le résultat revient par `loaded_rx` (voir `poll_load`).
    fn spawn_load(&mut self, ticket: u64, track: Track) {
        let (tx, identity, prefetch) = (self.loaded_tx.clone(), self.identity.clone(), self.prefetch.clone());
        let live = self.live_ticket.clone();
        std::thread::spawn(move || {
            // Demande remplacée ou annulée depuis le lancement du fil : son résultat serait ignoré, autant ne pas télécharger la piste.
            let abandoned = || live.load(Ordering::SeqCst) != ticket;
            // Une panique ne doit pas laisser la demande attendre indéfiniment : elle devient une erreur ordinaire.
            let load = || {
                if abandoned() {
                    return Err(anyhow!("demande abandonnée"));
                }
                match prefetch.take_or_wait(&track_key(&track)) {
                    // Cette piste est en cours de pré-téléchargement : on attend ce téléchargement au lieu d'en lancer un second.
                    Some(bytes) => Ok((bytes, None)),
                    // L'attente a pu durer : on revérifie avant d'ouvrir une connexion.
                    None if abandoned() => Err(anyhow!("demande abandonnée")),
                    None => track_bytes(&track, identity.as_deref()),
                }
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(load))
                .unwrap_or_else(|_| Err(anyhow!("erreur interne pendant le chargement")));
            let _ = tx.send(Loaded { ticket, result });
        });
    }

    fn start(&mut self, index: usize, nav: Nav, bytes: AudioBytes) -> Result<()> {
        self.start_loaded(index, nav, bytes)
    }

    fn renew_url(&mut self, index: usize, url: String) {
        if let Some(t) = self.queue.get_mut(index) {
            t.stream_url = url; // garde l'adresse renouvelée pour la suite
        }
    }
}
