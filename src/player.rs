//! Lecteur audio avec file d'attente. Indépendant de l'interface :
//! la future UI GTK (et MPRIS) pourra l'utiliser telle quelle.

use crate::bandcamp::{self, Track};
use crate::lock::lock_or_recover;
use crate::sequence::Sequencer;
use anyhow::{anyhow, Context, Result};
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{cpal, Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use crate::sequence::RepeatMode;

/// Nombre maximal de tentatives de pré-téléchargement par piste : évite de marteler
/// une URL morte (souvent expirée) à chaque tick (~250 ms) de la boucle d'interface.
const MAX_PREFETCH_TRIES: u32 = 3;

/// La boucle d'interface relance `prefetch_next` tant que la piste n'est pas prête :
/// au-delà de MAX_PREFETCH_TRIES échecs, on abandonne (la piste sera sautée à l'avance auto).
fn retry_prefetch(tries: u32) -> bool {
    tries < MAX_PREFETCH_TRIES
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
struct AudioBytes(Arc<Vec<u8>>);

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

/// Octets d'une piste : fichier mp3 local (`local_file`, ou album téléchargé retrouvé par l'index hors ligne)
/// s'il existe, sinon flux téléchargé.
///
/// Les adresses de flux sont signées et finissent par expirer. Si le téléchargement échoue, on relit
/// la page d'origine (une seule fois) pour obtenir une adresse fraîche. Renvoie aussi cette nouvelle
/// adresse quand elle a dû être renouvelée, pour que l'appelant la garde.
fn track_bytes(t: &Track, identity: Option<&str>) -> Result<(AudioBytes, Option<String>)> {
    if let Some(p) = &t.local_file {
        let bytes = std::fs::read(p).with_context(|| format!("lecture de {} impossible", p.display()))?;
        return Ok((bytes.into(), None));
    }
    // Album téléchargé et retrouvé sur disque (file chargée depuis le réseau, donc sans `local_file`) :
    // on lit toujours le fichier local, jamais le réseau.
    if let Some(bytes) = crate::offline::find_local_track(t, &crate::offline::offline_roots()).and_then(|p| std::fs::read(p).ok()) {
        return Ok((bytes.into(), None));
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

/// Sens de la navigation qui démarre une piste (pour tenir l'historique du mode aléatoire à jour).
#[derive(Clone, Copy)]
enum Nav {
    Forward,
    Back,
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
    bytes: Option<AudioBytes>,
    /// Piste suivante pré-téléchargée : évite le blanc entre deux pistes (voir `Prefetch`).
    prefetch: Arc<Prefetch>,
    /// Titres des pistes sautées par `next_skipping_errors` (flux illisible), vidés par `drain_skipped`.
    skipped: Vec<String>,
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
            skipped: Vec::new(),
            base: Duration::ZERO,
            seq,
            identity: None,
            appended: None,
            gapless: std::env::var_os("BANDOXYDE_NOGAPLESS").is_none(),
        })
    }

    /// Remplace la file (sans lancer la lecture).
    pub fn set_queue(&mut self, queue: Vec<Track>) {
        self.stop();
        self.queue = queue;
        self.current = 0;
        self.seq.reset(self.queue.len());
        self.prefetch.clear_slot();
        self.prefetch.clear_fails();
    }

    /// Ajoute des pistes à la fin de la file, sans interrompre la lecture ni changer la piste en cours.
    pub fn enqueue(&mut self, tracks: Vec<Track>) {
        let by = tracks.len();
        self.queue.extend(tracks);
        self.seq.extend(by);
    }

    /// Cookie de session (ou `None` après déconnexion), utilisé pour renouveler les flux expirés.
    pub fn set_identity(&mut self, identity: Option<String>) {
        self.identity = identity;
    }

    /// Arrête la lecture et abandonne la piste chaînée en gapless ; la file est conservée.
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

    /// Joue la piste `index` de la file.
    pub fn play_index(&mut self, index: usize) -> Result<()> {
        self.play_inner(index, Nav::Forward)
    }

    fn play_inner(&mut self, index: usize, nav: Nav) -> Result<()> {
        let track = self.queue.get(index).context("index hors file")?.clone();
        // Octets déjà pré-téléchargés pour CETTE piste : démarrage immédiat.
        // Le téléchargement a lieu AVANT d'arrêter l'ancien morceau : si l'URL a expiré,
        // la lecture en cours continue au lieu de s'interrompre en silence.
        let bytes: AudioBytes = match self.prefetch.take_for(&track_key(&track)) {
            Some(b) => b,
            None => {
                let (b, fresh) = track_bytes(&track, self.identity.as_deref())?;
                if let Some(url) = fresh {
                    self.queue[index].stream_url = url; // garde l'adresse renouvelée pour la suite
                }
                b
            }
        };
        self.bytes = Some(bytes);
        self.current = index;
        match nav {
            Nav::Forward => self.seq.play(index),
            Nav::Back => self.seq.commit_back(index),
        }
        let r = self.start_at(Duration::ZERO, false); // remplace (et stoppe) l'ancien sink
        self.prefetch_next();
        r
    }

    /// Pré-télécharge la piste suivante en arrière-plan (évite le blanc entre deux pistes).
    pub fn prefetch_next(&self) {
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
            match track_bytes(&next, identity.as_deref()) {
                Ok((bytes, _)) => pf.put(key.clone(), bytes),
                Err(_) => pf.bump(&key),
            }
            pf.end(&key);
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
        self.sink.as_ref().map_or(0.0, |s| (self.base + s.get_pos()).as_secs_f64())
    }

    /// Vrai si une piste est chargée et en pause.
    pub fn is_paused(&self) -> bool {
        self.sink.as_ref().is_some_and(|s| s.is_paused())
    }

    /// Lecture aléatoire activée ?
    pub fn shuffle(&self) -> bool {
        self.seq.shuffle()
    }

    /// Active ou désactive l'aléatoire ; la prochaine piste est repréparée.
    pub fn set_shuffle(&mut self, on: bool) {
        self.seq.set_shuffle(on);
        self.prefetch_next();
    }

    /// Inverse l'aléatoire et renvoie le nouvel état.
    pub fn toggle_shuffle(&mut self) -> bool {
        self.set_shuffle(!self.seq.shuffle());
        self.seq.shuffle()
    }

    /// Mode de répétition courant.
    pub fn repeat(&self) -> RepeatMode {
        self.seq.repeat()
    }

    /// Change le mode de répétition ; la prochaine piste est repréparée (le bouclage de fin de file change).
    pub fn set_repeat(&mut self, r: RepeatMode) {
        self.seq.set_repeat(r);
        self.prefetch_next(); // le bouclage de fin de file change la « prochaine » piste
    }

    /// Passe au mode de répétition suivant (voir `RepeatMode::cycle`) et le renvoie.
    pub fn cycle_repeat(&mut self) -> RepeatMode {
        let r = self.seq.repeat().cycle();
        self.set_repeat(r);
        r
    }

    /// Enchaînement automatique en fin de piste, en sautant les flux illisibles :
    /// repeat One rejoue le morceau en cours, sinon on avance (avec bouclage si repeat = All).
    pub fn next_auto_skipping_errors(&mut self) -> Result<bool> {
        if self.seq.repeat() == RepeatMode::One && !self.queue.is_empty() && self.play_index(self.current).is_ok() {
            return Ok(true);
        }
        self.next_skipping_errors()
    }

    /// Avance à la piste suivante en sautant celles dont le flux est illisible (adresse expirée et
    /// impossible à renouveler…). `Ok(false)` = fin de file ; les titres sautés sont ensuite lisibles
    /// via `drain_skipped`. Les candidates viennent de l'ordre de lecture : une piste en échec
    /// laisse donc la place à la suivante (et non à elle-même, ce qui bloquait la lecture).
    pub fn next_skipping_errors(&mut self) -> Result<bool> {
        self.skipped.clear();
        let candidates = self.seq.candidates();
        if candidates.is_empty() {
            return Ok(false);
        }
        for i in candidates {
            match self.play_index(i) {
                Ok(()) => return Ok(true),
                Err(e) => self.skipped.push(format!("{} ({e:#})", self.queue[i].title)),
            }
        }
        Err(anyhow!("pistes illisibles : {}", self.skipped.join(" ; ")))
    }

    /// Vide la liste des pistes sautées par `next_skipping_errors`.
    pub fn drain_skipped(&mut self) -> Vec<String> {
        std::mem::take(&mut self.skipped)
    }

    /// Piste précédente : en lecture aléatoire, celle jouée juste avant (historique).
    pub fn previous(&mut self) -> Result<()> {
        match self.seq.back() {
            Some(i) => self.play_inner(i, Nav::Back),
            None => Ok(()),
        }
    }

    /// Bascule pause / lecture ; renvoie vrai si le lecteur est en pause après l'appel.
    pub fn toggle_pause(&mut self) -> bool {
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

    /// Ajoute `delta` au volume (borné à 0,0–1,5) et renvoie le nouveau volume.
    pub fn change_volume(&mut self, delta: f32) -> f32 {
        self.volume = (self.volume + delta).clamp(0.0, 1.5);
        if let Some(s) = &self.sink {
            s.set_volume(self.volume);
        }
        self.volume
    }

    /// Sondage périodique (~250 ms) de la boucle d'interface :
    /// détecte le démarrage de la piste enchaînée en gapless et les fins de piste.
    pub fn poll(&mut self) -> Poll {
        if self.sink.is_none() {
            return Poll::Playing;
        }
        let len = self.sink.as_ref().map_or(0, |s| s.len());
        if self.appended.is_some() {
            // La source en file est devenue la source en cours (len est passé de 2 à 1).
            if let Some((i, bytes)) = self.appended.take_if(|_| len == 1) {
                self.current = i;
                self.bytes = Some(bytes);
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

    /// Ajoute la piste `idx` à la suite dans le sink en cours (gapless), si ses octets sont
    /// préchargés et si son format correspond exactement à la sortie ouverte — sinon, on
    /// laisse le sink se vider et l'enchaînement classique (`next_auto_skipping_errors`)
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
