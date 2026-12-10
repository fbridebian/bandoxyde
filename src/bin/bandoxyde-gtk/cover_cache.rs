//! Cover cache: background download, on-demand decoding, capped memory.

use crate::prelude::*;
use std::time::Instant;

/// Cover textures kept in memory (the others stay on disk).
pub(crate) const MAX_TEXTURES: usize = 60; // ~0.5 MB per decoded texture (measured)

/// Delay before retrying a failed cover (404, unreadable image…): without it, each row rebind
/// (scrolling) would download it again.
const FAILED_RETRY_DELAY: Duration = Duration::from_secs(5 * 60);
/// Beyond this, expired failures are purged on the next insertion (the table does not grow indefinitely).
const FAILED_PRUNE_AT: usize = 512;
/// Cover download threads.
const COVER_WORKERS: usize = 3;

/// Negative cache: failed cover URLs and the instant of the failure. The clock is passed as a parameter (tests).
#[derive(Default)]
struct FailedCache(HashMap<String, Instant>);

impl FailedCache {
    /// True if `url` failed less than `FAILED_RETRY_DELAY` ago: no point requesting it again. An expired entry is removed.
    fn is_blocked(&mut self, url: &str, now: Instant) -> bool {
        match self.0.get(url) {
            Some(&at) if now.duration_since(at) < FAILED_RETRY_DELAY => true,
            Some(_) => {
                self.0.remove(url);
                false
            }
            None => false,
        }
    }

    fn record(&mut self, url: &str, now: Instant) {
        if self.0.len() >= FAILED_PRUNE_AT {
            self.0.retain(|_, &mut at| now.duration_since(at) < FAILED_RETRY_DELAY);
        }
        self.0.insert(url.to_string(), now);
    }

    fn forget(&mut self, url: &str) {
        self.0.remove(url);
    }
}

/// Covers: downloaded in the background, decoded on demand, capped memory.
/// The `ListView` rows are recycled: the expected cover is identified by its URL
/// (stored in the widget's name) so as never to show another row's image.
pub(crate) struct CoverCache {
    pub(crate) tx: Sender<String>,
    pub(crate) textures: RefCell<HashMap<String, gtk::gdk::Texture>>,
    pub(crate) order: RefCell<VecDeque<String>>,
    pub(crate) waiting: RefCell<HashMap<String, Vec<glib::WeakRef<gtk::Image>>>>,
    pub(crate) requested: RefCell<HashSet<String>>,
    /// Negative cache: failed covers, not requested again for `FAILED_RETRY_DELAY`.
    failed_at: RefCell<FailedCache>,
}

impl CoverCache {
    /// Cover cache; `tx` receives the addresses to download (read by the threads of `start_workers`).
    pub(crate) fn new(tx: Sender<String>) -> Rc<Self> {
        Rc::new(Self {
            tx,
            textures: RefCell::new(HashMap::new()),
            order: RefCell::new(VecDeque::new()),
            waiting: RefCell::new(HashMap::new()),
            requested: RefCell::new(HashSet::new()),
            failed_at: RefCell::new(FailedCache::default()),
        })
    }

    /// Shows the cover `url` in `img`: cached texture, otherwise placeholder icon then download (one request per address;
    /// a recent failure is not retried right away). `None`: puts the icon back and unregisters the recycled row.
    pub(crate) fn show(&self, img: &gtk::Image, url: Option<&str>) {
        let Some(url) = url else {
            // Recycled row: we will no longer receive the expected cover, so we unregister.
            let old = img.widget_name().to_string();
            if !old.is_empty() {
                let mut waiting = self.waiting.borrow_mut();
                if let Some(list) = waiting.get_mut(&old) {
                    list.retain(|w| match w.upgrade() {
                        Some(i) => i != *img,
                        None => false,
                    });
                    if list.is_empty() {
                        waiting.remove(&old);
                    }
                }
            }
            img.set_widget_name("");
            img.set_icon_name(Some(PLACEHOLDER_ICON));
            return;
        };
        img.set_widget_name(url);
        if let Some(tex) = self.textures.borrow().get(url) {
            img.set_paintable(Some(tex));
            return;
        }
        img.set_icon_name(Some(PLACEHOLDER_ICON));
        if self.failed_at.borrow_mut().is_blocked(url, Instant::now()) {
            return; // recent failure: we keep the icon, without waiting or a new request
        }
        self.waiting.borrow_mut().entry(url.to_string()).or_default().push(img.downgrade());
        if self.requested.borrow_mut().insert(url.to_string()) {
            let _ = self.tx.send(url.to_string());
        }
    }

    /// Failed cover (download or decoding): we give up on this URL, new attempt after `FAILED_RETRY_DELAY`.
    pub(crate) fn failed(&self, url: &str) {
        self.waiting.borrow_mut().remove(url);
        self.requested.borrow_mut().remove(url);
        self.failed_at.borrow_mut().record(url, Instant::now());
    }

    /// Cover downloaded: decoded into a texture, kept in the cache and displayed in the images that were waiting for it;
    /// unreadable bytes count as a failure (`failed`).
    pub(crate) fn arrived(&self, url: String, bytes: Vec<u8>) {
        let Ok(tex) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)) else {
            self.failed(&url);
            return;
        };
        self.failed_at.borrow_mut().forget(&url);
        if let Some(waiting) = self.waiting.borrow_mut().remove(&url) {
            for w in waiting {
                if let Some(img) = w.upgrade() {
                    if img.widget_name().as_str() == url {
                        img.set_paintable(Some(&tex));
                    }
                }
            }
        }
        self.textures.borrow_mut().insert(url.clone(), tex);
        let mut order = self.order.borrow_mut();
        order.push_back(url);
        while order.len() > MAX_TEXTURES {
            if let Some(old) = order.pop_front() {
                self.textures.borrow_mut().remove(&old);
                self.requested.borrow_mut().remove(&old); // will reload from disk if needed
            }
        }
    }
}

/// Starts the `COVER_WORKERS` cover download threads; their results come back through `ev_tx`
/// (downloaded in the background, decoded afterwards by the event loop).
pub(crate) fn start_workers(ev_tx: &async_channel::Sender<Event>) -> Rc<CoverCache> {
    let ev_tx = ev_tx.clone();
    let (cover_tx, cover_rx) = mpsc::channel::<String>();
    let cover_rx = Arc::new(Mutex::new(cover_rx));
    for _ in 0..COVER_WORKERS {
        thread::spawn(glib::clone!(
            #[strong]
            cover_rx,
            #[strong]
            ev_tx,
            move || loop {
                // The lock is only held while waiting for a URL: if it stayed taken during `covers::fetch`,
                // the threads would take turns and only one would download at a time.
                let url = {
                    // `lock_or_recover` (see `THREADS.md`): a poisoned lock must not silently stop this thread.
                    let guard = lock_or_recover(&cover_rx);
                    let Ok(url) = guard.recv() else { break };
                    url
                };
                // A panic in `fetch` must not silently kill this thread (the row would stay “loading” and, after
                // `COVER_WORKERS` panics, no cover would be downloaded any more): it becomes an ordinary failure.
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| covers::fetch(&url))) {
                    Ok(Ok(bytes)) => {
                        let _ = ev_tx.send_blocking(Event::Cover(url, bytes));
                    }
                    _ => {
                        let _ = ev_tx.send_blocking(Event::CoverFailed(url));
                    }
                }
            }
        ));
    }

    CoverCache::new(cover_tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_address_blocked_until_the_delay_ends() {
        let (mut c, t0) = (FailedCache::default(), Instant::now());
        assert!(!c.is_blocked("a", t0));
        c.record("a", t0);
        assert!(c.is_blocked("a", t0 + FAILED_RETRY_DELAY - Duration::from_secs(1)));
        assert!(!c.is_blocked("b", t0));
        // Expired: we can retry, and the entry is removed.
        assert!(!c.is_blocked("a", t0 + FAILED_RETRY_DELAY));
        assert!(c.0.is_empty());
    }

    #[test]
    fn forgetting_unblocks() {
        let (mut c, t0) = (FailedCache::default(), Instant::now());
        c.record("a", t0);
        c.forget("a");
        assert!(!c.is_blocked("a", t0));
    }

    #[test]
    fn expired_entries_purged_when_the_table_is_full() {
        let (mut c, t0) = (FailedCache::default(), Instant::now());
        for i in 0..FAILED_PRUNE_AT {
            c.record(&format!("u{i}"), t0);
        }
        c.record("fresh", t0 + FAILED_RETRY_DELAY + Duration::from_secs(1));
        assert_eq!(c.0.len(), 1);
    }
}
