//! Bandcamp HTTP layer: `ureq` agents, request pacing, retries (429/503),
//! host guards (cookie), download of pages, JSON APIs and audio streams.

use crate::lock::lock_or_recover;
use anyhow::{anyhow, bail, Context, Result};
use std::io::Read;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";

static AGENT: OnceLock<ureq::Agent> = OnceLock::new();

/// Headers of every request to Bandcamp: a browser `User-Agent` and, if `identity` is given, the session cookie.
/// The caller only gives `identity` for an address that passes `is_cookie_target`: the cookie never goes anywhere else.
pub(crate) fn with_session(req: ureq::Request, identity: Option<&str>) -> ureq::Request {
    let req = req.set("User-Agent", USER_AGENT);
    match identity {
        Some(id) => req.set("Cookie", &format!("identity={id}")),
        None => req,
    }
}

/// Headers of a call to the site's forms (outside `/api/`), as the browser does: `X-Requested-With`, `Origin`, `Referer`.
pub(crate) fn with_site_form(req: ureq::Request) -> ureq::Request {
    req.set("X-Requested-With", "XMLHttpRequest").set("Origin", "https://bandcamp.com").set("Referer", "https://bandcamp.com/")
}

/// Minimum interval between two requests to bandcamp.com (avoids rate-limiting 429s).
const MIN_REQ_INTERVAL: Duration = Duration::from_millis(300);

/// Pause between two items of a long background job (reading pages in the background, pre-download, download
/// batch). It is the app's only “politeness” pause: the minimum pacing (`MIN_REQ_INTERVAL`) and the wait
/// after a 429 apply by themselves to every request, but Bandcamp also limits VOLUME (~100 pages in a row before a
/// 429): a job that chains hundreds of them must therefore slow down. See `bulk_pause`.
const BULK_PAUSE: Duration = Duration::from_millis(700);

/// Pacing of requests to bandcamp.com, shared by all threads.
#[derive(Default)]
struct Pacing {
    /// First instant at which the next request may leave (slot following the last reserved one).
    next_free: Option<Instant>,
    /// After a 429/503, all requests are suspended until this instant:
    /// Bandcamp also limits volume (≈100 HTML pages before a 429), this pause lets the
    /// counter refill instead of chaining failures.
    cooldown_until: Option<Instant>,
}

impl Pacing {
    /// `None`: the request may leave now (its slot is reserved); `Some(d)`: wait `d`,
    /// then ask again (a 429 pause may have been declared in the meantime).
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

    /// Declares a pause of `wait` (never shortened if a longer pause is already running).
    /// Returns true if a pause was already running (so it has already been announced).
    fn start_cooldown(&mut self, now: Instant, wait: Duration) -> bool {
        let already = self.cooldown_until.is_some_and(|u| u > now);
        let until = now + wait;
        self.cooldown_until = Some(self.cooldown_until.map_or(until, |u| u.max(until)));
        already
    }
}

static PACING: Mutex<Pacing> = Mutex::new(Pacing { next_free: None, cooldown_until: None });

fn pacing() -> MutexGuard<'static, Pacing> {
    // A thread that panicked must not disable rate limiting.
    lock_or_recover(&PACING)
}

/// Waits if the last request is too recent, or if a recent 429 imposes a pause.
/// The lock is held only while computing the wait: threads sleep without blocking it,
/// so a thread that receives a 429 can declare its pause immediately.
fn throttle() {
    loop {
        // Separate statement: the lock is released at the end of the line, before the `sleep`
        // (in a `while let`, it would stay held for the whole loop body).
        let wait = pacing().reserve(Instant::now());
        match wait {
            Some(w) => std::thread::sleep(w),
            None => return,
        }
    }
}

/// Minimum pause imposed after a 429 (too many requests); more if the server demands it (`Retry-After`, capped at `RETRY_AFTER_MAX_429_SECS`).
const RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);
/// Maximum number of retries after successive 429s.
const MAX_429_RETRIES: u32 = 3;
/// Maximum number of retries after successive 503s.
const MAX_503_RETRIES: u32 = 6;
/// Cap (in seconds) of the `Retry-After` honored after a 429.
const RETRY_AFTER_MAX_429_SECS: u64 = 600;
/// Cap (in seconds) of the `Retry-After` honored after a 503.
const RETRY_AFTER_MAX_503_SECS: u64 = 30;

/// Callback invoked when a “too many requests” (429) pause starts: the interface shows a message there.
type RateLimitHook = Box<dyn Fn(Duration) + Send + Sync>;
static RATE_LIMIT_HOOK: Mutex<Option<RateLimitHook>> = Mutex::new(None);

/// Registers (or replaces) the 429-pause notification callback; without it, only stderr is informed.
pub fn set_rate_limit_hook(f: impl Fn(Duration) + Send + Sync + 'static) {
    *lock_or_recover(&RATE_LIMIT_HOOK) = Some(Box::new(f));
}

/// To call between two items of a background job that chains requests to Bandcamp (see `BULK_PAUSE`). The person's actions
/// (playing an album, opening a page) do not use it: the minimum request pacing is enough for them.
pub fn bulk_pause() {
    std::thread::sleep(BULK_PAUSE);
}

fn notify_rate_limit(wait: Duration) {
    let hook = lock_or_recover(&RATE_LIMIT_HOOK);
    if let Some(f) = hook.as_ref() {
        f(wait);
    }
}

/// Wait before a retry: 429 -> at least `RATE_LIMIT_WAIT` (`Retry-After` if longer, capped);
/// 503 -> `Retry-After` (capped at `RETRY_AFTER_MAX_503_SECS`) otherwise 2^n s backoff.
fn retry_wait(code: u16, retry_after: Option<&str>, attempt: u32) -> Duration {
    let header = retry_after.and_then(|s| s.trim().parse::<u64>().ok());
    if code == 429 {
        return RATE_LIMIT_WAIT.max(Duration::from_secs(header.unwrap_or(0).min(RETRY_AFTER_MAX_429_SECS)));
    }
    header
        .map(|s| Duration::from_secs(s.min(RETRY_AFTER_MAX_503_SECS)))
        .unwrap_or_else(|| Duration::from_secs((1u64 << attempt.min(4)).min(16)))
}

/// Runs `f` (which rebuilds the request on each attempt) with retry on 429/503.
/// `throttle_first` = space out the requests (bandcamp.com; not the stream CDNs).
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
                // A pause already running (another thread) has already been announced: one message per pause.
                let mut already_announced = false;
                if throttle_first {
                    already_announced = pacing().start_cooldown(Instant::now(), wait);
                }
                if code == 429 && !already_announced {
                    notify_rate_limit(wait);
                }
                drop(resp);
                if attempt > if code == 429 { MAX_429_RETRIES } else { MAX_503_RETRIES } {
                    bail!("too many requests (HTTP {code}), try again later");
                }
                crate::diag::report("http", format_args!("{code} received, retrying in {wait:?}"));
                std::thread::sleep(wait);
            }
            Err(ureq::Error::Status(code, resp)) => {
                // Non-retried HTTP error (400, 403…): include an excerpt of the body
                // (often a Bandcamp JSON error) for diagnostics.
                let mut r = resp.into_reader();
                let mut buf = Vec::new();
                let _ = r.by_ref().take(300).read_to_end(&mut buf);
                let snippet: String = String::from_utf8_lossy(&buf).trim().chars().take(300).collect();
                let msg = if snippet.is_empty() { format!("HTTP {code}") } else { format!("HTTP {code}: {snippet}") };
                return Err(anyhow!(msg)).context("request failed");
            }
            Err(e) => return Err(anyhow::Error::from(e)).context("request failed"),
        }
    }
}

/// Global timeout of page and API requests (without a timeout, a request may block forever).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Audio stream: connection timeout.
const STREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Audio stream: inactivity timeout per read or write.
const STREAM_IO_TIMEOUT: Duration = Duration::from_secs(30);

static AGENT_NOREDIR: OnceLock<ureq::Agent> = OnceLock::new();
static AGENT_STREAM: OnceLock<ureq::Agent> = OnceLock::new();

/// Shared HTTP agent for pages and the API: pool of reused connections + global `REQUEST_TIMEOUT` deadline.
pub fn agent() -> &'static ureq::Agent {
    AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout(REQUEST_TIMEOUT).build())
}

/// Agent without redirects: they are followed by hand to keep control of the cookie.
pub(crate) fn agent_noredir() -> &'static ureq::Agent {
    AGENT_NOREDIR.get_or_init(|| ureq::AgentBuilder::new().redirects(0).timeout(REQUEST_TIMEOUT).build())
}

/// Agent for audio streams (large transfers): NO global cap (a long
/// track must be allowed to exceed a few minutes), but connection and
/// per-read inactivity timeouts — a stuck stream fails fast (`STREAM_CONNECT_TIMEOUT`, `STREAM_IO_TIMEOUT`) instead of hanging.
/// (ureq's `timeout()` would be a global deadline including reading the body.)
fn agent_stream() -> &'static ureq::Agent {
    AGENT_STREAM.get_or_init(|| {
        ureq::AgentBuilder::new()
            .redirects(0) // followed by hand in `get_stream`, which tests every address
            .timeout_connect(STREAM_CONNECT_TIMEOUT)
            .timeout_read(STREAM_IO_TIMEOUT)
            .timeout_write(STREAM_IO_TIMEOUT)
            .build()
    })
}

/// True if `url` is an `https://` address (lowercase, as Bandcamp writes them): the only form accepted for what remote pages
/// provide (audio streams, covers, links to open). An artist page may put `http://`, a local-network address or an
/// unexpected scheme there: they are dropped at parsing, and `download` refuses them as a last resort. It is the project's only “https only” test:
/// it is called everywhere (see `CLAUDE.md`) rather than writing `starts_with("https://")`.
pub fn is_https(url: &str) -> bool {
    url.starts_with("https://")
}

/// True if the URL points to bandcamp.com or one of its subdomains.
/// Guard: the session cookie must never go anywhere else. The check is strict (when in doubt: false):
/// the authority must be `host` or `host:port` with safe characters, so neither `user:pwd@host` (where
/// `https://x.bandcamp.com:a@evil.com/` would actually designate evil.com), nor a backslash (treated as `/` by the `url` crate).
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

/// True if the session cookie may be sent to this URL: bandcamp.com (or a subdomain) **over https**.
/// Never in clear: the cookie gives access to the account.
pub(crate) fn is_cookie_target(url: &str) -> bool {
    is_https(url) && is_bandcamp_host(url)
}

/// Origin of a URL (`scheme://host/`) — e.g. root page of an artist's domain.
pub fn origin_of(url: &str) -> String {
    join_location(url, "/")
}

/// Resolves `loc` (`Location` header) against `current`: an absolute address is kept as is,
/// otherwise it is relative to the current host.
pub(crate) fn join_location(current: &str, loc: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    let scheme_end = current.find("://").map(|i| i + 3).unwrap_or(0);
    if let Some(rest) = loc.strip_prefix("//") {
        // Protocol-relative: `//host/path` keeps the current page's scheme.
        return format!("{}//{rest}", &current[..scheme_end.saturating_sub(2)]);
    }
    // Neither the query nor the fragment of the current page count when resolving a relative path.
    let current = current.split(['?', '#']).next().unwrap_or(current);
    let host_end = current[scheme_end..].find('/').map(|i| i + scheme_end).unwrap_or(current.len());
    let (base, path) = current.split_at(host_end);
    if loc.starts_with('/') {
        return format!("{base}{loc}");
    }
    // Relative path: start from the “folder” of the current page (up to its last “/”). `..` segments are not resolved.
    let dir = path.rfind('/').map_or("/", |i| &path[..=i]);
    format!("{base}{dir}{loc}")
}

/// `https://` address of the link `link` of a page (`page_url`), made absolute if relative: `None` if `link` is neither an absolute
/// path (`/…`) nor an `http…` address, or if the result is not `https://`. For the links the page gives the app (track
/// page, original album): whatever is not https is dropped.
pub(crate) fn absolute_https(page_url: &str, link: &str) -> Option<String> {
    (link.starts_with('/') || link.starts_with("http")).then(|| join_location(page_url, link)).filter(|u| is_https(u))
}

/// Maximum number of redirects followed by hand by a request (`fetch_page`, `Account::request_as`): beyond that, “too many redirects”.
pub(crate) const MAX_REDIRECTS: usize = 5;

/// Downloads an HTML page. The `identity` cookie is only attached for bandcamp.com domains (`is_cookie_target`);
/// redirects are followed by hand (`MAX_REDIRECTS` at most).
pub fn fetch_page(url: &str, identity: Option<&str>) -> Result<String> {
    let agent = agent_noredir();
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        // The request is rebuilt on each attempt (429 retry): `call()` consumes it.
        let resp = call_with_retry(|| with_session(agent.get(&current), identity.filter(|_| is_cookie_target(&current))).call(), true)?;
        if let Some(next) = redirect_target(&current, resp.status(), resp.header("Location"))? {
            current = next;
            continue;
        }
        return Ok(resp.into_string()?);
    }
    bail!("too many redirects")
}

/// JSON GET to a bandcamp.com API (no cookie; e.g. discover). Pool + timeout of the shared agent.
pub fn get_json(url: &str) -> Result<String> {
    let resp = call_with_retry(|| with_session(agent().get(url), None).set("Accept", "application/json").call(), true)?;
    Ok(resp.into_string()?)
}

/// JSON POST to a bandcamp.com API (no cookie; e.g. global search).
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

/// Maximum size accepted for a stream or cover downloaded into memory (guard: a faulty server
/// must not be able to fill the RAM). Large: ≈ 4 h of mp3 at 128 kb/s. Also the cap for reading a local track
/// (`player/prefetch.rs`): a downloaded mp3 must stay playable.
pub(crate) const MAX_DOWNLOAD_BYTES: u64 = 256 << 20;
/// Cap (in bytes) of the buffer reservation based on the announced size: avoids successive reallocations without trusting
/// a huge `Content-Length` blindly.
const PREALLOC_MAX_BYTES: u64 = 64 << 20;

/// Reads `r` entirely, refusing more than `max` bytes.
fn read_capped(r: impl Read, max: u64, capacity_hint: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(capacity_hint);
    // `max + 1`: reading one extra byte is enough to know the limit is exceeded.
    r.take(max.saturating_add(1)).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        bail!("remote file too large (over {} MB): download abandoned", max >> 20);
    }
    Ok(buf)
}

/// Downloads an audio stream into memory (mp3 128k: a few MB), within the limit of `MAX_DOWNLOAD_BYTES`.
pub fn download(url: &str) -> Result<Vec<u8>> {
    download_capped(url, MAX_DOWNLOAD_BYTES)
}

/// Where a request for `current` leads after the answer `status`: `None` if it is not a redirect, otherwise the address of its
/// `Location` (resolved against `current`). The caller decides what to accept: it tests the address before following it.
pub(crate) fn redirect_target(current: &str, status: u16, location: Option<&str>) -> Result<Option<String>> {
    if !(300..400).contains(&status) {
        return Ok(None);
    }
    let loc = location.context("redirect without a destination")?;
    Ok(Some(join_location(current, loc)))
}

/// GET of an audio stream or a cover, without cookie. Redirects are followed by hand (`MAX_REDIRECTS` at most, the agent follows
/// none) and every address, the first one included, must be https: an answer that sends us to `http://` is refused.
fn get_stream(url: &str) -> Result<ureq::Response> {
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        if !is_https(&current) {
            bail!("insecure address refused (https expected)");
        }
        let resp =
            call_with_retry(|| with_session(agent_stream().get(&current), None).call(), false).with_context(|| "stream download failed")?;
        if let Some(next) = redirect_target(&current, resp.status(), resp.header("Location"))? {
            current = next;
            continue;
        }
        return Ok(resp);
    }
    bail!("too many redirects")
}

/// Like `download`, with a cap `max` (in bytes) chosen by the caller: an inherently small resource (a cover) must not
/// be able to take memory up to the size allowed for an audio stream.
pub(crate) fn download_capped(url: &str, max: u64) -> Result<Vec<u8>> {
    let resp = get_stream(url)?;
    // Announced size: used to reserve the buffer (bounded by `PREALLOC_MAX_BYTES`).
    let declared = resp.header("Content-Length").and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|n| n > max) {
        bail!("remote file too large (over {} MB): download abandoned", max >> 20);
    }
    let hint = declared.unwrap_or(0).min(PREALLOC_MAX_BYTES) as usize;
    read_capped(resp.into_reader(), max, hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_headers_with_cookie_only_if_provided() {
        let with = with_session(ureq::get("https://bandcamp.com/"), Some("abc"));
        assert_eq!(with.header("User-Agent"), Some(USER_AGENT));
        assert_eq!(with.header("Cookie"), Some("identity=abc"));
        let without = with_session(ureq::get("https://bandcamp.com/"), None);
        assert_eq!(without.header("User-Agent"), Some(USER_AGENT));
        assert_eq!(without.header("Cookie"), None);
    }

    #[test]
    fn only_https_addresses_pass() {
        assert!(is_https("https://t4.bcbits.com/stream/abc"));
        for bad in ["http://t4.bcbits.com/a", "file:///etc/passwd", "ftp://x/a", "//x/a", "/a", "uv0", "", "HTTPS://x/a", " https://x/a"] {
            assert!(!is_https(bad), "{bad:?} must be refused");
        }
        // `download` refuses without touching the network.
        let e = download("http://192.168.0.1/stream.mp3").unwrap_err();
        assert!(format!("{e:#}").contains("https expected"), "{e:#}");
        let e = download_capped("http://192.168.0.1/cover.jpg", 1024).unwrap_err();
        assert!(format!("{e:#}").contains("https expected"), "{e:#}");
    }

    #[test]
    fn form_headers_like_the_browser() {
        let req = with_site_form(ureq::post("https://bandcamp.com/x"));
        assert_eq!(req.header("X-Requested-With"), Some("XMLHttpRequest"));
        assert_eq!(req.header("Origin"), Some("https://bandcamp.com"));
        assert_eq!(req.header("Referer"), Some("https://bandcamp.com/"));
    }

    #[test]
    fn wait_429_at_least_the_rate_limit_pause() {
        let cap = Duration::from_secs(RETRY_AFTER_MAX_429_SECS);
        assert_eq!(retry_wait(429, None, 1), RATE_LIMIT_WAIT);
        // A shorter Retry-After does not cut the pause short; an oversized Retry-After is capped.
        assert_eq!(retry_wait(429, Some("5"), 3), RATE_LIMIT_WAIT);
        assert_eq!(retry_wait(429, Some("99999"), 1), RATE_LIMIT_WAIT.max(cap));
        // 503: behavior unchanged
        assert_eq!(retry_wait(503, None, 2), Duration::from_secs(4));
        assert_eq!(retry_wait(503, Some("100000"), 1), Duration::from_secs(RETRY_AFTER_MAX_503_SECS));
    }

    #[test]
    fn pacing_spaces_out_requests() {
        let t0 = Instant::now();
        let mut p = Pacing::default();
        assert_eq!(p.reserve(t0), None); // first request: right away
        assert_eq!(p.reserve(t0), Some(MIN_REQ_INTERVAL)); // the next one waits one interval
        assert_eq!(p.reserve(t0 + MIN_REQ_INTERVAL), None); // once the interval has elapsed, it leaves
    }

    #[test]
    fn pacing_pause_blocks_and_never_shortens() {
        let t0 = Instant::now();
        let mut p = Pacing::default();
        assert!(!p.start_cooldown(t0, Duration::from_secs(60))); // first pause: to be announced
        assert_eq!(p.reserve(t0 + Duration::from_secs(1)), Some(Duration::from_secs(59)));
        // A shorter pause, declared during the first, does not shorten it and is not announced again.
        assert!(p.start_cooldown(t0 + Duration::from_secs(1), Duration::from_secs(10)));
        assert_eq!(p.reserve(t0 + Duration::from_secs(2)), Some(Duration::from_secs(58)));
        assert_eq!(p.reserve(t0 + Duration::from_secs(60)), None); // pause over
    }

    #[test]
    fn capped_read_respects_the_limit() {
        let data = vec![7u8; 100];
        assert_eq!(read_capped(std::io::Cursor::new(&data), 100, 0).unwrap().len(), 100); // exactly at the limit: accepted
        assert!(read_capped(std::io::Cursor::new(&data), 99, 0).is_err()); // one byte too many: refused
        assert!(read_capped(std::io::Cursor::new(Vec::<u8>::new()), 10, 0).unwrap().is_empty());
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
        // Trapped authority: the real host would be evil.com (“user” part or backslash).
        assert!(!is_bandcamp_host("https://x.bandcamp.com:a@evil.com/"));
        assert!(!is_bandcamp_host("https://evil.com:443@x.bandcamp.com/"));
        assert!(!is_bandcamp_host("https://x.bandcamp.com\\@evil.com/"));
        assert!(!is_bandcamp_host("https://x.bandcamp.com:/a"));
        assert!(!is_bandcamp_host("https://x.bandcamp.com:44x/a"));
        assert!(!is_bandcamp_host("https://x bandcamp.com/a"));
        // Legitimate cases.
        assert!(is_bandcamp_host("https://x.bandcamp.com:443/a?b=c@d"));
        assert!(is_bandcamp_host("https://X.Bandcamp.com#frag"));
        assert!(is_bandcamp_host("https://bandcamp.com"));
    }

    #[test]
    fn cookie_only_over_https() {
        assert!(is_cookie_target("https://x.bandcamp.com/album/a"));
        assert!(!is_cookie_target("http://x.bandcamp.com/album/a")); // in clear: never
        assert!(!is_cookie_target("https://x.bandcamp.com:a@evil.com/"));
        assert!(!is_cookie_target("https://evil.com/"));
    }

    #[test]
    fn redirect_target_only_follows_redirects() {
        let page = "https://a.bandcamp.com/album/x";
        assert_eq!(redirect_target(page, 200, None).unwrap(), None);
        assert_eq!(redirect_target(page, 200, Some("/ignored")).unwrap(), None); // not a redirect: no address looked at
        assert_eq!(redirect_target(page, 302, Some("/y")).unwrap().as_deref(), Some("https://a.bandcamp.com/y"));
        assert_eq!(redirect_target(page, 307, Some("https://f4.bcbits.com/z")).unwrap().as_deref(), Some("https://f4.bcbits.com/z"));
        assert!(redirect_target(page, 302, None).is_err());
        // An address that is not https is given back as it is: it is `get_stream` that refuses it, at the top of its loop.
        let next = redirect_target(page, 301, Some("http://evil.example/z")).unwrap().unwrap();
        assert!(!is_https(&next));
    }

    #[test]
    fn redirect_joining() {
        assert_eq!(join_location("https://a.bandcamp.com/album/x", "/album/y"), "https://a.bandcamp.com/album/y");
        assert_eq!(join_location("https://a.bandcamp.com", "z"), "https://a.bandcamp.com/z");
        assert_eq!(join_location("https://a.bandcamp.com/x", "https://b.com/y"), "https://b.com/y");
    }

    #[test]
    fn redirect_joining_relative_paths_and_protocol_relative() {
        // Relative path: start from the current page's folder.
        assert_eq!(join_location("https://a.bandcamp.com/album/x", "y"), "https://a.bandcamp.com/album/y");
        assert_eq!(join_location("https://a.bandcamp.com/album/", "y"), "https://a.bandcamp.com/album/y");
        // Query and fragment of the current page do not count (even if they contain a “/”).
        assert_eq!(join_location("https://a.bandcamp.com/album/x?q=a/b#f/g", "y"), "https://a.bandcamp.com/album/y");
        assert_eq!(join_location("https://a.bandcamp.com?q=a/b", "/z"), "https://a.bandcamp.com/z");
        // Protocol-relative: keeps the current page's scheme.
        assert_eq!(join_location("https://a.bandcamp.com/x", "//f.bcbits.com/i.jpg"), "https://f.bcbits.com/i.jpg");
        assert_eq!(join_location("http://a.bandcamp.com/x", "//f.bcbits.com/i.jpg"), "http://f.bcbits.com/i.jpg");
    }

    #[test]
    fn absolute_https_keeps_only_https_page_links() {
        let page = "https://a.bandcamp.com/track/t";
        assert_eq!(absolute_https(page, "/album/x").as_deref(), Some("https://a.bandcamp.com/album/x"));
        assert_eq!(absolute_https(page, "https://b.com/y").as_deref(), Some("https://b.com/y"));
        assert_eq!(absolute_https(page, "http://b.com/y"), None);
        assert_eq!(absolute_https(page, "album/x"), None); // neither an absolute path nor an address
        assert_eq!(absolute_https("http://a.bandcamp.com/track/t", "/album/x"), None);
    }
}
