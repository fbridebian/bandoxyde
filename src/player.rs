//! Lecteur audio avec file d'attente. Indépendant de l'interface :
//! la future UI GTK (et MPRIS) pourra l'utiliser telle quelle.

use crate::bandcamp::{self, Track};
use anyhow::{anyhow, Context, Result};
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{cpal, Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Nombre maximal de tentatives de pré-téléchargement par piste : évite de marteler
/// une URL morte (souvent expirée) à chaque tick (~250 ms) de la boucle d'interface.
const MAX_PREFETCH_TRIES: u32 = 3;

/// La boucle d'interface relance `prefetch_next` tant que la piste n'est pas prête :
/// au-delà de MAX_PREFETCH_TRIES échecs, on abandonne (la piste sera sautée à l'avance auto).
fn retry_prefetch(tries: u32) -> bool {
    tries < MAX_PREFETCH_TRIES
}

/// Mode de répétition en fin de file / de piste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "répétition désactivée",
            Self::All => "répéter toute la file",
            Self::One => "répéter le morceau en cours",
        }
    }
}

/// Petit PRNG (xorshift64*) : évite d'ajouter une dépendance pour un simple shuffle.
fn rand_below(n: usize) -> usize {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static SEED: AtomicU64 = AtomicU64::new(0);
    if n == 0 {
        return 0;
    }
    let mut x = SEED.load(Ordering::Relaxed);
    if x == 0 {
        x = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x9E37_79B9_7F4A_7C15) | 1;
    }
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    SEED.store(x, Ordering::Relaxed);
    ((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as usize) % n
}

/// Seuil (en secondes avant la fin) à partir duquel on enchaîne la piste suivante dans le
/// même sink (gapless) : la boucle d'interface sonde toutes les ~250 ms, la marge est large.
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
/// activé, piste suivante connue, et assez proche de la fin de la piste en cours.
fn should_append_gapless(gapless: bool, has_next: bool, remaining_secs: f64) -> bool {
    gapless && has_next && remaining_secs <= GAPLESS_AHEAD_SECS
}

/// Prochain index (sans boucler) : shuffle -> aléatoire (≠ courant), sinon current+1.
fn pick_next(n: usize, current: usize, shuffle: bool) -> Option<usize> {
    if n == 0 {
        return None;
    }
    if shuffle {
        if n == 1 {
            return None;
        }
        let mut i = rand_below(n - 1);
        if i >= current {
            i += 1; // décale pour exclure `current`
        }
        Some(i)
    } else if current + 1 < n {
        Some(current + 1)
    } else {
        None
    }
}

/// Octets d'une piste : fichier mp3 local (hors ligne) s'il existe, sinon flux téléchargé.
fn track_bytes(t: &Track) -> Result<Arc<[u8]>> {
    if let Some(p) = &t.local_file {
        let bytes = std::fs::read(p).with_context(|| format!("lecture de {} impossible", p.display()))?;
        return Ok(bytes.into());
    }
    Ok(bandcamp::download(&t.stream_url)?.into())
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
    /// Données de la piste en cours, gardées pour pouvoir se déplacer sans retélécharger.
    bytes: Option<Arc<[u8]>>,
    /// Piste suivante pré-téléchargée (index, octets) : évite le blanc entre deux pistes.
    prefetched: Arc<Mutex<Option<(usize, Arc<[u8]>)>>>,
    /// Tentatives de pré-téléchargement échouées par index de piste (plafonné, voir MAX_PREFETCH_TRIES).
    prefetch_fail: Arc<Mutex<HashMap<usize, u32>>>,
    /// Titres des pistes sautées par `next_skipping_errors` (flux illisible), vidés par `drain_skipped`.
    skipped: Vec<String>,
    /// Position de départ du sink actuel (non nulle après un déplacement).
    base: Duration,
    /// Lecture aléatoire (shuffle).
    shuffle: bool,
    /// Mode de répétition.
    repeat: RepeatMode,
    /// Prochaine piste prévue (préchargée) : mise à jour à chaque `play_index`.
    pending_next: Option<usize>,
    /// Piste suivante déjà ajoutée au sink en cours (gapless) : (index, octets).
    /// Elle devient la piste en cours quand `sink.len()` retombe à 1.
    appended: Option<(usize, Arc<[u8]>)>,
    /// Enchaînement gapless activé (désactivable avec BCPLAYER_NOGAPLESS).
    gapless: bool,
}

impl Player {
    pub fn new(queue: Vec<Track>) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("aucune sortie audio disponible")?;
        let cfg = device.default_output_config().context("configuration audio illisible")?;
        let stream_rate = cfg.sample_rate().0;
        let stream_channels = cfg.channels();
        let (_stream, handle) = OutputStream::try_from_device(&device).context("ouverture de la sortie audio impossible")?;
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
            prefetched: Arc::new(Mutex::new(None)),
            prefetch_fail: Arc::new(Mutex::new(HashMap::new())),
            skipped: Vec::new(),
            base: Duration::ZERO,
            shuffle: false,
            repeat: RepeatMode::Off,
            pending_next: None,
            appended: None,
            gapless: std::env::var_os("BCPLAYER_NOGAPLESS").is_none(),
        })
    }

    /// Remplace la file (sans lancer la lecture).
    pub fn set_queue(&mut self, queue: Vec<Track>) {
        self.stop();
        self.queue = queue;
        self.current = 0;
        self.pending_next = None;
        if let Ok(mut m) = self.prefetch_fail.lock() {
            m.clear();
        }
    }

    pub fn stop(&mut self) {
        self.appended = None;
        if let Some(s) = self.sink.take() {
            s.stop();
        }
    }

    /// Une piste est chargée (en lecture ou en pause).
    pub fn has_sink(&self) -> bool {
        self.sink.is_some()
    }

    /// Volume absolu (0.0 – 1.5).
    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.5);
        if let Some(s) = &self.sink {
            s.set_volume(self.volume);
        }
    }

    pub fn queue(&self) -> &[Track] {
        &self.queue
    }

    pub fn current_index(&self) -> usize {
        self.current
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.queue.get(self.current)
    }

    /// Joue la piste `index` de la file.
    pub fn play_index(&mut self, index: usize) -> Result<()> {
        let track = self.queue.get(index).context("index hors file")?.clone();
        // Octets déjà pré-téléchargés (piste suivante) : démarrage immédiat.
        // Le téléchargement a lieu AVANT d'arrêter l'ancien morceau : si l'URL a expiré,
        // la lecture en cours continue au lieu de s'interrompre en silence.
        let bytes: Arc<[u8]> = match self.prefetched.lock().ok().and_then(|mut p| p.take()) {
            Some((i, b)) if i == index => b,
            _ => track_bytes(&track)?,
        };
        self.bytes = Some(bytes);
        self.current = index;
        self.pending_next = pick_next(self.queue.len(), index, self.shuffle);
        let r = self.start_at(Duration::ZERO, false); // remplace (et stoppe) l'ancien sink
        self.prefetch_next();
        r
    }

    /// Pré-télécharge la piste suivante en arrière-plan (évite le blanc entre deux pistes).
    pub fn prefetch_next(&self) {
        let expected = self.pending_next.or_else(|| pick_next(self.queue.len(), self.current, self.shuffle));
        let Some(expected) = expected else { return };
        let Some(next) = self.queue.get(expected).cloned() else { return };
        if let Ok(p) = self.prefetched.lock() {
            if p.as_ref().is_some_and(|(i, _)| *i == expected) {
                return;
            }
        }
        let tries = self.prefetch_fail.lock().ok().and_then(|m| m.get(&expected).copied()).unwrap_or(0);
        if !retry_prefetch(tries) {
            return; // URL morte : on arrête de réessayer en boucle
        }
        let pf = self.prefetched.clone();
        let fail = self.prefetch_fail.clone();
        std::thread::spawn(move || match track_bytes(&next) {
            Ok(bytes) => {
                if let Ok(mut p) = pf.lock() {
                    *p = Some((expected, bytes));
                }
            }
            Err(_) => {
                if let Ok(mut m) = fail.lock() {
                    *m.entry(expected).or_insert(0) += 1;
                }
            }
        });
    }

    /// (Re)lance la piste en cours à `start`, éventuellement en pause.
    fn start_at(&mut self, start: Duration, paused: bool) -> Result<()> {
        let bytes = self.bytes.clone().context("aucune piste chargée")?;
        let source = Decoder::new(Cursor::new(bytes)).context("décodage mp3 impossible")?;

        // Qualité : si la piste n'a pas la fréquence de la sortie, rodio rééchantillonne
        // par interpolation linéaire (audible). On rouvre donc la sortie à la fréquence
        // native de la piste et on laisse PipeWire/ALSA convertir avec un meilleur algorithme.
        let rate = source.sample_rate();
        if rate != self.stream_rate {
            self.stop();
            self.reopen_at_rate(rate);
        }
        if std::env::var_os("BCPLAYER_DEBUG").is_some() {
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

    /// Se déplace dans la piste en cours (en secondes).
    pub fn seek(&mut self, secs: f64) -> Result<()> {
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
    pub fn position(&self) -> f64 {
        self.sink
            .as_ref()
            .map_or(0.0, |s| (self.base + s.get_pos()).as_secs_f64())
    }

    pub fn is_paused(&self) -> bool {
        self.sink.as_ref().map_or(false, |s| s.is_paused())
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn set_shuffle(&mut self, on: bool) {
        self.shuffle = on;
        self.pending_next = pick_next(self.queue.len(), self.current, on);
        self.prefetch_next();
    }

    pub fn toggle_shuffle(&mut self) -> bool {
        self.set_shuffle(!self.shuffle);
        self.shuffle
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn set_repeat(&mut self, r: RepeatMode) {
        self.repeat = r;
    }

    pub fn cycle_repeat(&mut self) -> RepeatMode {
        self.repeat = self.repeat.cycle();
        self.repeat
    }

    /// Prochain index avec bouclage si repeat = All (shuffle : l'aléatoire boucle de lui-même).
    fn peek_next_wrapped(&self) -> Option<usize> {
        pick_next(self.queue.len(), self.current, self.shuffle).or_else(|| {
            if self.repeat == RepeatMode::All && !self.queue.is_empty() && !self.shuffle {
                Some(0)
            } else {
                None
            }
        })
    }

    /// Piste suivante (bouton « suivant ») : shuffle-aware ; boucle en fin de file si repeat = All.
    pub fn next(&mut self) -> Result<bool> {
        let i = self.pending_next.take().or_else(|| self.peek_next_wrapped());
        let Some(i) = i else { return Ok(false) };
        self.play_index(i)?;
        Ok(true)
    }

    /// Enchaînement automatique en fin de piste, en sautant les flux illisibles :
    /// repeat One rejoue le morceau en cours, sinon on avance (avec bouclage si repeat = All).
    pub fn next_auto_skipping_errors(&mut self) -> Result<bool> {
        if self.repeat == RepeatMode::One && !self.queue.is_empty() && self.play_index(self.current).is_ok() {
            return Ok(true);
        }
        self.next_skipping_errors()
    }

    /// Avance à la piste suivante en sautant celles dont le flux est illisible
    /// (URL signée expirée…), borné à la taille de la file. `Ok(false)` = fin de file ;
    /// les titres sautés sont ensuite lisibles via `drain_skipped`.
    pub fn next_skipping_errors(&mut self) -> Result<bool> {
        self.skipped.clear();
        let n = self.queue.len();
        if n == 0 {
            return Ok(false);
        }
        let mut tried: Vec<usize> = Vec::new();
        loop {
            let i = match self.pending_next.take().or_else(|| self.peek_next_wrapped()) {
                Some(i) if !tried.contains(&i) => i,
                _ => break,
            };
            if tried.len() >= n {
                break; // sécurité anti-boucle (shuffle)
            }
            tried.push(i);
            match self.play_index(i) {
                Ok(()) => return Ok(true),
                Err(e) => {
                    self.skipped.push(format!("{} ({e:#})", self.queue[i].title));
                }
            }
        }
        if self.skipped.is_empty() {
            Ok(false)
        } else {
            Err(anyhow!("pistes illisibles : {}", self.skipped.join(" ; ")))
        }
    }

    /// Vide la liste des pistes sautées par `next_skipping_errors`.
    pub fn drain_skipped(&mut self) -> Vec<String> {
        std::mem::take(&mut self.skipped)
    }

    pub fn previous(&mut self) -> Result<()> {
        self.play_index(self.current.saturating_sub(1))
    }

    pub fn toggle_pause(&mut self) -> bool {
        match &self.sink {
            Some(s) if s.is_paused() => { s.play(); false }
            Some(s) => { s.pause(); true }
            None => false,
        }
    }

    pub fn change_volume(&mut self, delta: f32) -> f32 {
        self.volume = (self.volume + delta).clamp(0.0, 1.5);
        if let Some(s) = &self.sink {
            s.set_volume(self.volume);
        }
        self.volume
    }

    /// Vrai quand la piste en cours est terminée.
    pub fn finished(&self) -> bool {
        self.sink.as_ref().map_or(false, |s| s.empty())
    }

    /// Sondage périodique (~250 ms) de la boucle d'interface :
    /// détecte le démarrage de la piste enchaînée en gapless et les fins de piste.
    pub fn poll(&mut self) -> Poll {
        if self.sink.is_none() {
            return Poll::Playing;
        }
        let len = self.sink.as_ref().map_or(0, |s| s.len());
        if self.appended.is_some() {
            if len == 1 {
                // La source en file est devenue la source en cours (len est passé de 2 à 1).
                let (i, bytes) = self.appended.take().unwrap();
                self.current = i;
                self.bytes = Some(bytes);
                self.base = Duration::ZERO;
                self.pending_next = pick_next(self.queue.len(), i, self.shuffle);
                self.prefetch_next();
                if std::env::var_os("BCPLAYER_DEBUG").is_some() {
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
            let expected = self.pending_next.or_else(|| self.peek_next_wrapped());
            if should_append_gapless(true, expected.is_some(), remaining) {
                if let Some(idx) = expected {
                    self.try_append(idx);
                }
            }
        }
        Poll::Playing
    }

    /// Ajoute la piste `idx` à la suite dans le sink en cours (gapless), si ses octets sont
    /// préchargés et si son format correspond exactement à la sortie ouverte — sinon, on
    /// laisse le sink se vider et l'enchaînement classique (`next_auto_skipping_errors`)
    /// reprendra avec réouverture de la sortie si besoin.
    fn try_append(&mut self, idx: usize) {
        if self.appended.is_some() {
            return;
        }
        let bytes = self
            .prefetched
            .lock()
            .ok()
            .and_then(|p| p.as_ref().filter(|(i, _)| *i == idx).map(|(_, b)| b.clone()));
        let Some(bytes) = bytes else { return };
        let Ok(src) = Decoder::new(Cursor::new(bytes.clone())) else { return };
        if src.sample_rate() != self.stream_rate || src.channels() != self.stream_channels {
            return;
        }
        let Some(sink) = self.sink.as_ref() else { return };
        sink.append(src);
        if std::env::var_os("BCPLAYER_DEBUG").is_some() {
            eprintln!("[gapless] piste {idx} ajoutee a la suite dans le sink courant");
        }
        if let Ok(mut p) = self.prefetched.lock() {
            if p.as_ref().is_some_and(|(i, _)| *i == idx) {
                *p = None;
            }
        }
        self.appended = Some((idx, bytes));
        self.pending_next = pick_next(self.queue.len(), idx, self.shuffle);
        self.prefetch_next();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_next_sans_shuffle() {
        assert_eq!(pick_next(0, 0, false), None);
        assert_eq!(pick_next(3, 0, false), Some(1));
        assert_eq!(pick_next(3, 1, false), Some(2));
        assert_eq!(pick_next(3, 2, false), None); // fin de file
    }

    #[test]
    fn pick_next_shuffle_exclut_courant() {
        for cur in 0..5 {
            for _ in 0..20 {
                let i = pick_next(5, cur, true).unwrap();
                assert_ne!(i, cur);
                assert!(i < 5);
            }
        }
        assert_eq!(pick_next(1, 0, true), None); // file d'une piste : rien après
    }

    #[test]
    fn prefetch_retry_plafonne() {
        assert!(retry_prefetch(0));
        assert!(retry_prefetch(2));
        assert!(!retry_prefetch(3));
        assert!(!retry_prefetch(10));
    }

    #[test]
    fn gapless_seuil() {
        assert!(should_append_gapless(true, true, 2.9));
        assert!(should_append_gapless(true, true, 0.0));
        assert!(should_append_gapless(true, true, -0.5)); // piste déjà terminée côté métadonnées
        assert!(!should_append_gapless(true, true, 3.1));
        assert!(!should_append_gapless(true, false, 1.0)); // pas de piste suivante
        assert!(!should_append_gapless(false, true, 1.0)); // gapless désactivé
    }
}
