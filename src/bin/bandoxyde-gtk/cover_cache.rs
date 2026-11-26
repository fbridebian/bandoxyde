//! Cache de pochettes : téléchargement en arrière-plan, décodage à la demande, mémoire plafonnée.

use crate::prelude::*;

/// Textures de pochettes gardées en mémoire (les autres restent sur disque).
pub(crate) const MAX_TEXTURES: usize = 60; // ~30 Mo de textures au pire (150 ≈ 73 Mo)

/// Pochettes : téléchargées en arrière-plan, décodées à la demande, mémoire plafonnée.
/// Les lignes du `ListView` sont recyclées : on identifie la pochette attendue par l'URL
/// (stockée dans le nom du widget) pour ne jamais afficher l'image d'une autre ligne.
pub(crate) struct CoverCache {
    pub(crate) tx: Sender<String>,
    pub(crate) textures: RefCell<HashMap<String, gtk::gdk::Texture>>,
    pub(crate) order: RefCell<VecDeque<String>>,
    pub(crate) waiting: RefCell<HashMap<String, Vec<glib::WeakRef<gtk::Image>>>>,
    pub(crate) requested: RefCell<HashSet<String>>,
}

impl CoverCache {
    pub(crate) fn new(tx: Sender<String>) -> Rc<Self> {
        Rc::new(Self {
            tx,
            textures: RefCell::new(HashMap::new()),
            order: RefCell::new(VecDeque::new()),
            waiting: RefCell::new(HashMap::new()),
            requested: RefCell::new(HashSet::new()),
        })
    }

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
        self.waiting.borrow_mut().entry(url.to_string()).or_default().push(img.downgrade());
        if self.requested.borrow_mut().insert(url.to_string()) {
            let _ = self.tx.send(url.to_string());
        }
    }

    /// Pochette reçue mais illisible : on abandonne cette URL (nouvel essai possible plus tard).
    pub(crate) fn failed(&self, url: &str) {
        self.waiting.borrow_mut().remove(url);
        self.requested.borrow_mut().remove(url);
    }

    pub(crate) fn arrived(&self, url: String, bytes: Vec<u8>) {
        let Ok(tex) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)) else {
            self.failed(&url);
            return;
        };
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

/// Démarre les 3 threads de téléchargement de pochettes ; leurs résultats reviennent par `ev_tx`
/// (téléchargés en arrière-plan, décodés ensuite par la boucle d'événements).
pub(crate) fn start_workers(ev_tx: &async_channel::Sender<Event>) -> Rc<CoverCache> {
    let ev_tx = ev_tx.clone();
    let (cover_tx, cover_rx) = mpsc::channel::<String>();
    let cover_rx = Arc::new(Mutex::new(cover_rx));
    for _ in 0..3 {
        let (rx, ev_tx) = (cover_rx.clone(), ev_tx.clone());
        thread::spawn(move || loop {
            // Le verrou n'est tenu que le temps d'attendre une URL : s'il restait pris pendant `covers::fetch`,
            // les 3 threads se relaieraient et un seul téléchargerait à la fois.
            let url = {
                let Ok(guard) = rx.lock() else { break };
                let Ok(url) = guard.recv() else { break };
                url
            };
            match covers::fetch(&url) {
                Ok(bytes) => {
                    let _ = ev_tx.send_blocking(Event::Cover(url, bytes));
                }
                Err(_) => {
                    let _ = ev_tx.send_blocking(Event::CoverFailed(url));
                }
            }
        });
    }

    CoverCache::new(cover_tx)
}
