//! Récupération et analyse d'une page Bandcamp (album ou morceau).
//!
//! Bandcamp n'a pas d'API publique : les infos de lecture sont dans l'attribut
//! `data-tralbum` d'une balise <script>, au format JSON.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

pub(crate) const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";

static AGENT: OnceLock<ureq::Agent> = OnceLock::new();

/// Intervalle minimal entre deux requêtes vers bandcamp.com (évite les 429 de rate-limiting).
const MIN_REQ_INTERVAL: Duration = Duration::from_millis(300);

/// Cadence des requêtes vers bandcamp.com, partagée par tous les threads.
#[derive(Default)]
struct Pacing {
    /// Premier instant où la prochaine requête peut partir (créneau suivant le dernier réservé).
    next_free: Option<Instant>,
    /// Après un 429/503, toutes les requêtes sont suspendues jusqu'à cet instant :
    /// Bandcamp limite aussi le volume (≈100 pages HTML avant 429), cette pause laisse le
    /// compteur se remplir au lieu d'enchaîner les échecs.
    cooldown_until: Option<Instant>,
}

impl Pacing {
    /// `None` : la requête peut partir maintenant (son créneau est réservé) ; `Some(d)` : il faut attendre `d`,
    /// puis redemander (une pause 429 a pu être déclarée entre-temps).
    fn reserve(&mut self, now: Instant) -> Option<Duration> {
        let ready = [self.next_free, self.cooldown_until].into_iter().flatten().max();
        match ready.filter(|t| *t > now) {
            Some(t) => Some(t - now),
            None => {
                self.next_free = Some(now + MIN_REQ_INTERVAL);
                None
            }
        }
    }

    /// Déclare une pause de `wait` (jamais raccourcie si une pause plus longue est déjà en cours).
    /// Renvoie vrai si une pause était déjà en cours (elle a donc déjà été annoncée).
    fn start_cooldown(&mut self, now: Instant, wait: Duration) -> bool {
        let already = self.cooldown_until.is_some_and(|u| u > now);
        let until = now + wait;
        self.cooldown_until = Some(self.cooldown_until.map_or(until, |u| u.max(until)));
        already
    }
}

static PACING: Mutex<Pacing> = Mutex::new(Pacing { next_free: None, cooldown_until: None });

fn pacing() -> MutexGuard<'static, Pacing> {
    // Un thread qui a paniqué ne doit pas désactiver la limitation de cadence.
    PACING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Attend si la dernière requête est trop récente, ou si un 429 récent impose une pause.
/// Le verrou n'est tenu que le temps de calculer l'attente : les threads dorment sans le bloquer,
/// de sorte qu'un thread qui reçoit un 429 peut déclarer sa pause immédiatement.
fn throttle() {
    loop {
        // Instruction séparée : le verrou est relâché à la fin de la ligne, avant le `sleep`
        // (dans un `while let`, il resterait tenu pendant tout le corps de la boucle).
        let wait = pacing().reserve(Instant::now());
        match wait {
            Some(w) => std::thread::sleep(w),
            None => return,
        }
    }
}

/// Pause imposée après un 429 (trop de requêtes) : 1 minute, ou plus si le serveur l'exige (Retry-After).
const RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);
/// Nombre maximal de nouvelles tentatives après des 429 successifs.
const MAX_429_RETRIES: u32 = 3;

/// Rappel appelé quand une pause « trop de requêtes » (429) commence : l'interface y affiche un message.
type RateLimitHook = Box<dyn Fn(Duration) + Send + Sync>;
static RATE_LIMIT_HOOK: Mutex<Option<RateLimitHook>> = Mutex::new(None);

/// Enregistre (ou remplace) le rappel de notification des pauses 429 ; sans lui, seul stderr est informé.
pub fn set_rate_limit_hook(f: impl Fn(Duration) + Send + Sync + 'static) {
    if let Ok(mut h) = RATE_LIMIT_HOOK.lock() {
        *h = Some(Box::new(f));
    }
}

fn notify_rate_limit(wait: Duration) {
    if let Ok(h) = RATE_LIMIT_HOOK.lock() {
        if let Some(f) = h.as_ref() {
            f(wait);
        }
    }
}

/// Attente avant une nouvelle tentative : 429 -> au moins 1 minute (Retry-After s'il est plus long) ;
/// 503 -> Retry-After (plafonné à 30 s) sinon backoff 2^n s.
fn retry_wait(code: u16, retry_after: Option<&str>, attempt: u32) -> Duration {
    let header = retry_after.and_then(|s| s.trim().parse::<u64>().ok());
    if code == 429 {
        return RATE_LIMIT_WAIT.max(Duration::from_secs(header.unwrap_or(0).min(600)));
    }
    header.map(|s| Duration::from_secs(s.min(30))).unwrap_or_else(|| Duration::from_secs((1u64 << attempt.min(4)).min(16)))
}

/// Exécute `f` (qui reconstruit la requête à chaque essai) avec retry sur 429/503.
/// `throttle_first` = espacer les requêtes (bandcamp.com ; pas les CDN de flux).
pub(crate) fn call_with_retry(
    mut f: impl FnMut() -> std::result::Result<ureq::Response, ureq::Error>,
    throttle_first: bool,
) -> Result<ureq::Response> {
    let mut attempt = 0u32;
    loop {
        if throttle_first {
            throttle();
        }
        match f() {
            Ok(resp) => return Ok(resp),
            Err(ureq::Error::Status(code @ (429 | 503), resp)) => {
                attempt += 1;
                let wait = retry_wait(code, resp.header("retry-after"), attempt);
                // Une pause déjà en cours (autre thread) a déjà été annoncée : un seul message par pause.
                let mut already_announced = false;
                if throttle_first {
                    already_announced = pacing().start_cooldown(Instant::now(), wait);
                }
                if code == 429 && !already_announced {
                    notify_rate_limit(wait);
                }
                drop(resp);
                if attempt > if code == 429 { MAX_429_RETRIES } else { 6 } {
                    bail!("trop de requêtes (HTTP {code}), réessaie plus tard");
                }
                eprintln!("[http] {code} reçu, nouvelle tentative dans {wait:?}");
                std::thread::sleep(wait);
            }
            Err(ureq::Error::Status(code, resp)) => {
                // Erreur HTTP non retentée (400, 403…) : inclure un extrait du corps
                // (souvent un JSON d'erreur Bandcamp) pour le diagnostic.
                let mut r = resp.into_reader();
                let mut buf = Vec::new();
                let _ = r.by_ref().take(300).read_to_end(&mut buf);
                let snippet: String = String::from_utf8_lossy(&buf).trim().chars().take(300).collect();
                let msg = if snippet.is_empty() { format!("HTTP {code}") } else { format!("HTTP {code} : {snippet}") };
                return Err(anyhow!(msg)).context("requête échouée");
            }
            Err(e) => return Err(anyhow::Error::from(e)).context("requête échouée"),
        }
    }
}
static AGENT_NOREDIR: OnceLock<ureq::Agent> = OnceLock::new();
static AGENT_STREAM: OnceLock<ureq::Agent> = OnceLock::new();

/// Agent HTTP partagé pour les pages et l'API : pool de connexions réutilisées + timeout 30 s
/// (sans timeout, une requête peut bloquer indéfiniment).
pub fn agent() -> &'static ureq::Agent {
    AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout(Duration::from_secs(30)).build())
}

/// Agent sans redirection : elles sont suivies à la main pour garder le contrôle du cookie.
pub(crate) fn agent_noredir() -> &'static ureq::Agent {
    AGENT_NOREDIR.get_or_init(|| ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(30)).build())
}

/// Agent pour les flux audio (gros transferts) : PAS de plafond global (un morceau
/// long doit pouvoir dépasser quelques minutes), mais timeouts de connexion et
/// d'inactivité par lecture — un flux bloqué échoue en ≤ 30 s au lieu de planter.
/// (`timeout()` d'ureq serait une deadline globale incluant la lecture du corps.)
fn agent_stream() -> &'static ureq::Agent {
    AGENT_STREAM.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .timeout_write(Duration::from_secs(30))
            .build()
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub number: u32,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub stream_url: String,
    /// Clé du flux retenu (ex. "mp3-128", "mp3-v0").
    pub quality: String,
    /// Page du morceau (`title_link`), si la page en donne une : permet d'ajouter
    /// juste ce morceau à une playlist locale.
    pub url: Option<String>,
    /// Pochette de la piste (dans une playlist, chaque piste peut avoir la sienne) ;
    /// sinon celle de l'album.
    pub art_url: Option<String>,
    /// Page de l'album d'origine (renseigné pour les pistes de playlist) : permet
    /// d'afficher dans l'en-tête les mêmes infos qu'en lecture d'album direct
    /// (date de sortie, tags, à propos, crédits, lien). `None` pour un album chargé
    /// directement (les infos sont déjà celles de la page).
    pub album_url: Option<String>,
    /// Fichier mp3 local (téléchargement hors ligne) : prioritaire sur `stream_url`.
    #[serde(default)]
    pub local_file: Option<PathBuf>,
}

#[derive(Deserialize)]
struct TrAlbum {
    artist: Option<String>,
    current: Option<Current>,
    /// Sur une page de morceau : URL (souvent relative) de l'album d'origine.
    album_url: Option<String>,
    #[serde(default)]
    trackinfo: Vec<TrackInfo>,
    // Champs optionnels lus en `Value` : un type inattendu ne doit jamais empêcher la lecture.
    album_release_date: Option<serde_json::Value>,
    art_id: Option<serde_json::Value>,
}

#[derive(Deserialize, Default)]
struct Current {
    title: Option<String>,
    release_date: Option<serde_json::Value>,
    about: Option<serde_json::Value>,
    credits: Option<serde_json::Value>,
    art_id: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct TrackInfo {
    title: Option<String>,
    artist: Option<String>,
    track_num: Option<u32>,
    duration: Option<f64>,
    title_link: Option<String>,
    file: Option<HashMap<String, String>>,
}

/// Vrai si l'URL pointe vers bandcamp.com ou un de ses sous-domaines.
/// Garde-fou : le cookie de session ne doit jamais partir ailleurs. Le contrôle est strict (en cas de doute : faux) :
/// l'autorité doit être `hôte` ou `hôte:port` avec des caractères sûrs, donc ni `utilisateur:mdp@hôte` (où
/// `https://x.bandcamp.com:a@evil.com/` désignerait en réalité evil.com), ni antislash (traité comme `/` par la crate `url`).
pub fn is_bandcamp_host(url: &str) -> bool {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or("");
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if port.is_some_and(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    if !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.') {
        return false;
    }
    let host = host.to_ascii_lowercase();
    host == "bandcamp.com" || host.ends_with(".bandcamp.com")
}

/// Vrai si le cookie de session peut être envoyé à cette URL : bandcamp.com (ou un sous-domaine) **en https**.
/// Jamais en clair : le cookie donne accès au compte.
pub(crate) fn is_cookie_target(url: &str) -> bool {
    url.starts_with("https://") && is_bandcamp_host(url)
}

/// Télécharge une page et renvoie ses pistes jouables (sans identification).
pub fn fetch_tracks(url: &str) -> Result<Vec<Track>> {
    fetch_tracks_auth(url, None)
}

/// Comme `fetch_tracks`, avec le cookie `identity` si fourni. Le cookie n'est envoyé qu'aux
/// domaines bandcamp.com ; les redirections sont suivies à la main pour garder ce contrôle
/// (un sous-domaine bandcamp.com peut rediriger vers le domaine personnel d'un artiste).
pub fn fetch_tracks_auth(url: &str, identity: Option<&str>) -> Result<Vec<Track>> {
    fetch_album_auth(url, identity).map(|a| a.tracks)
}

/// Infos de l'album + pistes (avec le cookie si fourni, même garde-fous que ci-dessus).
pub fn fetch_album_auth(url: &str, identity: Option<&str>) -> Result<Album> {
    parse_album(&fetch_page(url, identity)?, url)
}

/// Album + champs détectés dans la page (noms seulement), en une seule requête. Pour diagnostic.
pub fn inspect(url: &str, identity: Option<&str>) -> Result<(Album, String)> {
    let html = fetch_page(url, identity)?;
    Ok((parse_album(&html, url)?, describe_keys(&html)))
}

/// Origine d'une URL (`schéma://hôte/`) — ex. page racine du domaine d'un artiste.
pub fn origin_of(url: &str) -> String {
    join_location(url, "/")
}

pub(crate) fn join_location(current: &str, loc: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    let scheme_end = current.find("://").map(|i| i + 3).unwrap_or(0);
    let host_end = current[scheme_end..].find('/').map(|i| i + scheme_end).unwrap_or(current.len());
    let base = &current[..host_end];
    if loc.starts_with('/') {
        format!("{base}{loc}")
    } else {
        format!("{base}/{loc}")
    }
}

pub fn fetch_page(url: &str, identity: Option<&str>) -> Result<String> {
    let agent = agent_noredir();
    let mut current = url.to_string();
    for _ in 0..6 {
        // La requête est reconstruite à chaque essai (retry 429) : `call()` la consomme.
        let resp = call_with_retry(
            || {
                let mut r = agent.get(&current).set("User-Agent", USER_AGENT);
                if let Some(id) = identity {
                    if is_cookie_target(&current) {
                        r = r.set("Cookie", &format!("identity={id}"));
                    }
                }
                r.call()
            },
            true,
        )?;
        if (300..400).contains(&resp.status()) {
            let loc = resp.header("Location").context("redirection sans destination")?.to_string();
            current = join_location(&current, &loc);
            continue;
        }
        return Ok(resp.into_string()?);
    }
    bail!("trop de redirections")
}

/// GET JSON vers une API bandcamp.com (sans cookie ; ex. discover). Pool + timeout de l'agent partagé.
pub fn get_json(url: &str) -> Result<String> {
    let resp = call_with_retry(|| agent().get(url).set("User-Agent", USER_AGENT).set("Accept", "application/json").call(), true)?;
    Ok(resp.into_string()?)
}

/// POST JSON vers une API bandcamp.com (sans cookie ; ex. recherche globale).
pub fn post_json(url: &str, body: &str) -> Result<String> {
    let resp = call_with_retry(
        || {
            agent()
                .post(url)
                .set("User-Agent", USER_AGENT)
                .set("Accept", "application/json")
                .set("Content-Type", "application/json")
                .send_string(body)
        },
        true,
    )?;
    Ok(resp.into_string()?)
}

/// Taille maximale acceptée pour un flux ou une pochette téléchargés en mémoire (garde-fou : un serveur défaillant
/// ne doit pas pouvoir remplir la RAM). Large : ≈ 4 h de mp3 en 128 kb/s.
const MAX_DOWNLOAD_BYTES: u64 = 256 << 20;

/// Lit `r` en entier en refusant plus de `max` octets.
fn read_capped(r: impl Read, max: u64, capacity_hint: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(capacity_hint);
    // `max + 1` : lire un octet de plus suffit à savoir que la limite est dépassée.
    r.take(max.saturating_add(1)).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        bail!("fichier distant trop volumineux (plus de {} Mo) : téléchargement abandonné", max >> 20);
    }
    Ok(buf)
}

/// Télécharge un flux audio en mémoire (mp3 128k : quelques Mo), dans la limite de `MAX_DOWNLOAD_BYTES`.
pub fn download(url: &str) -> Result<Vec<u8>> {
    let resp = call_with_retry(|| agent_stream().get(url).set("User-Agent", USER_AGENT).call(), false)
        .with_context(|| "téléchargement du flux échoué")?;
    // Taille annoncée (bornée à 64 Mo pour la réservation) : évite les réallocations successives du tampon.
    let declared = resp.header("Content-Length").and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|n| n > MAX_DOWNLOAD_BYTES) {
        bail!("fichier distant trop volumineux (plus de {} Mo) : téléchargement abandonné", MAX_DOWNLOAD_BYTES >> 20);
    }
    let hint = declared.unwrap_or(0).min(64 << 20) as usize;
    read_capped(resp.into_reader(), MAX_DOWNLOAD_BYTES, hint)
}

/// Extrait la valeur d'un attribut HTML (entre guillemets doubles) et décode
/// les entités courantes. Suffisant pour `data-tralbum`, dont le JSON est échappé.
pub fn extract_attr(html: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = html.find(&needle)? + needle.len();
    let len = html[start..].find('"')?;
    Some(decode_entities(&html[start..start + len]))
}

/// Décode `&quot;`, `&#39;`, `&lt;`, `&gt;` et `&amp;` en une seule passe (une entité décodée n'est jamais
/// redécodée : `&amp;quot;` donne `&quot;`). `data-tralbum` pèse souvent plusieurs centaines de Ko.
fn decode_entities(raw: &str) -> String {
    const ENTITIES: [(&str, char); 5] = [("&quot;", '"'), ("&#39;", '\''), ("&lt;", '<'), ("&gt;", '>'), ("&amp;", '&')];
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        match ENTITIES.iter().find(|(e, _)| rest.starts_with(e)) {
            Some((e, c)) => {
                out.push(*c);
                rest = &rest[e.len()..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Comme `extract_attr`, mais en cherchant après `anchor` (ex. `id="PlaylistPage"`).
pub fn extract_attr_after(html: &str, anchor: &str, name: &str) -> Option<String> {
    let pos = html.find(anchor)?;
    extract_attr(&html[pos..], name)
}

/// URL de l'album indiquée à la racine de `data-tralbum` (présente sur les pages
/// de morceau : `album_url` y pointe vers l'album d'origine, souvent en relatif).
pub fn page_album_url(html: &str, page_url: &str) -> Option<String> {
    let raw = extract_attr(html, "data-tralbum")?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    v.get("album_url")
        .and_then(|u| u.as_str())
        .filter(|u| u.starts_with('/') || u.starts_with("http"))
        .map(|u| join_location(page_url, u))
        .filter(|u| u.starts_with("https://"))
}

/// Date de sortie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub day: u32,
    pub month: u32,
    pub year: i32,
}

const MOIS: [&str; 12] =
    ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];

impl Release {
    /// « 8 mars 2024 »
    pub fn french(&self) -> String {
        let day = if self.day == 1 { "1er".to_string() } else { self.day.to_string() };
        // `month` peut venir d'un fichier de cache relu tel quel : jamais d'index direct.
        let month = MOIS.get(self.month.wrapping_sub(1) as usize).copied().unwrap_or("?");
        format!("{day} {month} {}", self.year)
    }
}

/// Lit « 08 Mar 2024 00:00:00 GMT » (format de Bandcamp) ou « 2024-03-08… » (ISO).
pub fn parse_release(s: &str) -> Option<Release> {
    let s = s.trim();
    let parts: Vec<&str> = s.split_whitespace().collect();
    let (day, month, year) = if parts.len() >= 3 && parts[0].chars().all(|c| c.is_ascii_digit()) {
        let month = match parts[1].get(..3)?.to_ascii_lowercase().as_str() {
            "jan" => 1,
            "feb" => 2,
            "mar" => 3,
            "apr" => 4,
            "may" => 5,
            "jun" => 6,
            "jul" => 7,
            "aug" => 8,
            "sep" => 9,
            "oct" => 10,
            "nov" => 11,
            "dec" => 12,
            _ => return None,
        };
        (parts[0].parse::<u32>().ok()?, month, parts[2].parse::<i32>().ok()?)
    } else if s.get(4..5) == Some("-") && s.get(7..8) == Some("-") {
        (s.get(8..10)?.parse().ok()?, s.get(5..7)?.parse().ok()?, s.get(..4)?.parse().ok()?)
    } else {
        return None;
    };
    ((1..=31).contains(&day) && (1..=12).contains(&month) && (1900..=2100).contains(&year)).then_some(Release { day, month, year })
}

/// Infos d'album pour l'affichage. Tout est facultatif : une page peut en omettre une partie.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlbumInfo {
    pub url: String,
    pub title: String,
    pub artist: String,
    pub release: Option<Release>,
    pub tags: Vec<String>,
    pub about: Option<String>,
    pub credits: Option<String>,
    /// Pochette (URL https).
    pub art_url: Option<String>,
    /// URL de l'album d'origine quand la page est un morceau (`album_url` racine de
    /// data-tralbum, rendue absolue). Sert notamment à indexer les téléchargements.
    #[serde(default)]
    pub page_album_url: Option<String>,
    /// Nombre de pistes de l'album (y compris celles non écoutables en streaming).
    pub track_count: usize,
    pub duration_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Album {
    pub info: AlbumInfo,
    pub tracks: Vec<Track>,
}

fn fmt_total(secs: f64) -> String {
    let mins = (secs / 60.0).round() as u64;
    if mins >= 60 {
        format!("{} h {:02}", mins / 60, mins % 60)
    } else {
        format!("{mins} min")
    }
}

impl AlbumInfo {
    /// « 8 mars 2024 · 5 pistes · 17 min » (les éléments inconnus sont omis).
    pub fn meta_line(&self) -> String {
        let mut parts = vec![];
        if let Some(r) = &self.release {
            parts.push(r.french());
        }
        if self.track_count > 0 {
            parts.push(format!("{} {}", self.track_count, if self.track_count == 1 { "piste" } else { "pistes" }));
        }
        if self.duration_secs >= 30.0 {
            parts.push(fmt_total(self.duration_secs));
        }
        parts.join(" · ")
    }
}

fn text_of(v: &Option<serde_json::Value>) -> Option<String> {
    match v {
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

fn art_id_of(v: &Option<serde_json::Value>) -> Option<String> {
    match v.as_ref()? {
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => Some(s.clone()),
        _ => None,
    }
}

#[derive(Default)]
struct LdInfo {
    date: Option<String>,
    image: Option<String>,
    tags: Vec<String>,
    keys: Vec<String>,
}

/// Bloc JSON-LD (`<script type="application/ld+json">`) : date, image et mots-clés.
fn parse_ld(html: &str) -> LdInfo {
    use serde_json::Value;
    let mut out = LdInfo::default();
    let Some(i) = html.find("application/ld+json") else { return out };
    let rest = &html[i..];
    let Some(gt) = rest.find('>') else { return out };
    let body = &rest[gt + 1..];
    let Some(end) = body.find("</script>") else { return out };
    let Ok(v) = serde_json::from_str::<Value>(body[..end].trim()) else { return out };
    if let Some(o) = v.as_object() {
        out.keys = o.keys().cloned().collect();
    }
    out.date = v.get("datePublished").and_then(Value::as_str).map(String::from);
    out.image = match v.get("image") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Array(a)) => a.iter().find_map(|x| x.as_str().map(String::from)),
        _ => None,
    };
    let clean = |s: &str| {
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    };
    out.tags = match v.get("keywords") {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().and_then(clean)).collect(),
        Some(Value::String(s)) => s.split(',').filter_map(clean).collect(),
        _ => vec![],
    };
    out
}

/// Contenu d'une balise `<meta property="…" content="…">`.
fn meta_content(html: &str, property: &str) -> Option<String> {
    let needle = format!("\"{property}\"");
    let mut rest = html;
    while let Some(p) = rest.find("<meta") {
        let tag_rest = &rest[p..];
        let end = tag_rest.find('>')?;
        let tag = &tag_rest[..end];
        if tag.contains(&needle) {
            if let Some(c) = extract_attr(tag, "content") {
                return Some(c);
            }
        }
        rest = &tag_rest[end..];
    }
    None
}

/// Noms des champs reconnus dans la page (jamais les valeurs) : sert au diagnostic (`bandoxyde info`).
pub fn describe_keys(html: &str) -> String {
    let names = |v: Option<&serde_json::Value>| -> String {
        v.and_then(|v| v.as_object()).map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_else(|| "(absent)".into())
    };
    let tralbum: Option<serde_json::Value> = extract_attr(html, "data-tralbum").and_then(|r| serde_json::from_str(&r).ok());
    let ld = parse_ld(html);
    format!(
        "data-tralbum : {}\ndata-tralbum.current : {}\nld+json : {}\nog:image : {}",
        names(tralbum.as_ref()),
        names(tralbum.as_ref().and_then(|t| t.get("current"))),
        if ld.keys.is_empty() { "(absent)".to_string() } else { ld.keys.join(", ") },
        if meta_content(html, "og:image").is_some() { "oui" } else { "non" },
    )
}

/// Infos d'album seules (sans exiger de piste écoutable) — utile en lecture de playlist,
/// où l'album d'une piste peut n'être pas écoutable en streaming.
pub fn parse_album_info(html: &str, page_url: &str) -> Result<AlbumInfo> {
    Ok(parse_album_parts(html, page_url)?.0)
}

/// Infos d'album d'une page distante (avec le cookie si fourni).
pub fn fetch_album_info_auth(url: &str, identity: Option<&str>) -> Result<AlbumInfo> {
    let html = fetch_page(url, identity)?;
    parse_album_info(&html, url)
}

fn parse_album_parts(html: &str, page_url: &str) -> Result<(AlbumInfo, Vec<Track>)> {
    let raw = extract_attr(html, "data-tralbum")
        .ok_or_else(|| anyhow!("données data-tralbum introuvables (page non Bandcamp ou format changé ?)"))?;

    let data: TrAlbum = serde_json::from_str(&raw).context("JSON data-tralbum invalide")?;
    let cur = data.current.unwrap_or_default();
    let album = cur.title.clone().unwrap_or_default();
    let album_artist = data.artist.unwrap_or_default();
    let track_count = data.trackinfo.len();
    let duration_secs: f64 = data.trackinfo.iter().filter_map(|t| t.duration).sum();

    let ld = parse_ld(html);
    let release = [text_of(&cur.release_date), text_of(&data.album_release_date), ld.date.clone()]
        .into_iter()
        .flatten()
        .find_map(|s| parse_release(&s));
    let art_url = meta_content(html, "og:image")
        .or_else(|| ld.image.clone())
        .filter(|u| u.starts_with("https://"))
        .or_else(|| art_id_of(&cur.art_id).or_else(|| art_id_of(&data.art_id)).map(|id| format!("https://f4.bcbits.com/img/a{id}_16.jpg")));
    let page_album_url = data
        .album_url
        .as_deref()
        .filter(|u| u.starts_with('/') || u.starts_with("http"))
        .map(|u| join_location(page_url, u))
        .filter(|u| u.starts_with("https://"));
    let info = AlbumInfo {
        url: page_url.to_string(),
        title: album.clone(),
        artist: album_artist.clone(),
        release,
        tags: ld.tags.into_iter().take(10).collect(),
        about: text_of(&cur.about),
        credits: text_of(&cur.credits),
        art_url,
        page_album_url,
        track_count,
        duration_secs,
    };

    let tracks: Vec<Track> = data
        .trackinfo
        .into_iter()
        .enumerate()
        .filter_map(|(i, t)| {
            // Pas de flux = morceau non écoutable en streaming (achat seul).
            // On prend la meilleure qualité proposée.
            let files = t.file?;
            let quality = ["mp3-v0", "mp3-320", "mp3-128"]
                .iter()
                .find(|k| files.contains_key(**k))
                .map(|k| k.to_string())
                .or_else(|| files.keys().find(|k| k.starts_with("mp3")).cloned())?;
            let url = files.get(&quality)?.clone();
            // Page du morceau (title_link, souvent relatif) rendue absolue.
            let page = t
                .title_link
                .filter(|l| l.starts_with('/') || l.starts_with("http"))
                .map(|l| join_location(page_url, &l))
                .filter(|u| u.starts_with("https://"));
            Some(Track {
                number: t.track_num.unwrap_or(i as u32 + 1),
                title: t.title.unwrap_or_else(|| "(sans titre)".into()),
                artist: t.artist.filter(|a| !a.is_empty()).unwrap_or_else(|| album_artist.clone()),
                album: album.clone(),
                duration_secs: t.duration.unwrap_or(0.0),
                stream_url: url,
                quality,
                url: page,
                art_url: info.art_url.clone(),
                album_url: None, // l'album est déjà affiché en entier
                local_file: None,
            })
        })
        .collect();

    Ok((info, tracks))
}

/// Analyse une page d'album ou de morceau : infos + pistes écoutables.
pub fn parse_album(html: &str, page_url: &str) -> Result<Album> {
    let (info, tracks) = parse_album_parts(html, page_url)?;
    if tracks.is_empty() {
        return Err(anyhow!("aucune piste écoutable trouvée sur cette page"));
    }
    Ok(Album { info, tracks })
}

#[cfg(test)]
mod tests {
    #[test]
    fn retry_wait_429_une_minute_minimum() {
        assert_eq!(retry_wait(429, None, 1), Duration::from_secs(60));
        assert_eq!(retry_wait(429, Some("5"), 3), Duration::from_secs(60));
        assert_eq!(retry_wait(429, Some("120"), 1), Duration::from_secs(120));
        assert_eq!(retry_wait(429, Some("99999"), 1), Duration::from_secs(600));
        // 503 : comportement inchangé
        assert_eq!(retry_wait(503, None, 2), Duration::from_secs(4));
        assert_eq!(retry_wait(503, Some("100"), 1), Duration::from_secs(30));
    }

    use super::*;

    #[test]
    fn pacing_spaces_requests() {
        let t0 = Instant::now();
        let mut p = Pacing::default();
        assert_eq!(p.reserve(t0), None); // première requête : tout de suite
        assert_eq!(p.reserve(t0), Some(MIN_REQ_INTERVAL)); // la suivante attend un intervalle
        assert_eq!(p.reserve(t0 + MIN_REQ_INTERVAL), None); // une fois l'intervalle écoulé, elle part
    }

    #[test]
    fn pacing_cooldown_blocks_and_never_shrinks() {
        let t0 = Instant::now();
        let mut p = Pacing::default();
        assert!(!p.start_cooldown(t0, Duration::from_secs(60))); // première pause : à annoncer
        assert_eq!(p.reserve(t0 + Duration::from_secs(1)), Some(Duration::from_secs(59)));
        // Une pause plus courte, déclarée pendant la première, ne la raccourcit pas et n'est pas ré-annoncée.
        assert!(p.start_cooldown(t0 + Duration::from_secs(1), Duration::from_secs(10)));
        assert_eq!(p.reserve(t0 + Duration::from_secs(2)), Some(Duration::from_secs(58)));
        assert_eq!(p.reserve(t0 + Duration::from_secs(60)), None); // pause terminée
    }

    #[test]
    fn read_capped_enforces_the_limit() {
        let data = vec![7u8; 100];
        assert_eq!(read_capped(std::io::Cursor::new(&data), 100, 0).unwrap().len(), 100); // pile à la limite : accepté
        assert!(read_capped(std::io::Cursor::new(&data), 99, 0).is_err()); // un octet de trop : refusé
        assert!(read_capped(std::io::Cursor::new(Vec::<u8>::new()), 10, 0).unwrap().is_empty());
    }

    fn parse_tracks(html: &str) -> Result<Vec<Track>> {
        parse_album(html, "").map(|a| a.tracks)
    }

    #[test]
    fn entites_decodees_en_une_passe() {
        assert_eq!(decode_entities("sans entite"), "sans entite");
        assert_eq!(decode_entities("&quot;a&quot; &lt;b&gt; &#39;c&#39; &amp; d"), "\"a\" <b> 'c' & d");
        assert_eq!(decode_entities("&amp;quot;"), "&quot;"); // pas de double décodage
        assert_eq!(decode_entities("a & b &inconnu; &"), "a & b &inconnu; &");
        assert_eq!(decode_entities("é&amp;ü"), "é&ü");
    }

    #[test]
    fn parse_fixture() {
        let html = r#"<html><head><script type="text/javascript"
            data-tralbum="{&quot;artist&quot;:&quot;Test Band&quot;,&quot;current&quot;:{&quot;title&quot;:&quot;Mon Album&quot;},
            &quot;trackinfo&quot;:[
              {&quot;title&quot;:&quot;Un&quot;,&quot;track_num&quot;:1,&quot;duration&quot;:61.5,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t.bcbits.com/a&quot;}},
              {&quot;title&quot;:&quot;Deux (achat seul)&quot;,&quot;track_num&quot;:2,&quot;duration&quot;:90.0,&quot;file&quot;:null}
            ]}"></script></head></html>"#;
        let t = parse_tracks(html).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].title, "Un");
        assert_eq!(t[0].artist, "Test Band");
        assert_eq!(t[0].album, "Mon Album");
        assert_eq!(t[0].stream_url, "https://t.bcbits.com/a");
    }

    #[test]
    fn bandcamp_host_check() {
        assert!(is_bandcamp_host("https://noah390.bandcamp.com/album/lacunae"));
        assert!(is_bandcamp_host("https://bandcamp.com/discover"));
        assert!(!is_bandcamp_host("https://music.example.com/album/x"));
        assert!(!is_bandcamp_host("https://evil.com/.bandcamp.com"));
        assert!(!is_bandcamp_host("https://x.bandcamp.com.evil.com/a"));
        assert!(!is_bandcamp_host("https://bandcamp.com@evil.com/a"));
        assert!(!is_bandcamp_host("ftp://x.bandcamp.com/a"));
        // Autorité piégée : l'hôte réel serait evil.com (partie « utilisateur » ou antislash).
        assert!(!is_bandcamp_host("https://x.bandcamp.com:a@evil.com/"));
        assert!(!is_bandcamp_host("https://evil.com:443@x.bandcamp.com/"));
        assert!(!is_bandcamp_host("https://x.bandcamp.com\\@evil.com/"));
        assert!(!is_bandcamp_host("https://x.bandcamp.com:/a"));
        assert!(!is_bandcamp_host("https://x.bandcamp.com:44x/a"));
        assert!(!is_bandcamp_host("https://x bandcamp.com/a"));
        // Cas légitimes.
        assert!(is_bandcamp_host("https://x.bandcamp.com:443/a?b=c@d"));
        assert!(is_bandcamp_host("https://X.Bandcamp.com#frag"));
        assert!(is_bandcamp_host("https://bandcamp.com"));
    }

    #[test]
    fn cookie_only_over_https() {
        assert!(is_cookie_target("https://x.bandcamp.com/album/a"));
        assert!(!is_cookie_target("http://x.bandcamp.com/album/a")); // en clair : jamais
        assert!(!is_cookie_target("https://x.bandcamp.com:a@evil.com/"));
        assert!(!is_cookie_target("https://evil.com/"));
    }

    #[test]
    fn redirect_join() {
        assert_eq!(join_location("https://a.bandcamp.com/album/x", "/album/y"), "https://a.bandcamp.com/album/y");
        assert_eq!(join_location("https://a.bandcamp.com", "z"), "https://a.bandcamp.com/z");
        assert_eq!(join_location("https://a.bandcamp.com/x", "https://b.com/y"), "https://b.com/y");
    }

    #[test]
    fn best_quality_preferred() {
        let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;T&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;u128&quot;,&quot;mp3-v0&quot;:&quot;uv0&quot;}}]}"></script>"#;
        let t = parse_tracks(html).unwrap();
        assert_eq!((t[0].quality.as_str(), t[0].stream_url.as_str()), ("mp3-v0", "uv0"));
    }

    const ALBUM_PAGE: &str = r#"<html><head>
        <meta property="og:image" content="https://f4.bcbits.com/img/a123_10.jpg">
        <script type="application/ld+json">{"@type":"MusicAlbum","datePublished":"08 Mar 2024 00:00:00 GMT",
          "image":"https://f4.bcbits.com/img/a999_5.jpg","keywords":["ambient","drone"," experimental "]}</script>
        <script data-tralbum="{&quot;artist&quot;:&quot;Noah&quot;,&quot;art_id&quot;:456,&quot;album_url&quot;:&quot;/album/lacunae&quot;,
          &quot;current&quot;:{&quot;title&quot;:&quot;Lacunae&quot;,&quot;release_date&quot;:&quot;01 Feb 2023 00:00:00 GMT&quot;,
            &quot;about&quot;:&quot;Un album calme.&quot;,&quot;credits&quot;:null,&quot;art_id&quot;:123},
          &quot;trackinfo&quot;:[
            {&quot;title&quot;:&quot;Un&quot;,&quot;track_num&quot;:1,&quot;duration&quot;:120.0,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t/a&quot;}},
            {&quot;title&quot;:&quot;Deux&quot;,&quot;track_num&quot;:2,&quot;duration&quot;:1000.0,&quot;file&quot;:null}]}"></script></head></html>"#;

    #[test]
    fn album_info_full() {
        let a = parse_album(ALBUM_PAGE, "https://noah390.bandcamp.com/album/lacunae").unwrap();
        let i = &a.info;
        assert_eq!((i.title.as_str(), i.artist.as_str()), ("Lacunae", "Noah"));
        assert_eq!(i.release, Some(Release { day: 1, month: 2, year: 2023 })); // current.release_date prioritaire
        assert_eq!(i.tags, vec!["ambient", "drone", "experimental"]);
        assert_eq!(i.about.as_deref(), Some("Un album calme."));
        assert_eq!(i.credits, None);
        assert_eq!(i.art_url.as_deref(), Some("https://f4.bcbits.com/img/a123_10.jpg")); // og:image prioritaire
        assert_eq!(i.page_album_url.as_deref(), Some("https://noah390.bandcamp.com/album/lacunae")); // rendu absolu
        assert_eq!(i.track_count, 2); // y compris le morceau non écoutable
        assert_eq!(a.tracks.len(), 1);
        assert_eq!(i.meta_line(), "1er février 2023 · 2 pistes · 19 min");
    }

    #[test]
    fn album_info_degrades_gracefully() {
        // Aucune méta, aucun ld+json, champs de types inattendus : la lecture doit rester possible.
        let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;current&quot;:{&quot;title&quot;:&quot;T&quot;,&quot;release_date&quot;:12345,&quot;about&quot;:[1],&quot;art_id&quot;:&quot;77&quot;},
          &quot;trackinfo&quot;:[{&quot;title&quot;:&quot;x&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;u&quot;}}]}"></script>"#;
        let a = parse_album(html, "").unwrap();
        assert_eq!(a.info.release, None);
        assert_eq!(a.info.about, None);
        assert!(a.info.tags.is_empty());
        assert_eq!(a.info.art_url.as_deref(), Some("https://f4.bcbits.com/img/a77_16.jpg")); // repli sur art_id
        assert_eq!(a.info.meta_line(), "1 piste");
    }

    #[test]
    fn release_french_ne_panique_pas_sur_mois_invalide() {
        // Un cache disque édité à la main ne doit jamais faire planter l'UI.
        assert_eq!(Release { day: 1, month: 0, year: 2024 }.french(), "1er ? 2024");
        assert_eq!(Release { day: 5, month: 13, year: 2024 }.french(), "5 ? 2024");
        assert_eq!(Release { day: 8, month: 3, year: 2024 }.french(), "8 mars 2024");
    }

    #[test]
    fn release_parsing() {
        assert_eq!(parse_release("08 Mar 2024 00:00:00 GMT"), Some(Release { day: 8, month: 3, year: 2024 }));
        assert_eq!(parse_release("2021-12-31T00:00:00Z"), Some(Release { day: 31, month: 12, year: 2021 }));
        assert_eq!(parse_release("31 Dec 2021").unwrap().french(), "31 décembre 2021");
        assert_eq!(parse_release("n'importe quoi"), None);
        assert_eq!(parse_release("45 Mar 2024 00:00:00 GMT"), None);
        assert_eq!(parse_release("éé"), None); // pas de panique sur de l'UTF-8
    }

    #[test]
    fn describe_lists_names_only() {
        let d = describe_keys(ALBUM_PAGE);
        assert!(d.contains("release_date") && d.contains("keywords") && d.contains("og:image : oui"));
        assert!(!d.contains("Lacunae") && !d.contains("Noah")); // jamais de valeurs
    }

    #[test]
    fn missing_data_is_an_error() {
        assert!(parse_tracks("<html></html>").is_err());
    }
}
