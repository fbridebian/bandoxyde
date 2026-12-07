//! Couche HTTP de Bandcamp : agents `ureq`, cadence des requêtes, nouvelles tentatives (429/503),
//! garde-fous sur les hôtes (cookie), téléchargement de pages, d'API JSON et de flux audio.

use crate::lock::lock_or_recover;
use anyhow::{anyhow, bail, Context, Result};
use std::io::Read;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";

static AGENT: OnceLock<ureq::Agent> = OnceLock::new();

/// En-têtes de toute requête vers Bandcamp : le `User-Agent` d'un navigateur et, si `identity` est donné, le cookie de session.
/// L'appelant ne donne `identity` que pour une adresse qui passe `is_cookie_target` : le cookie ne part jamais ailleurs.
pub(crate) fn with_session(req: ureq::Request, identity: Option<&str>) -> ureq::Request {
    let req = req.set("User-Agent", USER_AGENT);
    match identity {
        Some(id) => req.set("Cookie", &format!("identity={id}")),
        None => req,
    }
}

/// En-têtes d'un appel de formulaire du site (hors `/api/`), comme le fait le navigateur : `X-Requested-With`, `Origin`, `Referer`.
pub(crate) fn with_site_form(req: ureq::Request) -> ureq::Request {
    req.set("X-Requested-With", "XMLHttpRequest").set("Origin", "https://bandcamp.com").set("Referer", "https://bandcamp.com/")
}

/// Intervalle minimal entre deux requêtes vers bandcamp.com (évite les 429 de rate-limiting).
const MIN_REQ_INTERVAL: Duration = Duration::from_millis(300);

/// Pause entre deux éléments d'un travail de fond long (lecture de pages en arrière-plan, pré-téléchargement, lot de
/// téléchargements). C'est la seule pause « de politesse » de l'appli : la cadence minimale (`MIN_REQ_INTERVAL`) et l'attente
/// après un 429 s'appliquent d'elles-mêmes à chaque requête, mais Bandcamp limite aussi le VOLUME (~100 pages d'affilée avant un
/// 429) : un travail qui en enchaîne des centaines doit donc ralentir. Voir `bulk_pause`.
const BULK_PAUSE: Duration = Duration::from_millis(700);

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
    lock_or_recover(&PACING)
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

/// Pause minimale imposée après un 429 (trop de requêtes) ; plus si le serveur l'exige (`Retry-After`, plafonné à `RETRY_AFTER_MAX_429_SECS`).
const RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);
/// Nombre maximal de nouvelles tentatives après des 429 successifs.
const MAX_429_RETRIES: u32 = 3;
/// Nombre maximal de nouvelles tentatives après des 503 successifs.
const MAX_503_RETRIES: u32 = 6;
/// Plafond (en secondes) du `Retry-After` honoré après un 429.
const RETRY_AFTER_MAX_429_SECS: u64 = 600;
/// Plafond (en secondes) du `Retry-After` honoré après un 503.
const RETRY_AFTER_MAX_503_SECS: u64 = 30;

/// Rappel appelé quand une pause « trop de requêtes » (429) commence : l'interface y affiche un message.
type RateLimitHook = Box<dyn Fn(Duration) + Send + Sync>;
static RATE_LIMIT_HOOK: Mutex<Option<RateLimitHook>> = Mutex::new(None);

/// Enregistre (ou remplace) le rappel de notification des pauses 429 ; sans lui, seul stderr est informé.
pub fn set_rate_limit_hook(f: impl Fn(Duration) + Send + Sync + 'static) {
    *lock_or_recover(&RATE_LIMIT_HOOK) = Some(Box::new(f));
}

/// À appeler entre deux éléments d'un travail de fond qui enchaîne des requêtes vers Bandcamp (voir `BULK_PAUSE`). Les actions
/// de la personne (lire un album, ouvrir une page) ne s'en servent pas : la cadence minimale des requêtes leur suffit.
pub fn bulk_pause() {
    std::thread::sleep(BULK_PAUSE);
}

fn notify_rate_limit(wait: Duration) {
    let hook = lock_or_recover(&RATE_LIMIT_HOOK);
    if let Some(f) = hook.as_ref() {
        f(wait);
    }
}

/// Attente avant une nouvelle tentative : 429 -> au moins `RATE_LIMIT_WAIT` (`Retry-After` s'il est plus long, plafonné) ;
/// 503 -> `Retry-After` (plafonné à `RETRY_AFTER_MAX_503_SECS`) sinon backoff 2^n s.
fn retry_wait(code: u16, retry_after: Option<&str>, attempt: u32) -> Duration {
    let header = retry_after.and_then(|s| s.trim().parse::<u64>().ok());
    if code == 429 {
        return RATE_LIMIT_WAIT.max(Duration::from_secs(header.unwrap_or(0).min(RETRY_AFTER_MAX_429_SECS)));
    }
    header
        .map(|s| Duration::from_secs(s.min(RETRY_AFTER_MAX_503_SECS)))
        .unwrap_or_else(|| Duration::from_secs((1u64 << attempt.min(4)).min(16)))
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
                if attempt > if code == 429 { MAX_429_RETRIES } else { MAX_503_RETRIES } {
                    bail!("trop de requêtes (HTTP {code}), réessaie plus tard");
                }
                crate::diag::report("http", format_args!("{code} reçu, nouvelle tentative dans {wait:?}"));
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

/// Délai global des requêtes de pages et d'API (sans délai, une requête peut bloquer indéfiniment).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Flux audio : délai de connexion.
const STREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Flux audio : délai d'inactivité par lecture ou écriture.
const STREAM_IO_TIMEOUT: Duration = Duration::from_secs(30);

static AGENT_NOREDIR: OnceLock<ureq::Agent> = OnceLock::new();
static AGENT_STREAM: OnceLock<ureq::Agent> = OnceLock::new();

/// Agent HTTP partagé pour les pages et l'API : pool de connexions réutilisées + délai global `REQUEST_TIMEOUT`.
pub fn agent() -> &'static ureq::Agent {
    AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout(REQUEST_TIMEOUT).build())
}

/// Agent sans redirection : elles sont suivies à la main pour garder le contrôle du cookie.
pub(crate) fn agent_noredir() -> &'static ureq::Agent {
    AGENT_NOREDIR.get_or_init(|| ureq::AgentBuilder::new().redirects(0).timeout(REQUEST_TIMEOUT).build())
}

/// Agent pour les flux audio (gros transferts) : PAS de plafond global (un morceau
/// long doit pouvoir dépasser quelques minutes), mais timeouts de connexion et
/// d'inactivité par lecture — un flux bloqué échoue vite (`STREAM_CONNECT_TIMEOUT`, `STREAM_IO_TIMEOUT`) au lieu de planter.
/// (`timeout()` d'ureq serait une deadline globale incluant la lecture du corps.)
fn agent_stream() -> &'static ureq::Agent {
    AGENT_STREAM.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(STREAM_CONNECT_TIMEOUT)
            .timeout_read(STREAM_IO_TIMEOUT)
            .timeout_write(STREAM_IO_TIMEOUT)
            .build()
    })
}

/// Vrai si `url` est une adresse `https://` (minuscules, comme Bandcamp les écrit) : seule forme acceptée pour ce que les pages distantes
/// fournissent (flux audio, pochettes, liens à ouvrir). Une page d'artiste peut y mettre `http://`, une adresse du réseau local ou un
/// schéma inattendu : on les écarte à l'analyse, et `download` les refuse en dernier recours. C'est le seul test « https seulement » du
/// projet : on l'appelle partout (voir `CLAUDE.md`) plutôt que d'écrire `starts_with("https://")`.
pub fn is_https(url: &str) -> bool {
    url.starts_with("https://")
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
    is_https(url) && is_bandcamp_host(url)
}

/// Origine d'une URL (`schéma://hôte/`) — ex. page racine du domaine d'un artiste.
pub fn origin_of(url: &str) -> String {
    join_location(url, "/")
}

/// Résout `loc` (en-tête `Location`) par rapport à `current` : une adresse absolue est gardée telle quelle,
/// sinon elle est relative à l'hôte courant.
pub(crate) fn join_location(current: &str, loc: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    let scheme_end = current.find("://").map(|i| i + 3).unwrap_or(0);
    if let Some(rest) = loc.strip_prefix("//") {
        // Relative au protocole : `//hote/chemin` garde le schéma de la page courante.
        return format!("{}//{rest}", &current[..scheme_end.saturating_sub(2)]);
    }
    // Ni la requête ni le fragment de la page courante ne comptent pour résoudre un chemin relatif.
    let current = current.split(['?', '#']).next().unwrap_or(current);
    let host_end = current[scheme_end..].find('/').map(|i| i + scheme_end).unwrap_or(current.len());
    let (base, path) = current.split_at(host_end);
    if loc.starts_with('/') {
        return format!("{base}{loc}");
    }
    // Chemin relatif : on part du « dossier » de la page courante (jusqu'à son dernier « / »). Les segments `..` ne sont pas résolus.
    let dir = path.rfind('/').map_or("/", |i| &path[..=i]);
    format!("{base}{dir}{loc}")
}

/// Adresse en `https://` du lien `link` d'une page (`page_url`), rendue absolue si elle est relative : `None` si `link` n'est ni un chemin
/// absolu (`/…`) ni une adresse `http…`, ou si le résultat n'est pas en `https://`. Pour les liens que la page donne à l'appli (page d'un
/// morceau, album d'origine) : ce qui n'est pas du https est écarté.
pub(crate) fn absolute_https(page_url: &str, link: &str) -> Option<String> {
    (link.starts_with('/') || link.starts_with("http")).then(|| join_location(page_url, link)).filter(|u| is_https(u))
}

/// Nombre maximal de redirections suivies à la main par une requête (`fetch_page`, `Account::request_as`) : au-delà, « trop de redirections ».
pub(crate) const MAX_REDIRECTS: usize = 5;

/// Télécharge une page HTML. Le cookie `identity` n'est joint que pour les domaines bandcamp.com (`is_cookie_target`) ;
/// les redirections sont suivies à la main (`MAX_REDIRECTS` au plus).
pub fn fetch_page(url: &str, identity: Option<&str>) -> Result<String> {
    let agent = agent_noredir();
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        // La requête est reconstruite à chaque essai (retry 429) : `call()` la consomme.
        let resp = call_with_retry(|| with_session(agent.get(&current), identity.filter(|_| is_cookie_target(&current))).call(), true)?;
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
    let resp = call_with_retry(|| with_session(agent().get(url), None).set("Accept", "application/json").call(), true)?;
    Ok(resp.into_string()?)
}

/// POST JSON vers une API bandcamp.com (sans cookie ; ex. recherche globale).
pub fn post_json(url: &str, body: &str) -> Result<String> {
    let resp = call_with_retry(
        || {
            with_session(agent().post(url), None)
                .set("Accept", "application/json")
                .set("Content-Type", "application/json")
                .send_string(body)
        },
        true,
    )?;
    Ok(resp.into_string()?)
}

/// Taille maximale acceptée pour un flux ou une pochette téléchargés en mémoire (garde-fou : un serveur défaillant
/// ne doit pas pouvoir remplir la RAM). Large : ≈ 4 h de mp3 en 128 kb/s. Aussi le plafond de lecture d'une piste locale
/// (`player/prefetch.rs`) : un mp3 téléchargé doit rester lisible.
pub(crate) const MAX_DOWNLOAD_BYTES: u64 = 256 << 20;
/// Plafond (en octets) de la réservation du tampon d'après la taille annoncée : évite les réallocations successives sans se fier
/// aveuglément à un `Content-Length` démesuré.
const PREALLOC_MAX_BYTES: u64 = 64 << 20;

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
    download_capped(url, MAX_DOWNLOAD_BYTES)
}

/// Comme `download`, avec un plafond `max` (en octets) choisi par l'appelant : une ressource petite par nature (une pochette) ne doit pas
/// pouvoir occuper la mémoire jusqu'à la taille permise pour un flux audio.
pub(crate) fn download_capped(url: &str, max: u64) -> Result<Vec<u8>> {
    if !is_https(url) {
        bail!("adresse non sécurisée refusée (https attendu)");
    }
    let resp =
        call_with_retry(|| with_session(agent_stream().get(url), None).call(), false).with_context(|| "téléchargement du flux échoué")?;
    // Taille annoncée : sert à réserver le tampon (borné par `PREALLOC_MAX_BYTES`).
    let declared = resp.header("Content-Length").and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|n| n > max) {
        bail!("fichier distant trop volumineux (plus de {} Mo) : téléchargement abandonné", max >> 20);
    }
    let hint = declared.unwrap_or(0).min(PREALLOC_MAX_BYTES) as usize;
    read_capped(resp.into_reader(), max, hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn en_tetes_de_session_avec_cookie_seulement_s_il_est_fourni() {
        let with = with_session(ureq::get("https://bandcamp.com/"), Some("abc"));
        assert_eq!(with.header("User-Agent"), Some(USER_AGENT));
        assert_eq!(with.header("Cookie"), Some("identity=abc"));
        let without = with_session(ureq::get("https://bandcamp.com/"), None);
        assert_eq!(without.header("User-Agent"), Some(USER_AGENT));
        assert_eq!(without.header("Cookie"), None);
    }

    #[test]
    fn seules_les_adresses_https_passent() {
        assert!(is_https("https://t4.bcbits.com/stream/abc"));
        for bad in ["http://t4.bcbits.com/a", "file:///etc/passwd", "ftp://x/a", "//x/a", "/a", "uv0", "", "HTTPS://x/a", " https://x/a"] {
            assert!(!is_https(bad), "{bad:?} doit être refusée");
        }
        // `download` refuse sans toucher au réseau.
        let e = download("http://192.168.0.1/flux.mp3").unwrap_err();
        assert!(format!("{e:#}").contains("https attendu"), "{e:#}");
        let e = download_capped("http://192.168.0.1/pochette.jpg", 1024).unwrap_err();
        assert!(format!("{e:#}").contains("https attendu"), "{e:#}");
    }

    #[test]
    fn en_tetes_de_formulaire_comme_le_navigateur() {
        let req = with_site_form(ureq::post("https://bandcamp.com/x"));
        assert_eq!(req.header("X-Requested-With"), Some("XMLHttpRequest"));
        assert_eq!(req.header("Origin"), Some("https://bandcamp.com"));
        assert_eq!(req.header("Referer"), Some("https://bandcamp.com/"));
    }

    #[test]
    fn attente_429_au_moins_la_pause_de_limitation() {
        let cap = Duration::from_secs(RETRY_AFTER_MAX_429_SECS);
        assert_eq!(retry_wait(429, None, 1), RATE_LIMIT_WAIT);
        // Un Retry-After plus court n'abrège pas la pause ; un Retry-After démesuré est plafonné.
        assert_eq!(retry_wait(429, Some("5"), 3), RATE_LIMIT_WAIT);
        assert_eq!(retry_wait(429, Some("99999"), 1), RATE_LIMIT_WAIT.max(cap));
        // 503 : comportement inchangé
        assert_eq!(retry_wait(503, None, 2), Duration::from_secs(4));
        assert_eq!(retry_wait(503, Some("100000"), 1), Duration::from_secs(RETRY_AFTER_MAX_503_SECS));
    }

    #[test]
    fn cadence_espace_les_requetes() {
        let t0 = Instant::now();
        let mut p = Pacing::default();
        assert_eq!(p.reserve(t0), None); // première requête : tout de suite
        assert_eq!(p.reserve(t0), Some(MIN_REQ_INTERVAL)); // la suivante attend un intervalle
        assert_eq!(p.reserve(t0 + MIN_REQ_INTERVAL), None); // une fois l'intervalle écoulé, elle part
    }

    #[test]
    fn cadence_pause_bloque_et_ne_raccourcit_jamais() {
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
    fn lecture_plafonnee_respecte_la_limite() {
        let data = vec![7u8; 100];
        assert_eq!(read_capped(std::io::Cursor::new(&data), 100, 0).unwrap().len(), 100); // pile à la limite : accepté
        assert!(read_capped(std::io::Cursor::new(&data), 99, 0).is_err()); // un octet de trop : refusé
        assert!(read_capped(std::io::Cursor::new(Vec::<u8>::new()), 10, 0).unwrap().is_empty());
    }

    #[test]
    fn verification_de_l_hote_bandcamp() {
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
    fn cookie_seulement_en_https() {
        assert!(is_cookie_target("https://x.bandcamp.com/album/a"));
        assert!(!is_cookie_target("http://x.bandcamp.com/album/a")); // en clair : jamais
        assert!(!is_cookie_target("https://x.bandcamp.com:a@evil.com/"));
        assert!(!is_cookie_target("https://evil.com/"));
    }

    #[test]
    fn jonction_de_redirection() {
        assert_eq!(join_location("https://a.bandcamp.com/album/x", "/album/y"), "https://a.bandcamp.com/album/y");
        assert_eq!(join_location("https://a.bandcamp.com", "z"), "https://a.bandcamp.com/z");
        assert_eq!(join_location("https://a.bandcamp.com/x", "https://b.com/y"), "https://b.com/y");
    }

    #[test]
    fn jonction_de_redirection_chemins_relatifs_et_sans_protocole() {
        // Chemin relatif : on part du dossier de la page courante.
        assert_eq!(join_location("https://a.bandcamp.com/album/x", "y"), "https://a.bandcamp.com/album/y");
        assert_eq!(join_location("https://a.bandcamp.com/album/", "y"), "https://a.bandcamp.com/album/y");
        // Requête et fragment de la page courante ne comptent pas (même s'ils contiennent un « / »).
        assert_eq!(join_location("https://a.bandcamp.com/album/x?q=a/b#f/g", "y"), "https://a.bandcamp.com/album/y");
        assert_eq!(join_location("https://a.bandcamp.com?q=a/b", "/z"), "https://a.bandcamp.com/z");
        // Relatif au protocole : garde le schéma de la page courante.
        assert_eq!(join_location("https://a.bandcamp.com/x", "//f.bcbits.com/i.jpg"), "https://f.bcbits.com/i.jpg");
        assert_eq!(join_location("http://a.bandcamp.com/x", "//f.bcbits.com/i.jpg"), "http://f.bcbits.com/i.jpg");
    }

    #[test]
    fn absolu_https_ne_garde_que_les_liens_de_page_https() {
        let page = "https://a.bandcamp.com/track/t";
        assert_eq!(absolute_https(page, "/album/x").as_deref(), Some("https://a.bandcamp.com/album/x"));
        assert_eq!(absolute_https(page, "https://b.com/y").as_deref(), Some("https://b.com/y"));
        assert_eq!(absolute_https(page, "http://b.com/y"), None);
        assert_eq!(absolute_https(page, "album/x"), None); // ni chemin absolu ni adresse
        assert_eq!(absolute_https("http://a.bandcamp.com/track/t", "/album/x"), None);
    }
}
