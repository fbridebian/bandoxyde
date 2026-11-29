//! Lecteur audio avec file d'attente. Indépendant de l'interface :
//! la future UI GTK (et MPRIS) pourra l'utiliser telle quelle.

use crate::bandcamp::{self, Track};
use crate::lock::lock_or_recover;
use crate::requests::{Deck, Nav, Requests};
use crate::sequence::Sequencer;
use anyhow::{anyhow, Context, Result};
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{cpal, Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

pub use crate::requests::Progress;
pub use crate::sequence::RepeatMode;

/// Nombre maximal de tentatives de pré-téléchargement par piste : évite de marteler
/// une URL morte (souvent expirée) à chaque tick de la boucle d'interface.
const MAX_PREFETCH_TRIES: u32 = 3;
/// Attente maximale d'un pré-téléchargement en cours que l'on veut jouer (`Prefetch::take_or_wait`) : passé ce délai, on
/// télécharge la piste soi-même plutôt que d'attendre un fil qui se serait perdu.
const PREFETCH_WAIT: Duration = Duration::from_secs(90);
/// Intervalle de vérification pendant cette attente.
const PREFETCH_POLL: Duration = Duration::from_millis(50);

/// La boucle d'interface relance `prefetch_next` tant que la piste n'est pas prête :
/// au-delà de MAX_PREFETCH_TRIES échecs, on abandonne (la piste sera sautée à l'avance auto).
fn retry_prefetch(tries: u32) -> bool {
    tries < MAX_PREFETCH_TRIES
}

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

/// Identité d'une piste pour le pré-téléchargement : son fichier local, sinon son adresse de flux.
/// Deux pistes différentes n'ont jamais la même clé ; le numéro dans la file n'est PAS une identité
/// (il change dès que la file est remplacée).
fn track_key(t: &Track) -> String {
    match &t.local_file {
        Some(p) => format!("file:{}", p.display()),
        None => format!("url:{}", t.stream_url),
    }
}

/// Octets d'une piste, partagés entre le lecteur, le tampon de pré-téléchargement et le décodeur sans jamais être recopiés :
/// le `Vec<u8>` lu ou téléchargé est simplement placé dans un `Arc` (alors que `Arc<[u8]>::from(Vec<u8>)` recopie tout le tampon).
#[derive(Clone)]
pub(crate) struct AudioBytes(Arc<Vec<u8>>);

impl From<Vec<u8>> for AudioBytes {
    fn from(v: Vec<u8>) -> Self {
        Self(Arc::new(v))
    }
}

impl AsRef<[u8]> for AudioBytes {
    /// Permet `Cursor::new(bytes)`, donc `Decoder::new` sans copie.
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Pré-téléchargement de la piste suivante. Tout est repéré par la CLÉ de la piste, jamais par son
/// index : des octets téléchargés pour l'ancienne file ne peuvent donc pas être joués à la place d'une
/// piste de la nouvelle (ni fausser ses compteurs d'échecs).
#[derive(Default)]
struct Prefetch {
    slot: Mutex<Option<(String, AudioBytes)>>,
    fails: Mutex<HashMap<String, u32>>,
    inflight: Mutex<HashSet<String>>,
}

impl Prefetch {
    fn put(&self, key: String, bytes: AudioBytes) {
        *lock_or_recover(&self.slot) = Some((key, bytes));
    }
    /// Prend les octets si, et seulement si, ils sont ceux de `key` (sinon le tampon reste intact).
    fn take_for(&self, key: &str) -> Option<AudioBytes> {
        let mut g = lock_or_recover(&self.slot);
        if g.as_ref().is_some_and(|(k, _)| k == key) {
            g.take().map(|(_, b)| b)
        } else {
            None
        }
    }
    /// Prend les octets de `key`. Si leur pré-téléchargement est en cours, attend qu'il se termine (au plus `PREFETCH_WAIT`)
    /// plutôt que de télécharger deux fois la même piste. `None` : rien de prêt (pas de pré-téléchargement, ou échec).
    /// Ne tient aucun verrou pendant l'attente.
    fn take_or_wait(&self, key: &str) -> Option<AudioBytes> {
        let deadline = std::time::Instant::now() + PREFETCH_WAIT;
        loop {
            if let Some(b) = self.take_for(key) {
                return Some(b);
            }
            if !self.is_inflight(key) {
                // Le fil dépose les octets (`put`) AVANT de se retirer (`end`) : un dernier essai évite de manquer une arrivée
                // survenue entre les deux vérifications.
                return self.take_for(key);
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(PREFETCH_POLL);
        }
    }
    fn is_inflight(&self, key: &str) -> bool {
        lock_or_recover(&self.inflight).contains(key)
    }
    fn peek_for(&self, key: &str) -> Option<AudioBytes> {
        let g = lock_or_recover(&self.slot);
        g.as_ref().filter(|(k, _)| k == key).map(|(_, b)| b.clone())
    }
    fn has(&self, key: &str) -> bool {
        lock_or_recover(&self.slot).as_ref().is_some_and(|(k, _)| k == key)
    }
    fn clear_slot(&self) {
        *lock_or_recover(&self.slot) = None;
    }
    fn tries(&self, key: &str) -> u32 {
        lock_or_recover(&self.fails).get(key).copied().unwrap_or(0)
    }
    fn bump(&self, key: &str) {
        *lock_or_recover(&self.fails).entry(key.to_string()).or_insert(0) += 1;
    }
    fn clear_fails(&self) {
        lock_or_recover(&self.fails).clear();
    }
    /// Réserve le téléchargement de `key` ; `false` s'il est déjà en cours (pas de doublon).
    fn begin(&self, key: &str) -> bool {
        lock_or_recover(&self.inflight).insert(key.to_string())
    }
    fn end(&self, key: &str) {
        lock_or_recover(&self.inflight).remove(key);
    }
}

/// Retrouve `wanted` parmi les pistes (fraîches) d'une page : par titre d'abord, puis par numéro ;
/// une page qui ne contient qu'un morceau ne peut désigner que celui-là.
fn pick_fresh<'a>(list: &'a [Track], wanted: &Track) -> Option<&'a Track> {
    let norm = |s: &str| s.trim().to_lowercase();
    list.iter()
        .find(|x| norm(&x.title) == norm(&wanted.title))
        .or_else(|| list.iter().find(|x| x.number == wanted.number))
        .or_else(|| (list.len() == 1).then(|| &list[0]))
}

/// Octets d'une piste lisibles sans réseau : fichier mp3 local (`local_file`, ou album téléchargé retrouvé par l'index
/// hors ligne). `None` : la piste doit être téléchargée.
fn local_bytes(t: &Track) -> Option<Result<AudioBytes>> {
    if let Some(p) = &t.local_file {
        return Some(std::fs::read(p).with_context(|| format!("lecture de {} impossible", p.display())).map(AudioBytes::from));
    }
    // Album téléchargé et retrouvé sur disque (file chargée depuis le réseau, donc sans `local_file`) :
    // on lit toujours le fichier local, jamais le réseau.
    let bytes = crate::offline::find_local_track(t, &crate::offline::offline_roots()).and_then(|p| std::fs::read(p).ok())?;
    Some(Ok(bytes.into()))
}

/// Octets d'une piste : fichier mp3 local (voir `local_bytes`) s'il existe, sinon flux téléchargé. Bloque le temps du réseau :
/// le lecteur l'appelle donc toujours depuis un fil de chargement (`Deck::spawn_load`), jamais depuis le thread audio.
///
/// Les adresses de flux sont signées et finissent par expirer. Si le téléchargement échoue, on relit
/// la page d'origine (une seule fois) pour obtenir une adresse fraîche. Renvoie aussi cette nouvelle
/// adresse quand elle a dû être renouvelée, pour que l'appelant la garde.
fn track_bytes(t: &Track, identity: Option<&str>) -> Result<(AudioBytes, Option<String>)> {
    if let Some(local) = local_bytes(t) {
        return local.map(|bytes| (bytes, None));
    }
    let first = match bandcamp::download(&t.stream_url) {
        Ok(b) => return Ok((b.into(), None)),
        Err(e) => e,
    };
    // Pas de page connue, page illisible ou même adresse : on renvoie l'erreur d'origine.
    let Some(page) = t.url.as_deref().or(t.album_url.as_deref()) else { return Err(first) };
    let fresh = bandcamp::fetch_album_auth(page, identity)
        .ok()
        .and_then(|a| pick_fresh(&a.tracks, t).map(|x| x.stream_url.clone()))
        .filter(|u| u != &t.stream_url);
    let Some(url) = fresh else { return Err(first) };
    let bytes = bandcamp::download(&url)?;
    Ok((bytes.into(), Some(url)))
}

/// Résultat du chargement d'une piste (fichier ou réseau), rendu au lecteur par le fil qui l'a fait (voir `Player::poll_load`).
struct Loaded {
    /// Demande à laquelle il répond : si elle a été abandonnée entre-temps, le résultat est ignoré.
    ticket: u64,
    result: Result<(AudioBytes, Option<String>)>,
}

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
    /// Canal par lequel les fils de chargement rendent leur résultat (lu par `poll_load`).
    loaded_tx: mpsc::Sender<Loaded>,
    loaded_rx: mpsc::Receiver<Loaded>,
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
            requests: Requests::default(),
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
        if std::env::var_os("BANDOXYDE_DEBUG").is_some() {
            let q = self.current_track().map(|t| t.quality.clone()).unwrap_or_default();
            eprintln!("[audio] {q} · piste {rate} Hz, sortie {} Hz", self.stream_rate);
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
        if std::env::var_os("BANDOXYDE_DEBUG").is_some() {
            eprintln!("[gapless] piste {idx} ajoutee a la suite dans le sink courant");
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
        std::thread::spawn(move || {
            // Une panique ne doit pas laisser la demande attendre indéfiniment : elle devient une erreur ordinaire.
            let load = || match prefetch.take_or_wait(&track_key(&track)) {
                // Cette piste est en cours de pré-téléchargement : on attend ce téléchargement au lieu d'en lancer un second.
                Some(bytes) => Ok((bytes, None)),
                None => track_bytes(&track, identity.as_deref()),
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
                if std::env::var_os("BANDOXYDE_DEBUG").is_some() {
                    eprintln!("[gapless] transition sans blanc vers la piste {i}");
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

    fn track(n: u32, title: &str, url: &str) -> Track {
        Track {
            number: n,
            title: title.into(),
            artist: "A".into(),
            album: "B".into(),
            duration_secs: 1.0,
            stream_url: url.into(),
            quality: "mp3-128".into(),
            url: None,
            art_url: None,
            album_url: None,
            local_file: None,
        }
    }

    fn bytes(tag: u8) -> AudioBytes {
        vec![tag; 4].into()
    }

    #[test]
    fn octets_partages_sans_copie() {
        let v = vec![7_u8; 1024];
        let ptr = v.as_ptr();
        let b = AudioBytes::from(v);
        assert_eq!(b.as_ref().as_ptr(), ptr, "la conversion ne doit pas recopier le tampon");
        assert_eq!(b.clone().as_ref().as_ptr(), ptr, "le clone partage le même tampon");
    }

    #[test]
    fn prefetch_retry_plafonne() {
        assert!(retry_prefetch(0));
        assert!(retry_prefetch(MAX_PREFETCH_TRIES - 1));
        assert!(!retry_prefetch(MAX_PREFETCH_TRIES));
    }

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

    #[test]
    fn prefetch_is_matched_by_track_identity_not_index() {
        let p = Prefetch::default();
        p.put(track_key(&track(2, "A2", "https://a/2")), bytes(1));
        // Une autre file, une autre piste : même position, mais pas les mêmes octets.
        let other = track_key(&track(2, "B2", "https://b/2"));
        assert!(p.take_for(&other).is_none(), "ne doit jamais rendre les octets d'une autre piste");
        assert!(p.peek_for(&other).is_none());
        assert!(!p.has(&other));
        // Le tampon est resté intact pour la bonne piste.
        let mine = track_key(&track(2, "A2", "https://a/2"));
        assert!(p.has(&mine));
        assert_eq!(p.peek_for(&mine).unwrap().as_ref(), &[1, 1, 1, 1]);
        assert_eq!(p.take_for(&mine).unwrap().as_ref(), &[1, 1, 1, 1]);
        assert!(p.take_for(&mine).is_none(), "les octets ne se prennent qu'une fois");
    }

    #[test]
    fn prefetch_clear_and_overwrite() {
        let p = Prefetch::default();
        p.put("k1".into(), bytes(1));
        p.put("k2".into(), bytes(2)); // un seul tampon : le plus récent gagne
        assert!(!p.has("k1") && p.has("k2"));
        p.clear_slot();
        assert!(!p.has("k2"));
    }

    #[test]
    fn take_or_wait_attend_un_prechargement_en_cours() {
        let p = Arc::new(Prefetch::default());
        assert!(p.take_or_wait("a").is_none(), "rien de prêt ni en cours : pas d'attente");
        p.put("a".into(), vec![1, 2, 3].into());
        assert!(p.take_or_wait("a").is_some());
        assert!(p.take_or_wait("a").is_none(), "les octets ne sont pris qu'une fois");
        // Téléchargement en cours dans un autre fil : on l'attend.
        assert!(p.begin("b"));
        let pf = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            pf.put("b".into(), vec![9].into());
            pf.end("b");
        });
        assert!(p.take_or_wait("b").is_some());
        t.join().unwrap();
        // Téléchargement en cours qui échoue : l'attente s'arrête, à l'appelant de télécharger lui-même.
        assert!(p.begin("c"));
        let pf = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            pf.bump("c");
            pf.end("c");
        });
        assert!(p.take_or_wait("c").is_none());
        t.join().unwrap();
    }

    #[test]
    fn prefetch_failures_are_per_track_and_no_duplicate_downloads() {
        let p = Prefetch::default();
        assert_eq!(p.tries("a"), 0);
        p.bump("a");
        p.bump("a");
        p.bump("b");
        assert_eq!((p.tries("a"), p.tries("b")), (2, 1)); // compteurs indépendants par piste
        p.clear_fails();
        assert_eq!(p.tries("a"), 0);
        assert!(p.begin("a"), "premier téléchargement autorisé");
        assert!(!p.begin("a"), "pas de second téléchargement identique en parallèle");
        assert!(p.begin("b"));
        p.end("a");
        assert!(p.begin("a"), "de nouveau possible une fois le premier terminé");
    }

    #[test]
    fn track_key_distinguishes_streams_and_local_files() {
        let a = track(1, "x", "https://a/1");
        let mut b = track(1, "x", "https://b/1");
        assert_ne!(track_key(&a), track_key(&b));
        b.local_file = Some("/tmp/x.mp3".into());
        assert!(track_key(&b).starts_with("file:"));
        assert_ne!(track_key(&a), track_key(&b));
    }

    #[test]
    fn pick_fresh_by_title_then_number_then_single() {
        let page = vec![track(1, "Un", "u1"), track(2, "Deux", "u2"), track(3, "Trois", "u3")];
        // titre identique (casse et espaces ignorés), même si le numéro a changé
        assert_eq!(pick_fresh(&page, &track(9, "  deux ", "")).unwrap().stream_url, "u2");
        // titre modifié : repli sur le numéro
        assert_eq!(pick_fresh(&page, &track(3, "Trois (remaster)", "")).unwrap().stream_url, "u3");
        // ni titre ni numéro : introuvable
        assert!(pick_fresh(&page, &track(7, "Inconnu", "")).is_none());
        assert!(pick_fresh(&[], &track(1, "Un", "")).is_none());
        // page d'un seul morceau : c'est forcément lui
        let single = vec![track(1, "Titre actuel", "fresh")];
        assert_eq!(pick_fresh(&single, &track(5, "Ancien titre", "")).unwrap().stream_url, "fresh");
    }
}
