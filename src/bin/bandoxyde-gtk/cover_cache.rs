//! Cache de pochettes : téléchargement en arrière-plan, décodage à la demande, mémoire plafonnée.

use crate::prelude::*;
use std::time::Instant;

/// Textures de pochettes gardées en mémoire (les autres restent sur disque).
pub(crate) const MAX_TEXTURES: usize = 60; // ~0,5 Mo par texture décodée (mesuré)

/// Délai avant de retenter une pochette en échec (404, image illisible…) : sans lui, chaque rebind de ligne
/// (défilement) la retéléchargerait.
const FAILED_RETRY_DELAY: Duration = Duration::from_secs(5 * 60);
/// Au-delà, les échecs expirés sont purgés à l'insertion suivante (la table ne grossit pas indéfiniment).
const FAILED_PRUNE_AT: usize = 512;
/// Threads de téléchargement de pochettes.
const COVER_WORKERS: usize = 3;

/// Cache négatif : URL de pochette en échec et instant de l'échec. L'horloge est passée en paramètre (tests).
#[derive(Default)]
struct FailedCache(HashMap<String, Instant>);

impl FailedCache {
    /// Vrai si `url` a échoué il y a moins de `FAILED_RETRY_DELAY` : inutile de la redemander. Une entrée expirée est retirée.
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

/// Pochettes : téléchargées en arrière-plan, décodées à la demande, mémoire plafonnée.
/// Les lignes du `ListView` sont recyclées : on identifie la pochette attendue par l'URL
/// (stockée dans le nom du widget) pour ne jamais afficher l'image d'une autre ligne.
pub(crate) struct CoverCache {
    pub(crate) tx: Sender<String>,
    pub(crate) textures: RefCell<HashMap<String, gtk::gdk::Texture>>,
    pub(crate) order: RefCell<VecDeque<String>>,
    pub(crate) waiting: RefCell<HashMap<String, Vec<glib::WeakRef<gtk::Image>>>>,
    pub(crate) requested: RefCell<HashSet<String>>,
    /// Cache négatif : pochettes en échec, non redemandées pendant `FAILED_RETRY_DELAY`.
    failed_at: RefCell<FailedCache>,
}

impl CoverCache {
    /// Cache de pochettes ; `tx` reçoit les adresses à télécharger (lues par les threads de `start_workers`).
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

    /// Affiche la pochette `url` dans `img` : texture en cache, sinon icône provisoire puis téléchargement (une requête par adresse ;
    /// un échec récent n'est pas réessayé tout de suite). `None` : remet l'icône et désinscrit la ligne recyclée.
    pub(crate) fn show(&self, img: &gtk::Image, url: Option<&str>) {
        let Some(url) = url else {
            // Ligne recyclée : on ne recevra plus la pochette attendue, on se désinscrit.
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
            return; // échec récent : on garde l'icône, sans attente ni nouvelle requête
        }
        self.waiting.borrow_mut().entry(url.to_string()).or_default().push(img.downgrade());
        if self.requested.borrow_mut().insert(url.to_string()) {
            let _ = self.tx.send(url.to_string());
        }
    }

    /// Pochette en échec (téléchargement ou décodage) : on abandonne cette URL, nouvel essai après `FAILED_RETRY_DELAY`.
    pub(crate) fn failed(&self, url: &str) {
        self.waiting.borrow_mut().remove(url);
        self.requested.borrow_mut().remove(url);
        self.failed_at.borrow_mut().record(url, Instant::now());
    }

    /// Pochette téléchargée : décodée en texture, gardée en cache et affichée dans les images qui l'attendaient ;
    /// des octets illisibles comptent comme un échec (`failed`).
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
                self.requested.borrow_mut().remove(&old); // se rechargera depuis le disque si besoin
            }
        }
    }
}

/// Démarre les `COVER_WORKERS` threads de téléchargement de pochettes ; leurs résultats reviennent par `ev_tx`
/// (téléchargés en arrière-plan, décodés ensuite par la boucle d'événements).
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
                // Le verrou n'est tenu que le temps d'attendre une URL : s'il restait pris pendant `covers::fetch`,
                // les threads se relaieraient et un seul téléchargerait à la fois.
                let url = {
                    // `lock_or_recover` (voir `THREADS.md`) : un verrou empoisonné ne doit pas arrêter ce thread en silence.
                    let guard = lock_or_recover(&cover_rx);
                    let Ok(url) = guard.recv() else { break };
                    url
                };
                // Une panique dans `fetch` ne doit pas tuer ce thread en silence (la ligne resterait « en chargement » et, après
                // `COVER_WORKERS` paniques, plus aucune pochette ne serait téléchargée) : elle devient un échec ordinaire.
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
    fn adresse_en_echec_bloquee_jusqu_a_la_fin_du_delai() {
        let (mut c, t0) = (FailedCache::default(), Instant::now());
        assert!(!c.is_blocked("a", t0));
        c.record("a", t0);
        assert!(c.is_blocked("a", t0 + FAILED_RETRY_DELAY - Duration::from_secs(1)));
        assert!(!c.is_blocked("b", t0));
        // Expirée : on peut réessayer, et l'entrée est retirée.
        assert!(!c.is_blocked("a", t0 + FAILED_RETRY_DELAY));
        assert!(c.0.is_empty());
    }

    #[test]
    fn oubli_debloque() {
        let (mut c, t0) = (FailedCache::default(), Instant::now());
        c.record("a", t0);
        c.forget("a");
        assert!(!c.is_blocked("a", t0));
    }

    #[test]
    fn entrees_expirees_purgees_quand_la_table_est_pleine() {
        let (mut c, t0) = (FailedCache::default(), Instant::now());
        for i in 0..FAILED_PRUNE_AT {
            c.record(&format!("u{i}"), t0);
        }
        c.record("fresh", t0 + FAILED_RETRY_DELAY + Duration::from_secs(1));
        assert_eq!(c.0.len(), 1);
    }
}
