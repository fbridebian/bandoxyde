//! Interface GTK4 / libadwaita + MPRIS.
//!
//! Le `Player` (rodio) n'est pas `Send` : il vit dans un thread audio dédié.
//! L'UI lui envoie des `Cmd` et reçoit des `Event` via des canaux, ce qui
//! garde la fenêtre fluide pendant les téléchargements.
//! MPRIS (touches multimédia, applet du bureau) passe par la même boucle d'événements.

use adw::prelude::*;
use bcplayer::account::{Account, Fan, Item, ListKind};
use bcplayer::bandcamp::{self, Album, AlbumInfo, Track};
use bcplayer::player::{Player, Poll, RepeatMode};
use bcplayer::library::{self, Msg};
use bcplayer::discover::{self, DiscoverParams, GENRES, SORTS, TIME_WINDOWS};
use bcplayer::local;
use bcplayer::offline;
use bcplayer::playlists::{PlaylistPage, PlaylistSummary};
use bcplayer::{covers, infocache, secrets};
use gtk::glib;
use mpris_server::{LoopStatus, Metadata, PlaybackStatus, Player as MprisPlayer, Time, TrackId};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const APP_ID: &str = "io.github.bcplayer";

#[derive(Clone)]
enum Cmd {
    Load(Vec<Track>),
    Play(usize),
    Toggle,
    Stop,
    Next,
    Prev,
    Seek(f64),
    Volume(f32),
    ToggleShuffle,
    CycleRepeat,
    SetShuffle(bool),
    SetRepeat(RepeatMode),
}

enum Event {
    Tracks(Result<Album, String>),
    Now(usize),
    Paused(bool),
    Position(f64),
    Seeked(f64),
    Volume(f64),
    /// État shuffle/répétition (boutons de la barre + MPRIS).
    Modes(bool, RepeatMode),
    Ended,
    Error(String),
    /// Compte vérifié : (fan, identité + cookie gardé en mémoire, persisté sur disque ?).
    Account(Result<(Fan, String, bool), String>),
    /// Aucun cookie enregistré au démarrage.
    NoAccount,
    /// Mise à jour d'une liste (cache, nouveautés…), voir `library::sync`.
    ListMsg { kind: ListKind, msg: Msg },
    SyncDone { kind: ListKind, result: Result<(), String> },
    Cover(String, Vec<u8>),
    /// Page de la liste des playlists (privées + publiques) du compte connecté.
    Playlists { page: Result<PlaylistPage, String>, append: bool },
    /// Infos complètes de l'album de la piste en cours (lecture de playlist) :
    /// ne met à jour que l'en-tête, pas la file d'attente.
    AlbumInfo { url: String, result: Result<AlbumInfo, String> },
    /// Changement sur les playlists locales (ajout/suppression/création) ; message pour toast.
    Local(Result<String, String>),
    /// Message simple affiché en toast (ex. téléchargement terminé).
    Toast(Result<String, String>),
    /// Résultats de l'onglet Explorer (recherche globale ou discover) : lignes + total serveur.
    Explorer { mode: XMode, page: u32, result: Result<(Vec<XRow>, u64), String>, append: bool },
    ShowLogin,
}

fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn micros(secs: f64) -> Time {
    Time::from_micros((secs * 1_000_000.0) as i64)
}

fn audio_thread(cmd_rx: mpsc::Receiver<Cmd>, ev_tx: async_channel::Sender<Event>) {
    let send = |e: Event| {
        let _ = ev_tx.send_blocking(e);
    };
    let mut player = match Player::new(vec![]) {
        Ok(p) => p,
        Err(e) => return send(Event::Error(format!("{e:#}"))),
    };

    loop {
        match cmd_rx.recv_timeout(Duration::from_millis(250)) {
            Ok(cmd) => {
                let res: anyhow::Result<()> = (|| {
                    match cmd {
                        Cmd::Load(tracks) => {
                            player.set_queue(tracks);
                            player.play_index(0)?;
                            send(Event::Now(0));
                        }
                        Cmd::Play(i) => {
                            player.play_index(i)?;
                            send(Event::Now(i));
                        }
                        Cmd::Toggle => {
                            if player.has_sink() {
                                send(Event::Paused(player.toggle_pause()));
                            }
                        }
                        Cmd::Stop => {
                            player.stop();
                            send(Event::Ended);
                        }
                        Cmd::Next => {
                            let more = player.next_skipping_errors()?;
                            for s in player.drain_skipped() {
                                send(Event::Error(format!("Piste sautée (flux illisible) : {s}")));
                            }
                            if more {
                                send(Event::Now(player.current_index()));
                            }
                        }
                        Cmd::Prev => {
                            player.previous()?;
                            send(Event::Now(player.current_index()));
                        }
                        Cmd::Seek(secs) => {
                            player.seek(secs)?;
                            send(Event::Seeked(player.position()));
                        }
                        Cmd::Volume(v) => player.set_volume(v),
                        Cmd::ToggleShuffle => {
                            let on = player.toggle_shuffle();
                            send(Event::Modes(on, player.repeat()));
                        }
                        Cmd::CycleRepeat => {
                            let r = player.cycle_repeat();
                            send(Event::Modes(player.shuffle(), r));
                        }
                        Cmd::SetShuffle(on) => {
                            player.set_shuffle(on);
                            send(Event::Modes(on, player.repeat()));
                        }
                        Cmd::SetRepeat(r) => {
                            player.set_repeat(r);
                            send(Event::Modes(player.shuffle(), r));
                        }
                    }
                    Ok(())
                })();
                if let Err(e) = res {
                    send(Event::Error(format!("{e:#}")));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                match player.poll() {
                    // Piste suivante déjà enchaînée en gapless : elle vient de commencer.
                    Poll::Advanced(i) => {
                        send(Event::Now(i));
                    }
                    Poll::Ended => {
                        // Enchaînement automatique des pistes (repeat One = rejoue la piste),
                        // en sautant les flux illisibles.
                        match player.next_auto_skipping_errors() {
                            Ok(true) => {
                                for s in player.drain_skipped() {
                                    send(Event::Error(format!("Piste sautée (flux illisible) : {s}")));
                                }
                                send(Event::Now(player.current_index()));
                            }
                            Ok(false) => {
                                player.stop();
                                send(Event::Ended);
                            }
                            Err(e) => {
                                player.stop(); // évite de rejouer l'erreur en boucle
                                send(Event::Error(format!("{e:#}")));
                            }
                        }
                    }
                    Poll::Playing => {
                        if player.has_sink() && !player.is_paused() {
                            player.prefetch_next(); // relance si le pré-chargement a échoué
                            send(Event::Position(player.position()));
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn icon_button(icon: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.add_css_class("circular");
    b
}

fn volume_icon(v: f64) -> &'static str {
    if v <= 0.001 {
        "audio-volume-muted-symbolic"
    } else if v < 0.34 {
        "audio-volume-low-symbolic"
    } else if v < 0.67 {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

fn time_label(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("dim-label");
    l.add_css_class("caption");
    l.add_css_class("numeric");
    l.set_width_chars(5);
    l
}


/// Session Bandcamp courante (côté interface).
#[derive(Default)]
struct State {
    identity: RefCell<Option<String>>,
    fan: RefCell<Option<Fan>>,
}

const PLACEHOLDER_ICON: &str = "audio-x-generic-symbolic";
/// Textures de pochettes gardées en mémoire (les autres restent sur disque).
const MAX_TEXTURES: usize = 60; // ~30 Mo de textures au pire (150 ≈ 73 Mo)

/// Pochettes : téléchargées en arrière-plan, décodées à la demande, mémoire plafonnée.
/// Les lignes du `ListView` sont recyclées : on identifie la pochette attendue par l'URL
/// (stockée dans le nom du widget) pour ne jamais afficher l'image d'une autre ligne.
struct CoverCache {
    tx: Sender<String>,
    textures: RefCell<HashMap<String, gtk::gdk::Texture>>,
    order: RefCell<VecDeque<String>>,
    waiting: RefCell<HashMap<String, Vec<glib::WeakRef<gtk::Image>>>>,
    requested: RefCell<HashSet<String>>,
}

impl CoverCache {
    fn new(tx: Sender<String>) -> Rc<Self> {
        Rc::new(Self {
            tx,
            textures: RefCell::new(HashMap::new()),
            order: RefCell::new(VecDeque::new()),
            waiting: RefCell::new(HashMap::new()),
            requested: RefCell::new(HashSet::new()),
        })
    }

    fn show(&self, img: &gtk::Image, url: Option<&str>) {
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

    fn arrived(&self, url: String, bytes: Vec<u8>) {
        let Ok(tex) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)) else { return };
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

/// Une liste distante (collection ou souhaits) : modèle complet en mémoire, mais seules
/// les lignes visibles sont construites (`ListView`), même avec des milliers d'éléments.
struct ListView {
    kind: ListKind,
    root: gtk::Stack, // "login" | "content"
    store: gtk::gio::ListStore,
    filter: gtk::CustomFilter,
    filtered: gtk::FilterListModel,
    view: gtk::ListView,
    search: gtk::SearchEntry,
    refresh_btn: gtk::Button,
    status: gtk::Label,
    query: Rc<RefCell<String>>,
    syncing: Cell<bool>,
}

fn kind_label(k: &str) -> &'static str {
    match k {
        "t" => "morceau",
        _ => "album",
    }
}

fn update_status(lv: &ListView) {
    let total = lv.store.n_items();
    let shown = lv.filtered.n_items();
    let noun = |n: u32| if n == 1 { "élément" } else { "éléments" };
    let base = if lv.query.borrow().is_empty() {
        format!("{total} {}", noun(total))
    } else {
        format!("{shown} sur {total} {}", noun(total))
    };
    lv.status.set_label(&if lv.syncing.get() { format!("{base} · synchronisation…") } else { base });
}

fn build_list_page(kind: ListKind, covers: Rc<CoverCache>, on_login: impl Fn() + 'static) -> Rc<ListView> {
    // Page « connexion requise »
    let login_btn = gtk::Button::with_label("Se connecter");
    login_btn.add_css_class("suggested-action");
    login_btn.add_css_class("pill");
    login_btn.set_halign(gtk::Align::Center);
    login_btn.connect_clicked(move |_| on_login());
    let login_page = adw::StatusPage::builder()
        .icon_name("avatar-default-symbolic")
        .title("Connexion requise")
        .description("Connecte-toi à Bandcamp pour afficher ta collection et ta liste de souhaits.")
        .child(&login_btn)
        .build();

    // Modèle : store → filtre (recherche sur TOUS les éléments) → sélection → vue
    let query = Rc::new(RefCell::new(String::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = gtk::CustomFilter::new({
        let query = query.clone();
        move |obj| {
            let q = query.borrow();
            if q.is_empty() {
                return true;
            }
            let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
            library::matches(&o.borrow::<Item>(), q.as_str())
        }
    });
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let selection = gtk::NoSelection::new(Some(filtered.clone()));

    // Lignes : pochette | titre + artiste | icône lecture
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
        img.set_pixel_size(48);
        let title = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        sub.add_css_class("dim-label");
        sub.add_css_class("caption");
        let txt = gtk::Box::new(gtk::Orientation::Vertical, 2);
        txt.set_hexpand(true);
        txt.set_valign(gtk::Align::Center);
        txt.append(&title);
        txt.append(&sub);
        let play = gtk::Image::from_icon_name("media-playback-start-symbolic");
        play.add_css_class("dim-label");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        row.set_margin_start(10);
        row.set_margin_end(12);
        row.append(&img);
        row.append(&txt);
        row.append(&play);
        item.set_child(Some(&row));
    });
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(row) = item.child().and_downcast::<gtk::Box>() else { return };
            let Some(img) = row.first_child().and_downcast::<gtk::Image>() else { return };
            let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
            let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
            let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
            let it = obj.borrow::<Item>();
            title.set_label(&it.title);
            sub.set_label(&format!("{} · {}", it.artist, kind_label(&it.kind)));
            covers.show(&img, it.art_url.as_deref()); // téléchargée seulement pour les lignes visibles
        }
    });
    factory.connect_unbind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            if let Some(img) = item.child().and_downcast::<gtk::Box>().and_then(|r| r.first_child()).and_downcast::<gtk::Image>() {
                covers.show(&img, None);
            }
        }
    });
    let view = gtk::ListView::new(Some(selection), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);

    // Page : filtre + actualiser, état, liste
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans toute la liste…").hexpand(true).build();
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Resynchroniser toute la liste avec Bandcamp"));
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&refresh_btn);
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();
    scrolled.add_css_class("card");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&status);
    col.append(&scrolled);
    let clamp = adw::Clamp::builder()
        .maximum_size(720)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .child(&col)
        .build();

    let root = gtk::Stack::new();
    root.add_named(&login_page, Some("login"));
    root.add_named(&clamp, Some("content"));
    root.set_visible_child_name("login");

    let lv = Rc::new(ListView {
        kind,
        root,
        store,
        filter,
        filtered,
        view,
        search,
        refresh_btn,
        status,
        query,
        syncing: Cell::new(false),
    });
    lv.search.connect_search_changed({
        let lv = lv.clone();
        move |s| {
            *lv.query.borrow_mut() = library::fold(s.text().trim());
            lv.filter.changed(gtk::FilterChange::Different);
            if lv.filtered.n_items() > 0 {
                lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // résultats depuis le haut
            }
            update_status(&lv);
        }
    });
    lv
}

/// Page « Playlists » : playlists du compte connecté (privées + publiques), comme la collection.
struct PlaylistView {
    root: gtk::Stack, // "login" | "content"
    store: gtk::gio::ListStore,
    filter: gtk::CustomFilter,
    filtered: gtk::FilterListModel,
    view: gtk::ListView,
    search: gtk::SearchEntry,
    refresh_btn: gtk::Button,
    more_btn: gtk::Button,
    status: gtk::Label,
    query: Rc<RefCell<String>>,
    next_cursor: Rc<RefCell<Option<String>>>,
    syncing: Cell<bool>,
}

fn playlist_matches(p: &PlaylistSummary, folded_query: &str) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    let hay = library::fold(&p.title);
    folded_query.split_whitespace().all(|w| hay.contains(w))
}

fn update_playlist_status(pv: &PlaylistView) {
    let total = pv.store.n_items();
    let shown = pv.filtered.n_items();
    let base = if pv.query.borrow().is_empty() {
        format!("{total} playlists")
    } else {
        format!("{shown} sur {total}")
    };
    pv.status.set_label(&if pv.syncing.get() { format!("{base} · chargement…") } else { base });
}

fn build_playlist_page(covers: Rc<CoverCache>, on_login: impl Fn() + 'static) -> Rc<PlaylistView> {
    let login_btn = gtk::Button::with_label("Se connecter");
    login_btn.add_css_class("suggested-action");
    login_btn.add_css_class("pill");
    login_btn.set_halign(gtk::Align::Center);
    login_btn.connect_clicked(move |_| on_login());
    let login_page = adw::StatusPage::builder()
        .icon_name("avatar-default-symbolic")
        .title("Connexion requise")
        .description("Connecte-toi à Bandcamp pour afficher tes playlists (privées et publiques).")
        .child(&login_btn)
        .build();

    let query = Rc::new(RefCell::new(String::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = gtk::CustomFilter::new({
        let query = query.clone();
        move |obj| {
            let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
            playlist_matches(&o.borrow::<PlaylistSummary>(), &query.borrow())
        }
    });
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let selection = gtk::NoSelection::new(Some(filtered.clone()));

    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
        img.set_pixel_size(48);
        let title = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        sub.add_css_class("dim-label");
        sub.add_css_class("caption");
        let txt = gtk::Box::new(gtk::Orientation::Vertical, 2);
        txt.set_hexpand(true);
        txt.set_valign(gtk::Align::Center);
        txt.append(&title);
        txt.append(&sub);
        let play = gtk::Image::from_icon_name("media-playback-start-symbolic");
        play.add_css_class("dim-label");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        row.set_margin_start(10);
        row.set_margin_end(12);
        row.append(&img);
        row.append(&txt);
        row.append(&play);
        item.set_child(Some(&row));
    });
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(row) = item.child().and_downcast::<gtk::Box>() else { return };
            let Some(img) = row.first_child().and_downcast::<gtk::Image>() else { return };
            let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
            let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
            let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
            let p = obj.borrow::<PlaylistSummary>();
            title.set_label(&p.title);
            let vis = if p.is_private { "privée" } else { "publique" };
            sub.set_label(&format!("{} piste(s) · {}", p.num_tracks, vis));
            covers.show(&img, p.art_url.as_deref());
        }
    });
    factory.connect_unbind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            if let Some(img) = item.child().and_downcast::<gtk::Box>().and_then(|r| r.first_child()).and_downcast::<gtk::Image>() {
                covers.show(&img, None);
            }
        }
    });
    let view = gtk::ListView::new(Some(selection), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);

    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans les playlists…").hexpand(true).build();
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Recharger la liste des playlists depuis Bandcamp"));
    let more_btn = gtk::Button::with_label("Charger plus");
    more_btn.add_css_class("flat");
    more_btn.set_visible(false);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&more_btn);
    top.append(&refresh_btn);
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();
    scrolled.add_css_class("card");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&status);
    col.append(&scrolled);
    let clamp = adw::Clamp::builder()
        .maximum_size(720)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .child(&col)
        .build();

    let root = gtk::Stack::new();
    root.add_named(&login_page, Some("login"));
    root.add_named(&clamp, Some("content"));
    root.set_visible_child_name("login");

    let pv = Rc::new(PlaylistView {
        root,
        store,
        filter,
        filtered,
        view,
        search,
        refresh_btn,
        more_btn,
        status,
        query,
        next_cursor: Rc::new(RefCell::new(None)),
        syncing: Cell::new(false),
    });
    pv.search.connect_search_changed({
        let pv = pv.clone();
        move |s| {
            *pv.query.borrow_mut() = library::fold(s.text().trim());
            pv.filter.changed(gtk::FilterChange::Different);
            if pv.filtered.n_items() > 0 {
                pv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
            update_playlist_status(&pv);
        }
    });
    pv
}

/// Onglet « Local » : playlists locales (disponibles sans connexion Bandcamp).
struct LocalView {
    page: gtk::ScrolledWindow,
    list_box: gtk::ListBox,
    status: gtk::Label,
    new_entry: gtk::Entry,
    create_btn: gtk::Button,
}

fn build_local_page() -> LocalView {
    let new_entry = gtk::Entry::builder()
        .placeholder_text("Nom de la nouvelle playlist…")
        .hexpand(true)
        .build();
    let create_btn = gtk::Button::with_label("Créer");
    create_btn.add_css_class("suggested-action");
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&new_entry);
    top.append(&create_btn);
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let list_box = gtk::ListBox::new();
    list_box.add_css_class("boxed-list");
    list_box.set_selection_mode(gtk::SelectionMode::None);
    let placeholder = gtk::Label::new(Some(
        "Aucune playlist locale.\nCharge un album ou un morceau, puis « + » pour l\'ajouter ici.",
    ));
    placeholder.add_css_class("dim-label");
    placeholder.set_wrap(true);
    placeholder.set_margin_top(48);
    placeholder.set_margin_bottom(48);
    list_box.set_placeholder(Some(&placeholder));
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&list_box).build();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&status);
    col.append(&scrolled);
    let clamp = adw::Clamp::builder()
        .maximum_size(720)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .child(&col)
        .build();
    let page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();
    LocalView { page, list_box, status, new_entry, create_btn }
}

/// Popover « ajouter à une playlist locale » : choisir une playlist existante ou en
/// créer une (champ), puis ajout en arrière-plan (la page est relue pour l\'aperçu).
fn add_local_popover(parent: &gtk::Button, url: String, ev_tx: async_channel::Sender<Event>, state: Rc<State>) -> gtk::Popover {
    let pop = gtk::Popover::new();
    pop.set_parent(parent);
    pop.set_autohide(true);

    let title = gtk::Label::builder().xalign(0.0).build();
    title.add_css_class("heading");
    title.set_label("Ajouter à une playlist locale");
    let url_lbl = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
    url_lbl.add_css_class("dim-label");
    url_lbl.add_css_class("caption");
    url_lbl.set_label(&url);
    url_lbl.set_tooltip_text(Some(&url));

    let names: Vec<String> = local::load().map(|db| db.playlists.iter().map(|p| p.name.clone()).collect()).unwrap_or_default();
    let strs: Vec<&str> = names.iter().map(String::as_str).collect();
    let model = gtk::StringList::new(&strs);
    let combo = adw::ComboRow::builder().title("Playlist existante").model(&model).build();
    if !names.is_empty() {
        combo.set_selected(0);
    }
    let new_entry = gtk::Entry::builder().placeholder_text("…ou nouveau nom").width_request(170).build();
    let new_row = adw::ActionRow::builder().title("Nouvelle playlist").build();
    new_row.add_suffix(&new_entry);
    let rows = gtk::ListBox::new();
    rows.add_css_class("boxed-list");
    rows.set_selection_mode(gtk::SelectionMode::None);
    rows.append(&combo);
    rows.append(&new_row);

    let add_btn = gtk::Button::with_label("Ajouter");
    add_btn.add_css_class("suggested-action");
    add_btn.add_css_class("pill");
    let btn_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    btn_row.set_halign(gtk::Align::End);
    btn_row.append(&add_btn);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&title);
    content.append(&url_lbl);
    content.append(&rows);
    content.append(&btn_row);
    pop.set_child(Some(&content));

    add_btn.connect_clicked({
        let (pop, new_entry, combo, names, ev_tx, state, url) =
            (pop.clone(), new_entry, combo, names, ev_tx, state, url);
        move |_| {
            pop.popdown();
            let typed = new_entry.text().trim().to_string();
            let name = if !typed.is_empty() {
                typed
            } else {
                let sel = combo.selected();
                if sel == gtk::INVALID_LIST_POSITION || (sel as usize) >= names.len() {
                    let _ = ev_tx.try_send(Event::Local(Err("Choisis une playlist ou un nouveau nom.".to_string())));
                    return;
                }
                names[sel as usize].clone()
            };
            let identity = state.identity.borrow().clone();
            let ev_tx2 = ev_tx.clone();
            let url2 = url.clone();
            thread::spawn(move || {
                let r = (|| -> anyhow::Result<String> {
                    let e = local::entry_from_url(&url2, identity.as_deref())?;
                    let added = local::add_entry(&name, e, true)?;
                    Ok(if added { format!("Ajouté à « {name} »") } else { format!("Déjà présent dans « {name} »") })
                })();
                let _ = ev_tx2.send_blocking(Event::Local(r.map_err(|e| format!("{e:#}"))));
            });
        }
    });
    pop
}

/// Ligne affichée dans l'onglet Explorer (résultat de recherche ou item discover).
#[derive(Clone)]
struct XRow {
    title: String,
    sub: String,
    url: String,
    art: Option<String>,
    /// 'a' album, 't' morceau, 'b' artiste (un clic sur un artiste relance une recherche).
    kind: char,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XMode {
    Search,
    Discover,
}

/// Quand des filtres lieu/période sont actifs (côté client, le serveur ignore `l=`),
/// on balaie jusqu'à ce nombre de pages pour obtenir des résultats significatifs.
const MAX_AUTO_PAGES: u32 = 5;

/// Ligne Explorer à partir d'un item discover.
fn xrow_from_discover(it: &discover::DiscoverItem) -> XRow {
    let mut sub = it.artist.clone();
    for extra in [&it.genre, &it.location] {
        if let Some(e) = extra {
            if !sub.is_empty() {
                sub.push_str(" · ");
            }
            sub.push_str(e);
        }
    }
    if let Some(r) = &it.released {
        if !sub.is_empty() {
            sub.push_str(" · ");
        }
        sub.push_str(&r.french());
    }
    XRow {
        title: it.title.clone(),
        sub,
        url: it.url.clone(),
        art: it.art_url.clone(),
        kind: if it.url.contains("/track/") { 't' } else { 'a' },
    }
}

/// Onglet « Explorer » : recherche globale Bandcamp + discover (genre/tri/tag/lieu/période).
struct ExplorerView {
    page: gtk::ScrolledWindow,
    search: gtk::SearchEntry,
    filters: gtk::Box,
    genre: adw::ComboRow,
    sort: adw::ComboRow,
    time: adw::ComboRow,
    tag: gtk::Entry,
    loc: gtk::Entry,
    refresh_btn: gtk::Button,
    more_btn: gtk::Button,
    status: gtk::Label,
    store: gtk::gio::ListStore,
    view: gtk::ListView,
}

fn combo_of_labels(labels: &[&str]) -> adw::ComboRow {
    let model = gtk::StringList::new(labels);
    adw::ComboRow::builder().model(&model).build()
}

fn build_explorer_page(covers: Rc<CoverCache>) -> Rc<ExplorerView> {
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Rechercher sur Bandcamp…")
        .hexpand(true)
        .build();

    let genre = combo_of_labels(&GENRES.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    genre.set_tooltip_text(Some("Genre"));
    let sort = combo_of_labels(&SORTS.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    sort.set_tooltip_text(Some("Tri"));
    sort.set_selected(2); // best-sellers
    let time = combo_of_labels(&TIME_WINDOWS.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    time.set_tooltip_text(Some("Période"));
    // Un AdwComboRow est un GtkListBoxRow : il lui faut un ListBox (dans un Box,
    // le popup ne s'ouvre pas et libadwaita émet un warning).
    let row1 = gtk::ListBox::new();
    row1.add_css_class("boxed-list");
    row1.set_selection_mode(gtk::SelectionMode::None);
    row1.append(&genre);
    row1.append(&sort);
    row1.append(&time);

    let tag = gtk::Entry::builder().placeholder_text("Tag…").width_request(110).build();
    let loc = gtk::Entry::builder().placeholder_text("Lieu…").width_request(120).build();
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Relancer la recherche discover"));
    let row2 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row2.append(&tag);
    row2.append(&loc);
    row2.append(&refresh_btn);
    let filters = gtk::Box::new(gtk::Orientation::Vertical, 6);
    filters.append(&row1);
    filters.append(&row2);

    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let more_btn = gtk::Button::with_label("Charger plus");
    more_btn.add_css_class("flat");
    more_btn.set_halign(gtk::Align::Center);
    more_btn.set_visible(false);

    // Liste de résultats (search ou discover, même modèle de lignes).
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let selection = gtk::NoSelection::new(Some(store.clone()));
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
        img.set_pixel_size(48);
        let title = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        sub.add_css_class("dim-label");
        sub.add_css_class("caption");
        let txt = gtk::Box::new(gtk::Orientation::Vertical, 2);
        txt.set_hexpand(true);
        txt.set_valign(gtk::Align::Center);
        txt.append(&title);
        txt.append(&sub);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        row.set_margin_start(10);
        row.set_margin_end(12);
        row.append(&img);
        row.append(&txt);
        item.set_child(Some(&row));
    });
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(row_box) = item.child().and_downcast::<gtk::Box>() else { return };
            let Some(img) = row_box.first_child().and_downcast::<gtk::Image>() else { return };
            let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
            let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
            let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
            let r = obj.borrow::<XRow>();
            title.set_label(&r.title);
            sub.set_label(&r.sub);
            covers.show(&img, r.art.as_deref());
        }
    });
    factory.connect_unbind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            if let Some(img) = item.child().and_downcast::<gtk::Box>().and_then(|r| r.first_child()).and_downcast::<gtk::Image>() {
                covers.show(&img, None);
            }
        }
    });
    let view = gtk::ListView::new(Some(selection), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();

    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&search);
    col.append(&filters);
    col.append(&status);
    col.append(&more_btn);
    col.append(&scrolled);
    let clamp = adw::Clamp::builder()
        .maximum_size(720)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .child(&col)
        .build();
    let page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();
    Rc::new(ExplorerView {
        page,
        search,
        filters,
        genre,
        sort,
        time,
        tag,
        loc,
        refresh_btn,
        more_btn,
        status,
        store,
        view,
    })
}

const COVER_SIZE: i32 = 200;

/// Bloc d'infos de l'onglet Lecteur : pochette, titre, artiste, date, tags, lien, « À propos ».
struct AlbumHeader {
    root: gtk::Box, // masqué tant qu'aucun album n'est chargé
    cover: gtk::Image,
    title: gtk::Label,
    /// Nom de l'artiste : cliquable -> onglet Explorer avec ses albums.
    artist: gtk::Button,
    meta: gtk::Label,
    tags: gtk::Label,
    link: gtk::Label,
    about_list: gtk::ListBox,
    about_row: adw::ExpanderRow,
    about_text: gtk::Label,
    /// « + » : ajouter l'album affiché à une playlist locale.
    add_btn: gtk::Button,
    /// Télécharger l'album affiché en mp3 (lecture hors ligne).
    dl_btn: gtk::Button,
    /// Choisir le dossier de téléchargement mp3 par défaut (surcharge persistée).
    dir_btn: gtk::Button,
    /// Ajouter l'album affiché à la wishlist (compte connecté).
    wish_btn: gtk::Button,
}

fn info_label(classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

fn build_album_header() -> AlbumHeader {
    let cover = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    cover.set_pixel_size(COVER_SIZE);
    let frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    frame.add_css_class("card");
    frame.set_overflow(gtk::Overflow::Hidden); // coins arrondis
    frame.set_valign(gtk::Align::Start);
    frame.append(&cover);

    let title = info_label(&["title-2"]);
    let artist = gtk::Button::with_label("");
    artist.add_css_class("title-4");
    artist.add_css_class("flat");
    artist.set_halign(gtk::Align::Start);
    artist.set_tooltip_text(Some("Voir les albums de cet artiste (onglet Explorer)"));
    let meta = info_label(&["dim-label"]);
    let tags = info_label(&["dim-label", "caption"]);
    let link = info_label(&[]); // lien texte : s'aligne avec les autres lignes
    link.set_margin_top(4);
    link.set_visible(false);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    texts.append(&title);
    texts.append(&artist);
    texts.append(&meta);
    texts.append(&tags);
    texts.append(&link);

    let add_btn = gtk::Button::from_icon_name("list-add-symbolic");
    add_btn.add_css_class("flat");
    add_btn.set_tooltip_text(Some("Ajouter cet album à une playlist locale"));
    add_btn.set_valign(gtk::Align::Start);
    add_btn.set_sensitive(false);
    let dl_btn = gtk::Button::from_icon_name("folder-download-symbolic");
    dl_btn.add_css_class("flat");
    dl_btn.set_tooltip_text(Some("Télécharger l'album en mp3 (lecture hors ligne)"));
    dl_btn.set_valign(gtk::Align::Start);
    dl_btn.set_sensitive(false);
    let dir_btn = gtk::Button::from_icon_name("folder-open-symbolic");
    dir_btn.add_css_class("flat");
    dir_btn.set_tooltip_text(Some("Choisir le dossier de téléchargement mp3 par défaut"));
    dir_btn.set_valign(gtk::Align::Start);
    let wish_btn = gtk::Button::from_icon_name("emblem-favorite-symbolic");
    wish_btn.add_css_class("flat");
    wish_btn.set_tooltip_text(Some("Ajouter cet album à la wishlist (compte connecté)"));
    wish_btn.set_valign(gtk::Align::Start);
    wish_btn.set_sensitive(false);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    top.append(&frame);
    top.append(&texts);
    top.append(&add_btn);
    top.append(&dl_btn);
    top.append(&dir_btn);
    top.append(&wish_btn);

    let about_text = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .margin_top(8)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let about_row = adw::ExpanderRow::builder().title("À propos").build();
    about_row.add_row(&about_text);
    let about_list = gtk::ListBox::new();
    about_list.add_css_class("boxed-list");
    about_list.set_selection_mode(gtk::SelectionMode::None);
    about_list.append(&about_row);
    about_list.set_visible(false);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 16);
    root.append(&top);
    root.append(&about_list);
    root.set_visible(false);
    AlbumHeader { root, cover, title, artist, meta, tags, link, about_list, about_row, about_text, add_btn, dl_btn, dir_btn, wish_btn }
}

fn set_album(h: &AlbumHeader, info: &AlbumInfo, covers: &CoverCache) {
    h.root.set_visible(true);
    let show = |l: &gtk::Label, text: &str| {
        l.set_label(text);
        l.set_visible(!text.is_empty());
    };
    show(&h.title, if info.title.is_empty() { "(sans titre)" } else { &info.title });
    h.artist.set_label(&info.artist);
    h.artist.set_visible(!info.artist.is_empty());
    show(&h.meta, &info.meta_line());
    show(&h.tags, &info.tags.join(" · "));
    covers.show(&h.cover, info.art_url.as_deref());
    if info.url.starts_with("https://") {
        let url = glib::markup_escape_text(&info.url);
        h.link.set_markup(&format!("<a href=\"{url}\">Ouvrir sur Bandcamp</a>"));
        h.link.set_visible(true);
    } else {
        h.link.set_visible(false);
    }
    let mut about = info.about.clone().unwrap_or_default();
    if let Some(c) = &info.credits {
        if !about.is_empty() {
            about.push_str("\n\n");
        }
        about.push_str("Crédits\n");
        about.push_str(c);
    }
    h.about_text.set_label(&about);
    h.about_list.set_visible(!about.is_empty());
    h.about_row.set_expanded(false);
}

fn show_login(window: &adw::ApplicationWindow, ev_tx: async_channel::Sender<Event>) {
    // Identification par cookie uniquement : Bandcamp bloque le login par formulaire hors
    // navigateur (reCAPTCHA Enterprise sur /login_cb), donc on ne le propose pas.
    let cookie_entry = gtk::PasswordEntry::builder()
        .show_peek_icon(true)
        .placeholder_text("Valeur du cookie « identity »")
        .build();
    let cookie_hint = gtk::Label::builder()
        .label("Dans ton navigateur connecté à Bandcamp : outils de développement → Stockage (Firefox) ou Application (Chromium) → Cookies → bandcamp.com → copie la valeur de « identity ».")
        .wrap(true)
        .xalign(0.0)
        .build();
    cookie_hint.add_css_class("dim-label");
    cookie_hint.add_css_class("caption");

    let ephemeral = gtk::CheckButton::with_label("Ne pas enregistrer sur cet ordinateur (session éphémère)");
    ephemeral.set_tooltip_text(Some("Le cookie reste en mémoire pour cette session uniquement : rien n'est écrit sur disque."));

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&cookie_hint);
    content.append(&cookie_entry);
    content.append(&ephemeral);

    let dialog = adw::MessageDialog::builder()
        .transient_for(window)
        .heading("Connexion à Bandcamp")
        .body("Colle le cookie « identity » de ta session navigateur (Bandcamp bloque le formulaire hors navigateur).")
        .extra_child(&content)
        .build();
    dialog.add_responses(&[("cancel", "Annuler"), ("ok", "Se connecter")]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");
    dialog.connect_response(None, move |_, resp| {
        if resp != "ok" {
            return;
        }
        let persist = !ephemeral.is_active();
        let id = secrets::clean(&cookie_entry.text());
        if id.is_empty() {
            return;
        }
        let ev_tx = ev_tx.clone();
        thread::spawn(move || {
            let r = Account::new(&id)
                .fan()
                .map_err(|e| format!("Cookie refusé : {e:#}"))
                .and_then(|(fan, _)| {
                    if persist {
                        secrets::save(&id).map(|_| fan).map_err(|e| format!("{e:#}"))
                    } else {
                        Ok(fan)
                    }
                });
            let _ = ev_tx.send_blocking(Event::Account(r.map(|fan| (fan, id, persist))));
        });
    });
    dialog.present();
}

fn build_ui(app: &adw::Application) {
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (ev_tx, ev_rx) = async_channel::unbounded::<Event>();
    {
        let ev_tx = ev_tx.clone();
        thread::spawn(move || audio_thread(cmd_rx, ev_tx));
    }

    // --- Barre d'en-tête : URL + bouton Charger
    let entry = gtk::Entry::builder()
        .placeholder_text("URL d'un album ou d'un morceau Bandcamp")
        .hexpand(true)
        .width_request(320)
        .build();
    let load_btn = gtk::Button::with_label("Charger");
    load_btn.add_css_class("suggested-action");
    let header = adw::HeaderBar::new();
    let title_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    title_box.append(&entry);
    title_box.append(&load_btn);
    header.set_title_widget(Some(&title_box));
    let account_btn = gtk::Button::from_icon_name("avatar-default-symbolic");
    account_btn.add_css_class("flat");
    account_btn.set_tooltip_text(Some("Se connecter à Bandcamp"));
    header.pack_start(&account_btn);

    // --- Liste des pistes
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let placeholder = gtk::Label::new(Some("Colle une URL Bandcamp pour commencer."));
    placeholder.add_css_class("dim-label");
    placeholder.set_margin_top(48);
    placeholder.set_margin_bottom(48);
    list.set_placeholder(Some(&placeholder));

    let album_header = build_album_header();
    let queue_search = gtk::SearchEntry::builder()
        .placeholder_text("Rechercher dans la file…")
        .build();
    let page_col = gtk::Box::new(gtk::Orientation::Vertical, 16);
    page_col.append(&album_header.root);
    page_col.append(&queue_search);
    page_col.append(&list);
    let clamp = adw::Clamp::builder()
        .maximum_size(720)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .child(&page_col)
        .build();
    let player_page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();
    let toasts = adw::ToastOverlay::new();

    // --- Pochettes : 3 threads de fond, résultats renvoyés dans la boucle d'événements
    let (cover_tx, cover_rx) = mpsc::channel::<String>();
    let cover_rx = Arc::new(Mutex::new(cover_rx));
    for _ in 0..3 {
        let (rx, ev_tx) = (cover_rx.clone(), ev_tx.clone());
        thread::spawn(move || loop {
            let Ok(guard) = rx.lock() else { break };
            let Ok(url) = guard.recv() else { break };
            if let Ok(bytes) = covers::fetch(&url) {
                let _ = ev_tx.send_blocking(Event::Cover(url, bytes));
            }
        });
    }
    let covers = CoverCache::new(cover_tx);

    // --- Onglets : Lecteur | Collection | Souhaits
    let state = Rc::new(State::default());
    let col_view = build_list_page(ListKind::Collection, covers.clone(), { let t = ev_tx.clone(); move || { let _ = t.try_send(Event::ShowLogin); } });
    let wish_view = build_list_page(ListKind::Wishlist, covers.clone(), { let t = ev_tx.clone(); move || { let _ = t.try_send(Event::ShowLogin); } });
    let pl_view = build_playlist_page(covers.clone(), { let t = ev_tx.clone(); move || { let _ = t.try_send(Event::ShowLogin); } });
    let local_view = Rc::new(build_local_page());
    let xv = build_explorer_page(covers.clone());
    let view_stack = adw::ViewStack::new();
    view_stack.add_titled_with_icon(&player_page, Some("player"), "Lecteur", "media-playback-start-symbolic");
    view_stack.add_titled_with_icon(&col_view.root, Some("collection"), "Collection", "folder-music-symbolic");
    view_stack.add_titled_with_icon(&wish_view.root, Some("wishlist"), "Souhaits", "starred-symbolic");
    view_stack.add_titled_with_icon(&pl_view.root, Some("playlists"), "Playlists", "media-playlist-symbolic");
    view_stack.add_titled_with_icon(&local_view.page, Some("local"), "Local", "view-list-symbolic");
    view_stack.add_titled_with_icon(&xv.page, Some("explorer"), "Explorer", "system-search-symbolic");
    let switcher = adw::ViewSwitcher::builder().stack(&view_stack).policy(adw::ViewSwitcherPolicy::Wide).build();
    let switcher_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    switcher_box.set_halign(gtk::Align::Center);
    switcher_box.set_margin_bottom(6);
    switcher_box.append(&switcher);
    toasts.set_child(Some(&view_stack));

    // --- Barre de lecture : progression + contrôles
    let elapsed = time_label("0:00");
    let total = time_label("0:00");
    let progress = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 1.0);
    progress.set_draw_value(false);
    progress.set_hexpand(true);
    let progress_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    progress_row.append(&elapsed);
    progress_row.append(&progress);
    progress_row.append(&total);

    let now_title = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    now_title.add_css_class("heading");
    now_title.set_label("Aucune lecture");
    let now_sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    now_sub.add_css_class("dim-label");
    now_sub.add_css_class("caption");
    let now_cover = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    now_cover.set_pixel_size(40);
    let now_cover_frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    now_cover_frame.add_css_class("card");
    now_cover_frame.set_overflow(gtk::Overflow::Hidden);
    now_cover_frame.set_valign(gtk::Align::Center);
    now_cover_frame.append(&now_cover);
    let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
    labels.set_hexpand(true);
    labels.set_valign(gtk::Align::Center);
    labels.append(&now_title);
    labels.append(&now_sub);

    let prev_btn = icon_button("media-skip-backward-symbolic");
    let play_btn = icon_button("media-playback-start-symbolic");
    let next_btn = icon_button("media-skip-forward-symbolic");
    let shuffle_btn = gtk::ToggleButton::new();
    shuffle_btn.set_icon_name("media-playlist-shuffle-symbolic");
    shuffle_btn.add_css_class("flat");
    shuffle_btn.set_tooltip_text(Some("Lecture aléatoire (Ctrl+S)"));
    let repeat_btn = gtk::ToggleButton::new();
    repeat_btn.set_icon_name("media-playlist-repeat-symbolic");
    repeat_btn.add_css_class("flat");
    repeat_btn.set_tooltip_text(Some("Répéter : désactivé (Ctrl+R)"));
    let add_now_btn = icon_button("list-add-symbolic");
    add_now_btn.set_tooltip_text(Some("Ajouter le morceau en cours à une playlist locale"));
    let mute_btn = icon_button("audio-volume-high-symbolic");
    let volume = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.05);
    volume.set_value(1.0);
    volume.set_draw_value(false);
    volume.set_width_request(100);

    let controls_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    controls_row.append(&now_cover_frame);
    controls_row.append(&labels);
    controls_row.append(&prev_btn);
    controls_row.append(&play_btn);
    controls_row.append(&next_btn);
    controls_row.append(&shuffle_btn);
    controls_row.append(&repeat_btn);
    controls_row.append(&add_now_btn);
    controls_row.append(&mute_btn);
    controls_row.append(&volume);

    let bar = gtk::Box::new(gtk::Orientation::Vertical, 4);
    bar.set_margin_top(8);
    bar.set_margin_bottom(8);
    bar.set_margin_start(12);
    bar.set_margin_end(12);
    bar.append(&progress_row);
    bar.append(&controls_row);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&switcher_box);
    toolbar.set_content(Some(&toasts));
    toolbar.add_bottom_bar(&bar);
    toolbar.set_bottom_bar_style(adw::ToolbarStyle::Raised);

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Bandcamp")
        .default_width(620)
        .default_height(700)
        .content(&toolbar)
        .build();

    // --- Chargement d'une URL (champ de saisie ou clic dans la collection)
    let load_url: Rc<dyn Fn(String)> = {
        let load_btn = load_btn.clone();
        let ev_tx = ev_tx.clone();
        let state = state.clone();
        Rc::new(move |url: String| {
            load_btn.set_sensitive(false);
            // Album déjà téléchargé hors ligne ? -> lecture depuis le disque, sans réseau.
            for root in offline::offline_roots() {
                if let Some(album) = offline::try_load_album(&url, &root) {
                    load_btn.set_sensitive(true);
                    let _ = ev_tx.send_blocking(Event::Tracks(Ok(album)));
                    return;
                }
            }
            // Le cookie n'est envoyé qu'aux domaines bandcamp.com (voir bandcamp::fetch_page).
            let identity = state.identity.borrow().clone();
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                let r = bandcamp::fetch_album_auth(&url, identity.as_deref()).map_err(|e| format!("{e:#}"));
                let _ = ev_tx.send_blocking(Event::Tracks(r));
            });
        })
    };
    // --- Chargement d'une playlist (privée ou publique) : même affichage qu'un album,
    // chaque piste garde sa pochette et son album dans la barre de lecture.
    let load_playlist: Rc<dyn Fn(String)> = {
        let load_btn = load_btn.clone();
        let ev_tx = ev_tx.clone();
        let state = state.clone();
        Rc::new(move |url: String| {
            load_btn.set_sensitive(false);
            let Some(id) = state.identity.borrow().clone() else {
                load_btn.set_sensitive(true);
                let _ = ev_tx.try_send(Event::ShowLogin);
                return;
            };
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                let r = Account::new(&id)
                    .playlist(&url)
                    .map(|pl| pl.into_album())
                    .map_err(|e| format!("{e:#}"));
                let _ = ev_tx.send_blocking(Event::Tracks(r));
            });
        })
    };
    // --- Lecture d'une playlist locale (chaque entrée recharge sa page, en arrière-plan)
    let play_local: Rc<dyn Fn(String)> = {
        let (ev_tx, state, load_btn) = (ev_tx.clone(), state.clone(), load_btn.clone());
        Rc::new(move |name: String| {
            load_btn.set_sensitive(false);
            let identity = state.identity.borrow().clone();
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                let r = local::load_as_album(&name, identity.as_deref()).map_err(|e| format!("{e:#}"));
                let _ = ev_tx.send_blocking(Event::Tracks(r));
            });
        })
    };

    // --- Onglet Local : reconstruit depuis le disque à chaque changement
    let rebuild_local: Rc<dyn Fn()> = {
        let (lv, covers, ev_tx, play_local, window) =
            (local_view.clone(), covers.clone(), ev_tx.clone(), play_local.clone(), window.clone());
        Rc::new(move || {
            while let Some(child) = lv.list_box.first_child() {
                lv.list_box.remove(&child);
            }
            let db = match local::load() {
                Ok(d) => d,
                Err(e) => {
                    lv.status.set_label(&format!("Erreur : {e:#}"));
                    return;
                }
            };
            let total: usize = db.playlists.iter().map(|p| p.entries.len()).sum();
            lv.status.set_label(&format!(
                "{} playlist(s) · {} entrée(s) — ~/.config/bcplayer/local_playlists.json",
                db.playlists.len(),
                total
            ));
            for pl in &db.playlists {
                let row = adw::ExpanderRow::builder()
                    .title(&pl.name)
                    .subtitle(&format!("{} entrée(s)", pl.entries.len()))
                    .build();
                let play_btn = gtk::Button::from_icon_name("media-playback-start-symbolic");
                play_btn.add_css_class("flat");
                play_btn.set_tooltip_text(Some("Lire cette playlist"));
                play_btn.connect_clicked({
                    let (play_local, name) = (play_local.clone(), pl.name.clone());
                    move |_| play_local(name.clone())
                });
                row.add_suffix(&play_btn);
                let del_btn = gtk::Button::from_icon_name("user-trash-symbolic");
                del_btn.add_css_class("flat");
                del_btn.set_tooltip_text(Some("Supprimer cette playlist"));
                del_btn.connect_clicked({
                    let (ev_tx, name) = (ev_tx.clone(), pl.name.clone());
                    move |_| {
                        let r = local::remove_playlist(&name)
                            .map(|_| format!("Playlist « {name} » supprimée"))
                            .map_err(|e| format!("{e:#}"));
                        let _ = ev_tx.try_send(Event::Local(r));
                    }
                });
                row.add_suffix(&del_btn);
                let ren_btn = gtk::Button::from_icon_name("document-edit-symbolic");
                ren_btn.add_css_class("flat");
                ren_btn.set_tooltip_text(Some("Renommer cette playlist"));
                ren_btn.connect_clicked({
                    let (ev_tx, window, old) = (ev_tx.clone(), window.clone(), pl.name.clone());
                    move |_| {
                        let entry = gtk::Entry::builder().placeholder_text("Nouveau nom").text(&old).build();
                        let d = adw::MessageDialog::builder()
                            .transient_for(&window)
                            .heading(format!("Renommer « {old} »"))
                            .extra_child(&entry)
                            .build();
                        d.add_responses(&[("cancel", "Annuler"), ("ok", "Renommer")]);
                        d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
                        d.set_default_response(Some("ok"));
                        d.set_close_response("cancel");
                        let ev_tx2 = ev_tx.clone();
                        let old2 = old.clone();
                        d.connect_response(None, move |_, r| {
                            if r != "ok" {
                                return;
                            }
                            let new = entry.text().trim().to_string();
                            if new.is_empty() {
                                return;
                            }
                            let r2 = local::rename(&old2, &new)
                                .map(|_| format!("Playlist renommée en « {new} »"))
                                .map_err(|e| format!("{e:#}"));
                            let _ = ev_tx2.try_send(Event::Local(r2));
                        });
                        d.present();
                    }
                });
                row.add_suffix(&ren_btn);
                let pl_up = gtk::Button::from_icon_name("go-up-symbolic");
                pl_up.add_css_class("flat");
                pl_up.set_tooltip_text(Some("Monter cette playlist"));
                pl_up.connect_clicked({
                    let (ev_tx, name) = (ev_tx.clone(), pl.name.clone());
                    move |_| {
                        let r = local::move_playlist(&name, local::MoveDir::Up)
                            .map(|_| format!("« {name} » montée"))
                            .map_err(|e| format!("{e:#}"));
                        let _ = ev_tx.try_send(Event::Local(r));
                    }
                });
                row.add_suffix(&pl_up);
                let pl_down = gtk::Button::from_icon_name("go-down-symbolic");
                pl_down.add_css_class("flat");
                pl_down.set_tooltip_text(Some("Descendre cette playlist"));
                pl_down.connect_clicked({
                    let (ev_tx, name) = (ev_tx.clone(), pl.name.clone());
                    move |_| {
                        let r = local::move_playlist(&name, local::MoveDir::Down)
                            .map(|_| format!("« {name} » descendue"))
                            .map_err(|e| format!("{e:#}"));
                        let _ = ev_tx.try_send(Event::Local(r));
                    }
                });
                row.add_suffix(&pl_down);
                for e in &pl.entries {
                    let erow = adw::ActionRow::builder()
                        .title(&e.title)
                        .subtitle(&format!("{} · {}", e.artist, e.kind.label()))
                        .build();
                    erow.set_tooltip_text(Some(&e.url));
                    let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
                    img.set_pixel_size(32);
                    covers.show(&img, e.art_url.as_deref());
                    erow.add_prefix(&img);
                    let rm = gtk::Button::from_icon_name("user-trash-symbolic");
                    rm.add_css_class("flat");
                    rm.set_tooltip_text(Some("Retirer de la playlist"));
                    rm.connect_clicked({
                        let (ev_tx, name, url) = (ev_tx.clone(), pl.name.clone(), e.url.clone());
                        move |_| {
                            let r = local::remove_entry(&name, &url)
                                .map(|_| format!("Retiré de « {name} »"))
                                .map_err(|e| format!("{e:#}"));
                            let _ = ev_tx.try_send(Event::Local(r));
                        }
                    });
                    let up = gtk::Button::from_icon_name("go-up-symbolic");
                    up.add_css_class("flat");
                    up.set_tooltip_text(Some("Monter cette entrée"));
                    up.connect_clicked({
                        let (ev_tx, name, url) = (ev_tx.clone(), pl.name.clone(), e.url.clone());
                        move |_| {
                            let r = local::move_entry(&name, &url, local::MoveDir::Up)
                                .map(|_| "Entrée montée".to_string())
                                .map_err(|e| format!("{e:#}"));
                            let _ = ev_tx.try_send(Event::Local(r));
                        }
                    });
                    erow.add_suffix(&up);
                    let down = gtk::Button::from_icon_name("go-down-symbolic");
                    down.add_css_class("flat");
                    down.set_tooltip_text(Some("Descendre cette entrée"));
                    down.connect_clicked({
                        let (ev_tx, name, url) = (ev_tx.clone(), pl.name.clone(), e.url.clone());
                        move |_| {
                            let r = local::move_entry(&name, &url, local::MoveDir::Down)
                                .map(|_| "Entrée descendue".to_string())
                                .map_err(|e| format!("{e:#}"));
                            let _ = ev_tx.try_send(Event::Local(r));
                        }
                    });
                    erow.add_suffix(&down);
                    erow.add_suffix(&rm);
                    row.add_row(&erow);
                }
                lv.list_box.append(&row);
            }
        })
    };
    rebuild_local();

    // --- Création d'une playlist locale depuis l'onglet Local
    let create_local: Rc<dyn Fn()> = {
        let (lv, ev_tx) = (local_view.clone(), ev_tx.clone());
        Rc::new(move || {
            let name = lv.new_entry.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            lv.new_entry.set_text("");
            let r = local::create(&name)
                .map(|_| format!("Playlist « {name} » créée"))
                .map_err(|e| format!("{e:#}"));
            let _ = ev_tx.try_send(Event::Local(r));
        })
    };
    local_view.create_btn.connect_clicked({
        let f = create_local.clone();
        move |_| f()
    });
    local_view.new_entry.connect_activate(move |_| create_local());

    let submit_entry = {
        let (entry, f) = (entry.clone(), load_url.clone());
        move || {
            let url = entry.text().trim().to_string();
            if !url.is_empty() {
                f(url);
            }
        }
    };
    {
        let f = submit_entry.clone();
        load_btn.connect_clicked(move |_| f());
    }
    entry.connect_activate(move |_| submit_entry());

    // --- Synchronisation d'une liste (en tâche de fond) : cache d'abord, puis nouveautés
    let request: Rc<dyn Fn(ListKind, bool)> = {
        let (state, ev_tx) = (state.clone(), ev_tx.clone());
        let (col, wish) = (col_view.clone(), wish_view.clone());
        Rc::new(move |kind, full| {
            let lv = if kind == ListKind::Collection { &col } else { &wish };
            if lv.syncing.get() {
                return;
            }
            let (Some(id), Some(fan)) = (state.identity.borrow().clone(), state.fan.borrow().clone()) else { return };
            lv.syncing.set(true);
            lv.refresh_btn.set_sensitive(false);
            update_status(lv);
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let acc = Account::new(&id);
                let ev2 = ev_tx.clone();
                let result = library::sync(&acc, kind, fan.id, full, now, Duration::from_millis(150), &mut |msg| {
                    let _ = ev2.send_blocking(Event::ListMsg { kind, msg });
                });
                let _ = ev_tx.send_blocking(Event::SyncDone { kind, result: result.map_err(|e| format!("{e:#}")) });
            });
        })
    };
    for lv in [&col_view, &wish_view] {
        let kind = lv.kind;
        lv.refresh_btn.connect_clicked({ let r = request.clone(); move |_| r(kind, true) });
        lv.view.connect_activate({
            let (lv, load_url) = (lv.clone(), load_url.clone());
            move |_, pos| {
                let Some(obj) = lv.filtered.item(pos).and_downcast::<glib::BoxedAnyObject>() else { return };
                let url = obj.borrow::<Item>().url.clone();
                if let Some(u) = url {
                    load_url(u);
                }
            }
        });
    }

    // --- Playlists du compte connecté (privées + publiques)
    let request_playlists: Rc<dyn Fn(bool)> = {
        let (state, ev_tx, pv) = (state.clone(), ev_tx.clone(), pl_view.clone());
        Rc::new(move |append| {
            if pv.syncing.get() {
                return;
            }
            let (Some(id), Some(fan)) = (state.identity.borrow().clone(), state.fan.borrow().clone()) else { return };
            let cursor = if append { pv.next_cursor.borrow().clone() } else { None };
            if append && cursor.is_none() {
                return;
            }
            pv.syncing.set(true);
            pv.refresh_btn.set_sensitive(false);
            update_playlist_status(&pv);
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                let acc = Account::new(&id);
                let r = acc
                    .playlists(fan.id, cursor.as_deref(), 50)
                    .map(|(p, _)| p)
                    .map_err(|e| format!("{e:#}"));
                let _ = ev_tx.send_blocking(Event::Playlists { page: r, append });
            });
        })
    };
    pl_view.refresh_btn.connect_clicked({ let r = request_playlists.clone(); move |_| r(false) });
    pl_view.more_btn.connect_clicked({ let r = request_playlists.clone(); move |_| r(true) });
    pl_view.view.connect_activate({
        let (pv, load_playlist) = (pl_view.clone(), load_playlist.clone());
        move |_, pos| {
            let Some(obj) = pv.filtered.item(pos).and_downcast::<glib::BoxedAnyObject>() else { return };
            let url = obj.borrow::<PlaylistSummary>().url.clone();
            if !url.is_empty() {
                load_playlist(url);
            }
        }
    });

    // --- Compte : bouton d'en-tête (connexion / déconnexion) et vérification au démarrage
    account_btn.connect_clicked({
        let (state, window, ev_tx) = (state.clone(), window.clone(), ev_tx.clone());
        move |_| {
            if state.identity.borrow().is_none() {
                return show_login(&window, ev_tx.clone());
            }
            let who = state.fan.borrow().as_ref().map(|f| f.username.clone()).unwrap_or_default();
            let d = adw::MessageDialog::builder()
                .transient_for(&window)
                .heading(format!("Connecté en tant que « {who} »"))
                .body("Se déconnecter supprime le cookie enregistré sur cet ordinateur.")
                .build();
            d.add_responses(&[("cancel", "Annuler"), ("logout", "Se déconnecter")]);
            d.set_response_appearance("logout", adw::ResponseAppearance::Destructive);
            d.set_close_response("cancel");
            let ev_tx = ev_tx.clone();
            d.connect_response(None, move |_, r| {
                if r == "logout" {
                    secrets::delete();
                    library::clear();
                    let _ = ev_tx.try_send(Event::NoAccount);
                }
            });
            d.present();
        }
    });
    {
        let ev_tx = ev_tx.clone();
        thread::spawn(move || {
            let ev = match secrets::load() {
                None => Event::NoAccount,
                Some(id) => match Account::new(&id).fan() {
                    Ok((fan, _)) => Event::Account(Ok((fan, id, true))),
                    Err(e) => Event::Account(Err(format!("Session Bandcamp refusée ({e:#}). Reconnecte-toi."))),
                },
            };
            let _ = ev_tx.send_blocking(ev);
        });
    }

    // --- Contrôles de lecture
    let tx: Sender<Cmd> = cmd_tx.clone();
    play_btn.connect_clicked({ let tx = tx.clone(); move |_| { let _ = tx.send(Cmd::Toggle); } });
    next_btn.connect_clicked({ let tx = tx.clone(); move |_| { let _ = tx.send(Cmd::Next); } });
    prev_btn.connect_clicked({ let tx = tx.clone(); move |_| { let _ = tx.send(Cmd::Prev); } });
    shuffle_btn.connect_clicked({ let tx = tx.clone(); move |_| { let _ = tx.send(Cmd::ToggleShuffle); } });
    repeat_btn.connect_clicked({ let tx = tx.clone(); move |_| { let _ = tx.send(Cmd::CycleRepeat); } });

    // Raccourcis clavier : Ctrl+S = shuffle, Ctrl+R = cycler la répétition.
    {
        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Global);
        let mk = |key: gtk::gdk::Key, cmd: Cmd| {
            let tx = cmd_tx.clone();
            gtk::Shortcut::new(
                Some(gtk::KeyvalTrigger::new(key, gtk::gdk::ModifierType::CONTROL_MASK)),
                Some(gtk::CallbackAction::new(move |_, _| {
                    let _ = tx.send(cmd.clone());
                    glib::Propagation::Proceed
                })),
            )
        };
        keys.add_shortcut(mk(gtk::gdk::Key::s, Cmd::ToggleShuffle));
        keys.add_shortcut(mk(gtk::gdk::Key::r, Cmd::CycleRepeat));
        window.add_controller(keys);
    }

    // --- Volume (curseur + mute) : un seul point d'entrée, `value_changed`
    let pre_mute = Rc::new(Cell::new(1.0_f64));
    volume.connect_value_changed({
        let tx = tx.clone();
        let ev_tx = ev_tx.clone();
        let mute_btn = mute_btn.clone();
        let pre_mute = pre_mute.clone();
        move |s| {
            let v = s.value();
            if v > 0.001 {
                pre_mute.set(v);
            }
            mute_btn.set_icon_name(volume_icon(v));
            let _ = tx.send(Cmd::Volume(v as f32));
            let _ = ev_tx.try_send(Event::Volume(v)); // pour MPRIS
        }
    });
    mute_btn.connect_clicked({
        let volume = volume.clone();
        let pre_mute = pre_mute.clone();
        move |_| {
            if volume.value() > 0.001 {
                volume.set_value(0.0);
            } else {
                volume.set_value(pre_mute.get());
            }
        }
    });

    // --- Barre de progression : `change_value` ne se déclenche que sur action de
    // l'utilisateur. On temporise (200 ms) pour ne chercher qu'une fois quand on glisse.
    let seeking = Rc::new(Cell::new(false));
    let seek_gen = Rc::new(Cell::new(0_u32));
    progress.connect_change_value({
        let tx = tx.clone();
        let seeking = seeking.clone();
        let seek_gen = seek_gen.clone();
        let elapsed = elapsed.clone();
        move |scale, _, value| {
            let value = value.clamp(0.0, scale.adjustment().upper());
            seeking.set(true);
            elapsed.set_label(&fmt_duration(value));
            let id = seek_gen.get().wrapping_add(1);
            seek_gen.set(id);
            let (tx, seeking, seek_gen) = (tx.clone(), seeking.clone(), seek_gen.clone());
            glib::timeout_add_local_once(Duration::from_millis(200), move || {
                if seek_gen.get() == id {
                    let _ = tx.send(Cmd::Seek(value));
                    seeking.set(false);
                }
            });
            glib::Propagation::Proceed
        }
    });

    // --- Boucle d'événements (+ MPRIS)
    let tracks: Rc<RefCell<Vec<Track>>> = Rc::new(RefCell::new(vec![]));
    let rows: Rc<RefCell<Vec<(adw::ActionRow, gtk::Label)>>> = Rc::new(RefCell::new(vec![]));
    let cur_pos = Rc::new(Cell::new(0.0_f64));
    let now_idx = Rc::new(Cell::new(0_usize));
    let album_art: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    // URL de la page dont l'en-tête affiche actuellement les infos (album ou playlist).
    let header_url = Rc::new(RefCell::new(String::new()));
    let playing = Rc::new(Cell::new(false));
    // Page album/morceau actuellement chargée (vide si playlist) : cible du « + » de l'en-tête.
    let current_page_url = Rc::new(RefCell::new(String::new()));
    // IDs de collecte (wishlist) de l'album affiché, pour le bouton cœur de l'en-tête.
    let current_collect: Rc<RefCell<Option<bandcamp::CollectInfo>>> = Rc::new(RefCell::new(None));
    let current_collect_ev = current_collect.clone();
    // Garde-fou « vue artiste » : une recherche avec le même nom que l'artiste affiché est ignorée.
    let artist_guard = Rc::new(RefCell::new(String::new()));
    // Pré-téléchargement hors ligne déjà lancé cette session ?
    let offline_prefetched = Rc::new(Cell::new(false));

    // --- « + » barre du bas : ajoute le morceau en cours (sa page /track/… si connue,
    // sinon l'album du morceau) à une playlist locale.
    add_now_btn.connect_clicked({
        let (tracks, now_idx, current_page_url, state, ev_tx) =
            (tracks.clone(), now_idx.clone(), current_page_url.clone(), state.clone(), ev_tx.clone());
        move |b| {
            let t = tracks.borrow().get(now_idx.get()).cloned();
            let cp = current_page_url.borrow().clone();
            let url = t
                .as_ref()
                .and_then(|t| t.url.clone().filter(|u| u.starts_with("https://")))
                .or_else(|| t.as_ref().and_then(|t| t.album_url.clone().filter(|u| u.starts_with("https://"))))
                .or_else(|| (!cp.is_empty()).then_some(cp))
                .filter(|u| local::page_kind(u).is_some());
            if let Some(url) = url {
                add_local_popover(b, url, ev_tx.clone(), state.clone()).popup();
            }
        }
    });
    // --- « + » de l'en-tête : ajoute l'album affiché à une playlist locale.
    album_header.add_btn.connect_clicked({
        let (current_page_url, state, ev_tx) = (current_page_url.clone(), state.clone(), ev_tx.clone());
        move |b| {
            let url = current_page_url.borrow().clone();
            if local::page_kind(&url).is_some() {
                add_local_popover(b, url, ev_tx.clone(), state.clone()).popup();
            }
        }
    });

    // --- Recherche dans la file de lecture (lignes filtrées, insensible casse/accents)
    queue_search.connect_search_changed({
        let (tracks, rows) = (tracks.clone(), rows.clone());
        move |s| {
            let q = library::fold(s.text().trim());
            let tr = tracks.borrow();
            for (i, (row, _)) in rows.borrow().iter().enumerate() {
                let Some(t) = tr.get(i) else { continue };
                let hay = library::fold(&format!("{} {} {}", t.title, t.artist, t.album));
                row.set_visible(q.is_empty() || q.split_whitespace().all(|w| hay.contains(w)));
            }
        }
    });

    // --- Onglet Explorer : recherche globale + discover (requêtes en arrière-plan)
    let x_state: Rc<RefCell<(u32, u64)>> = Rc::new(RefCell::new((0, 0))); // (page discover courante, total serveur)
    let request_discover: Rc<dyn Fn(u32, bool)> = {
        let (ev_tx, xv) = (ev_tx.clone(), xv.clone());
        Rc::new(move |page, append| {
            let gi = xv.genre.selected() as usize;
            let si = xv.sort.selected() as usize;
            let ti = xv.time.selected() as usize;
            let p = DiscoverParams {
                genre: GENRES.get(gi).map(|(s, _)| s.to_string()).unwrap_or_else(|| "all".into()),
                sort: SORTS.get(si).map(|(s, _)| s.to_string()).unwrap_or_else(|| "top".into()),
                page,
                tag: xv.tag.text().trim().to_string(),
                window_days: TIME_WINDOWS.get(ti).map(|(d, _)| *d).unwrap_or(0),
            };
            let loc = xv.loc.text().trim().to_string();
            let days = p.window_days;
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                // Filtres lieu/période appliqués côté client (le serveur ignore `l=`,
                // et `w` n'accepte que 0/90/365) : si actifs, on balaie plusieurs pages.
                let filtering = !loc.trim().is_empty() || days > 0;
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
                let mut rows: Vec<XRow> = vec![];
                let mut total = 0u64;
                let mut fetched = 0u32;
                let mut err = None;
                loop {
                    let mut pp = p.clone();
                    pp.page = page + fetched;
                    match discover::discover(&pp) {
                        Ok(pg) => {
                            total = pg.total;
                            rows.extend(
                                pg.items.iter().filter(|it| discover::item_matches(it, &loc, days, now)).map(xrow_from_discover),
                            );
                        }
                        Err(e) => {
                            err = Some(e);
                            break;
                        }
                    }
                    fetched += 1;
                    if !filtering || fetched >= MAX_AUTO_PAGES || rows.len() >= 45 {
                        break;
                    }
                }
                let next = page + fetched; // prochaine page à charger avec « Charger plus »
                let result = match err {
                    Some(e) => Err(format!("{e:#}")),
                    None => Ok((rows, total)),
                };
                let _ = ev_tx.send_blocking(Event::Explorer {
                    mode: XMode::Discover,
                    page: next,
                    result,
                    append,
                });
            });
        })
    };
    let request_search: Rc<dyn Fn(String)> = {
        let ev_tx = ev_tx.clone();
        Rc::new(move |q: String| {
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                let r = discover::search(&q, "").map(|hits| {
                    let rows: Vec<XRow> = hits
                        .into_iter()
                        .map(|h| XRow {
                            title: h.name,
                            sub: format!("{} · {}", h.band, discover::kind_label(h.kind)),
                            url: h.url,
                            art: h.art_url,
                            kind: h.kind,
                        })
                        .collect();
                    let total = rows.len() as u64;
                    (rows, total)
                });
                let _ = ev_tx.send_blocking(Event::Explorer {
                    mode: XMode::Search,
                    page: 0,
                    result: r.map_err(|e| format!("{e:#}")),
                    append: false,
                });
            });
        })
    };
    // Artiste : liste de ses sorties (grille #music-grid : /album/ + /track/).
    let request_artist: Rc<dyn Fn(String, String)> = {
        let ev_tx = ev_tx.clone();
        Rc::new(move |url: String, name: String| {
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                eprintln!("[explorer] request_artist url={url:?} nom={name:?}");
                let r = discover::artist_albums(&url, &name).map(|hits| {
                    let rows: Vec<XRow> = hits
                        .into_iter()
                        .map(|h| XRow {
                            title: h.name,
                            sub: format!("{} · {}", h.band, discover::kind_label(h.kind)),
                            url: h.url,
                            art: h.art_url,
                            kind: h.kind,
                        })
                        .collect();
                    let total = rows.len() as u64;
                    (rows, total)
                });
                match &r {
                    Ok((rows, total)) => eprintln!("[explorer] artist_albums OK : {} ligne(s), total {total}", rows.len()),
                    Err(e) => eprintln!("[explorer] artist_albums ERREUR : {e:#}"),
                }
                let _ = ev_tx.send_blocking(Event::Explorer {
                    mode: XMode::Search,
                    page: 0,
                    result: r.map_err(|e| format!("{e:#}")),
                    append: false,
                });
            });
        })
    };
    // Recherche : debounce 300 ms ; champ vide = retour au discover.
    let search_gen = Rc::new(Cell::new(0_u32));
    xv.search.connect_search_changed({
        let (search_gen, request_search, request_discover, artist_guard) =
            (search_gen.clone(), request_search.clone(), request_discover.clone(), artist_guard.clone());
        move |s| {
            let id = search_gen.get().wrapping_add(1);
            search_gen.set(id);
            let text = s.text().to_string();
            let (rs, rd, gen, guard) =
                (request_search.clone(), request_discover.clone(), search_gen.clone(), artist_guard.clone());
            glib::timeout_add_local_once(Duration::from_millis(300), move || {
                if gen.get() == id {
                    // Vue artiste en cours : une recherche avec le même nom est ignorée.
                    let g = guard.borrow().clone();
                    if !g.is_empty() && bcplayer::library::fold(&text) == bcplayer::library::fold(&g) {
                        *guard.borrow_mut() = String::new();
                    } else if text.trim().is_empty() {
                        *guard.borrow_mut() = String::new();
                        rd(0, false);
                    } else {
                        *guard.borrow_mut() = String::new();
                        rs(text);
                    }
                }
            });
        }
    });
    // Filtres discover : combos = relance page 0 ; champs texte = Entrée ; bouton refresh.
    for combo in [&xv.genre, &xv.sort, &xv.time] {
        combo.connect_notify_local(Some("selected"), {
            let rd = request_discover.clone();
            move |_, _| rd(0, false)
        });
    }
    xv.tag.connect_activate({ let rd = request_discover.clone(); move |_| rd(0, false) });
    xv.loc.connect_activate({ let rd = request_discover.clone(); move |_| rd(0, false) });
    for e in [&xv.tag, &xv.loc] {
        // Changement de texte (même sans Entrée) : relance avec debounce 500 ms.
        let gen = Rc::new(Cell::new(0_u32));
        e.connect_changed({
            let (rd, gen) = (request_discover.clone(), gen.clone());
            move |_| {
                let id = gen.get().wrapping_add(1);
                gen.set(id);
                let (rd, gen) = (rd.clone(), gen.clone());
                glib::timeout_add_local_once(Duration::from_millis(500), move || {
                    if gen.get() == id {
                        rd(0, false);
                    }
                });
            }
        });
    }
    xv.refresh_btn.connect_clicked({ let rd = request_discover.clone(); move |_| rd(0, false) });
    xv.more_btn.connect_clicked({
        let (rd, x_state) = (request_discover.clone(), x_state.clone());
        move |_| {
            // x_state contient la prochaine page non lue (peut être > page demandée
            // si des filtres ont forcé le balayage de plusieurs pages).
            let (page, _) = *x_state.borrow();
            rd(page, true);
        }
    });
    // Clic sur une ligne : album/morceau -> lecture ; artiste -> liste de ses sorties.
    xv.view.connect_activate({
        let (xv, load_url, request_artist, search_gen, artist_guard) =
            (xv.clone(), load_url.clone(), request_artist.clone(), search_gen.clone(), artist_guard.clone());
        move |_, pos| {
            let Some(obj) = xv.store.item(pos).and_downcast::<glib::BoxedAnyObject>() else { return };
            let row = obj.borrow::<XRow>();
            eprintln!("[explorer] activation pos={pos} kind={} titre={:?} url={:?}", row.kind, row.title, row.url);
            if row.kind == 'b' {
                // Artiste : affiche ses albums. Le set_text émet search-changed (debounce
                // programmé) : on bump la génération + garde-fou pour garder la vue artiste.
                let q = row.title.clone();
                let url = row.url.clone();
                *artist_guard.borrow_mut() = q.clone();
                xv.search.set_text(&q);
                search_gen.set(search_gen.get().wrapping_add(1));
                xv.status.set_label(&format!("Albums de {q}…"));
                eprintln!("[explorer] clic artiste -> request_artist url={url:?} nom={q:?}");
                request_artist(url, q);
            } else if !row.url.is_empty() {
                load_url(row.url.clone());
            }
        }
    });
    request_discover(0, false);

    // Clic sur le nom de l'artiste (en-tête du lecteur) -> onglet Explorer avec ses albums.
    album_header.artist.connect_clicked({
        let artist_btn = album_header.artist.clone();
        let (view_stack, xv, request_artist, search_gen, current_page_url, header_url, artist_guard) = (
            view_stack.clone(),
            xv.clone(),
            request_artist.clone(),
            search_gen.clone(),
            current_page_url.clone(),
            header_url.clone(),
            artist_guard.clone(),
        );
        move |_| {
            let name = artist_btn.label().map(|s| s.to_string()).unwrap_or_default();
            if name.trim().is_empty() {
                return;
            }
            // URL de la page affichée (en-tête), sinon page chargée : racine = domaine de l'artiste.
            let page = {
                let h = header_url.borrow().clone();
                if h.is_empty() { current_page_url.borrow().clone() } else { h }
            };
            if page.is_empty() {
                return;
            }
            let url = bandcamp::origin_of(&page);
            eprintln!("[lecteur] clic artiste name={name:?} page={page:?} -> url={url:?}");
            view_stack.set_visible_child_name("explorer");
            *artist_guard.borrow_mut() = name.clone();
            xv.search.set_text(&name);
            // Annule le debounce de recherche déclenché par le set_text.
            search_gen.set(search_gen.get().wrapping_add(1));
            xv.status.set_label(&format!("Albums de {name}…"));
            request_artist(url, name);
        }
    });

    // --- Téléchargement de l'album affiché en mp3 (hors ligne), dossier au choix
    let downloading = Rc::new(Cell::new(false));
    album_header.dl_btn.connect_clicked({
        let (current_page_url, state, ev_tx, window, downloading) =
            (current_page_url.clone(), state.clone(), ev_tx.clone(), window.clone(), downloading.clone());
        move |_| {
            if downloading.get() {
                return; // un téléchargement est déjà en cours
            }
            let url = current_page_url.borrow().clone();
            if local::page_kind(&url).is_none() {
                return;
            }
            let root = bcplayer::config::download_dir();
            let dlg = gtk::FileDialog::builder()
                .title("Dossier de téléchargement (mp3)")
                .modal(true)
                .initial_folder(&gtk::gio::File::for_path(&root))
                .build();
            let (ev_tx, state, downloading) = (ev_tx.clone(), state.clone(), downloading.clone());
            dlg.select_folder(Some(&window), None::<&gtk::gio::Cancellable>, move |res| {
                let Ok(file) = res else { return };
                let Some(dest) = file.path() else { return };
                downloading.set(true);
                let identity = state.identity.borrow().clone();
                let ev_tx2 = ev_tx.clone();
                thread::spawn(move || {
                    let r = (|| -> anyhow::Result<String> {
                        let album = bandcamp::fetch_album_auth(&url, identity.as_deref())?;
                        let dir = offline::download_album(&album, &dest, identity.as_deref())?;
                        Ok(format!("« {} » téléchargé : {} ({} piste(s) mp3)", album.info.title, dir.display(), album.tracks.len()))
                    })();
                    let _ = ev_tx2.send_blocking(Event::Toast(r.map_err(|e| format!("{e:#}"))));
                });
            });
        }
    });

    // Wishlist : ajoute l'album affiché au compte connecté (POST /collect_item_cb).
    album_header.wish_btn.connect_clicked({
        let (current_collect, state, ev_tx, header_url) =
            (current_collect.clone(), state.clone(), ev_tx.clone(), header_url.clone());
        move |_| {
            let (Some(id), Some(fan)) = (state.identity.borrow().clone(), state.fan.borrow().clone()) else { return };
            let Some(c) = current_collect.borrow().clone() else { return };
            // Page Bandcamp affichée : sert à récolter le crumb (js-crumbs-data) et à poster
            // vers la bonne origine (sous-domaine artiste).
            let page = {
                let h = header_url.borrow().clone();
                if h.is_empty() { "https://bandcamp.com/".to_string() } else { h }
            };
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                let r: std::result::Result<String, String> =
                    match bandcamp::wishlist_set(&id, &page, fan.id, c.item_id, &c.item_type, c.band_id, true) {
                        Ok(true) => Ok("Album ajouté à la wishlist.".to_string()),
                        Ok(false) => Err("Bandcamp a refusé (ok=false)".to_string()),
                        Err(e) => Err(format!("{e:#}")),
                    };
                let _ = ev_tx.send_blocking(Event::Toast(r));
            });
        }
    });

    // Dossier de téléchargement mp3 par défaut : enregistré dans ~/.config/bcplayer/config.json.
    album_header.dir_btn.connect_clicked({
        let (ev_tx, window) = (ev_tx.clone(), window.clone());
        move |_| {
            let current = bcplayer::config::download_dir();
            let dlg = gtk::FileDialog::builder()
                .title("Dossier de téléchargement mp3 par défaut")
                .modal(true)
                .initial_folder(&gtk::gio::File::for_path(&current))
                .build();
            let ev_tx = ev_tx.clone();
            dlg.select_folder(Some(&window), None::<&gtk::gio::Cancellable>, move |res| {
                let Ok(file) = res else { return };
                let Some(p) = file.path() else { return };
                let msg = match bcplayer::config::set_download_dir(&p) {
                    Ok(()) => Ok(format!("Dossier de téléchargement par défaut : {}", p.display())),
                    Err(e) => Err(format!("Erreur : {e:#}")),
                };
                let _ = ev_tx.send_blocking(Event::Toast(msg));
            });
        }
    });

    let window_ev = window.clone();
    let ev_tx_loop = ev_tx.clone();
    glib::spawn_future_local(async move {
        // MPRIS : facultatif, l'appli fonctionne sans (pas de bus de session, etc.).
        let mpris = match MprisPlayer::builder(APP_ID)
            .identity("Bandcamp Player")
            .desktop_entry(APP_ID)
            .can_play(true)
            .can_pause(true)
            .can_seek(true)
            .can_control(true)
            .build()
            .await
        {
            Ok(p) => {
                p.connect_play_pause({ let tx = tx.clone(); move |_| { let _ = tx.send(Cmd::Toggle); } });
                p.connect_play({
                    let (tx, playing) = (tx.clone(), playing.clone());
                    move |_| { if !playing.get() { let _ = tx.send(Cmd::Toggle); } }
                });
                p.connect_pause({
                    let (tx, playing) = (tx.clone(), playing.clone());
                    move |_| { if playing.get() { let _ = tx.send(Cmd::Toggle); } }
                });
                p.connect_stop({ let tx = tx.clone(); move |_| { let _ = tx.send(Cmd::Stop); } });
                p.connect_next({ let tx = tx.clone(); move |_| { let _ = tx.send(Cmd::Next); } });
                p.connect_previous({ let tx = tx.clone(); move |_| { let _ = tx.send(Cmd::Prev); } });
                p.connect_seek({
                    let (tx, cur_pos) = (tx.clone(), cur_pos.clone());
                    move |_, offset| {
                        let target = cur_pos.get() + offset.as_micros() as f64 / 1_000_000.0;
                        let _ = tx.send(Cmd::Seek(target.max(0.0)));
                    }
                });
                p.connect_set_position({
                    let tx = tx.clone();
                    move |_, _id, pos| {
                        let _ = tx.send(Cmd::Seek((pos.as_micros() as f64 / 1_000_000.0).max(0.0)));
                    }
                });
                p.connect_set_volume({
                    let volume = volume.clone();
                    move |_, v| volume.set_value(v.clamp(0.0, 1.0))
                });
                // L'applet/bureau peut changer shuffle/répétition : on reflète dans le lecteur.
                p.connect_set_shuffle({
                    let tx = tx.clone();
                    move |_, on| { let _ = tx.send(Cmd::SetShuffle(on)); }
                });
                p.connect_set_loop_status({
                    let tx = tx.clone();
                    move |_, ls| {
                        let r = match ls {
                            LoopStatus::None => RepeatMode::Off,
                            LoopStatus::Track => RepeatMode::One,
                            LoopStatus::Playlist => RepeatMode::All,
                        };
                        let _ = tx.send(Cmd::SetRepeat(r));
                    }
                });
                glib::spawn_future_local(p.run());
                Some(p)
            }
            Err(e) => {
                eprintln!("MPRIS indisponible : {e}");
                None
            }
        };

        while let Ok(ev) = ev_rx.recv().await {
            match ev {
                Event::Tracks(Ok(album)) => {
                    let Album { info, tracks: new_tracks } = album;
                    *current_collect_ev.borrow_mut() = info.collect.clone();
                    album_header.wish_btn.set_sensitive(state.identity.borrow().is_some() && info.collect.is_some());
                    set_album(&album_header, &info, &covers);
                    *header_url.borrow_mut() = info.url.clone();
                    // Page album/morceau chargée (vide si playlist) : active le « + » de l'en-tête.
                    *current_page_url.borrow_mut() = local::page_kind(&info.url).map(|_| info.url.clone()).unwrap_or_default();
                    album_header.add_btn.set_sensitive(!current_page_url.borrow().is_empty());
                    album_header.dl_btn.set_sensitive(!current_page_url.borrow().is_empty());
                    covers.show(&now_cover, info.art_url.as_deref());
                    *album_art.borrow_mut() = info.art_url.clone();
                    load_btn.set_sensitive(true);
                    view_stack.set_visible_child_name("player");
                    while let Some(child) = list.first_child() {
                        list.remove(&child);
                    }
                    rows.borrow_mut().clear();
                    for (i, t) in new_tracks.iter().enumerate() {
                        let subtitle = if t.album.is_empty() {
                            format!("{} · {}", t.artist, fmt_duration(t.duration_secs))
                        } else {
                            format!("{} — {} · {}", t.artist, t.album, fmt_duration(t.duration_secs))
                        };
                        let row = adw::ActionRow::builder()
                            .title(glib::markup_escape_text(&t.title))
                            .subtitle(glib::markup_escape_text(&subtitle))
                            .activatable(true)
                            .build();
                        let num = gtk::Label::new(Some(&t.number.to_string()));
                        num.add_css_class("dim-label");
                        num.set_width_chars(3);
                        row.add_prefix(&num);
                        let tx = tx.clone();
                        row.connect_activated(move |_| { let _ = tx.send(Cmd::Play(i)); });
                        list.append(&row);
                        rows.borrow_mut().push((row, num));
                    }
                    *tracks.borrow_mut() = new_tracks.clone();
                    // Pré-chargement des infos d'album des premières pistes distinctes (lecture de playlist).
                    {
                        let identity = state.identity.borrow().clone();
                        let mut seen: HashSet<String> = HashSet::new();
                        for t in &new_tracks {
                            if let Some(au) = &t.album_url {
                                if seen.insert(au.clone()) {
                                    infocache::prefetch(au, identity.as_deref());
                                }
                                if seen.len() >= 3 {
                                    break;
                                }
                            }
                        }
                    }
                    let _ = tx.send(Cmd::Load(new_tracks));
                }
                Event::Tracks(Err(msg)) => {
                    load_btn.set_sensitive(true);
                    toasts.add_toast(adw::Toast::new(&msg));
                }
                Event::Now(idx) => {
                    now_idx.set(idx);
                    let tr = tracks.borrow();
                    for (j, (_, num)) in rows.borrow().iter().enumerate() {
                        if let Some(t) = tr.get(j) {
                            if j == idx { num.set_label("▶"); } else { num.set_label(&t.number.to_string()); }
                        }
                    }
                    playing.set(true);
                    cur_pos.set(0.0);
                    play_btn.set_icon_name("media-playback-pause-symbolic");
                    if let Some(t) = tr.get(idx) {
                        now_title.set_label(&t.title);
                        now_sub.set_label(&format!("{} — {}", t.artist, t.album));
                        // Pochette de la piste en cours (dans une playlist, elle peut différer de l'album).
                        let art = t.art_url.clone().or_else(|| album_art.borrow().clone());
                        covers.show(&now_cover, art.as_deref());
                        // En lecture de playlist, l'en-tête reprend les infos complètes de l'album
                        // de la piste en cours (date de sortie, tags, à propos, crédits, lien),
                        // comme en lecture d'album direct.
                        if let Some(au) = t.album_url.clone() {
                            if au != *header_url.borrow() {
                                *header_url.borrow_mut() = au.clone();
                                let identity = state.identity.borrow().clone();
                                let ev_tx = ev_tx_loop.clone();
                                thread::spawn(move || {
                                    // Cache disque : instantané si déjà vu, sinon réseau + mise en cache.
                                    let r = infocache::album_info(&au, identity.as_deref())
                                        .map_err(|e| format!("{e:#}"));
                                    let _ = ev_tx.send_blocking(Event::AlbumInfo { url: au, result: r });
                                });
                            }
                        }
                        // Pré-chargement des infos de l'album de la piste suivante (cache disque).
                        if let Some(nt) = tr.get(idx + 1) {
                            if let Some(nau) = nt.album_url.clone() {
                                infocache::prefetch(&nau, state.identity.borrow().as_deref());
                            }
                        }
                        progress.set_range(0.0, t.duration_secs.max(1.0));
                        progress.set_value(0.0);
                        elapsed.set_label("0:00");
                        total.set_label(&fmt_duration(t.duration_secs));
                        if let Some(m) = &mpris {
                            let mut md = Metadata::builder()
                                .title(t.title.clone())
                                .artist([t.artist.clone()])
                                .album(t.album.clone())
                                .length(micros(t.duration_secs));
                            if let Ok(id) = TrackId::try_from(format!("/io/github/bcplayer/track/{idx}")) {
                                md = md.trackid(id);
                            }
                            if let Some(u) = t.art_url.clone().or_else(|| album_art.borrow().clone()) {
                                md = md.art_url(u);
                            }
                            let _ = m.set_metadata(md.build()).await;
                            m.set_position(Time::ZERO);
                            let _ = m.set_can_go_previous(idx > 0).await;
                            let _ = m.set_can_go_next(idx + 1 < tr.len()).await;
                            let _ = m.set_playback_status(PlaybackStatus::Playing).await;
                        }
                    }
                }
                Event::Paused(p) => {
                    playing.set(!p);
                    play_btn.set_icon_name(if p { "media-playback-start-symbolic" } else { "media-playback-pause-symbolic" });
                    if let Some(m) = &mpris {
                        let _ = m.set_playback_status(if p { PlaybackStatus::Paused } else { PlaybackStatus::Playing }).await;
                    }
                }
                Event::Position(p) => {
                    cur_pos.set(p);
                    if !seeking.get() {
                        progress.set_value(p);
                        elapsed.set_label(&fmt_duration(p));
                    }
                    if let Some(m) = &mpris {
                        m.set_position(micros(p)); // pas de signal : les clients interrogent la position
                    }
                }
                Event::Seeked(p) => {
                    cur_pos.set(p);
                    progress.set_value(p);
                    elapsed.set_label(&fmt_duration(p));
                    if let Some(m) = &mpris {
                        let _ = m.seeked(micros(p)).await;
                    }
                }
                Event::Volume(v) => {
                    if let Some(m) = &mpris {
                        let _ = m.set_volume(v).await;
                    }
                }
                Event::Modes(shuffle, repeat) => {
                    shuffle_btn.set_active(shuffle);
                    repeat_btn.set_active(repeat != RepeatMode::Off);
                    repeat_btn.set_icon_name(match repeat {
                        RepeatMode::One => "media-playlist-repeat-song-symbolic",
                        _ => "media-playlist-repeat-symbolic",
                    });
                    repeat_btn.set_tooltip_text(Some(&format!("{} (Ctrl+R)", repeat.label())));
                    if let Some(m) = &mpris {
                        let _ = m.set_shuffle(shuffle).await;
                        let _ = m
                            .set_loop_status(match repeat {
                                RepeatMode::Off => LoopStatus::None,
                                RepeatMode::All => LoopStatus::Playlist,
                                RepeatMode::One => LoopStatus::Track,
                            })
                            .await;
                    }
                }
                Event::Ended => {
                    playing.set(false);
                    cur_pos.set(0.0);
                    play_btn.set_icon_name("media-playback-start-symbolic");
                    now_sub.set_label("Lecture terminée");
                    progress.set_value(0.0);
                    elapsed.set_label("0:00");
                    if let Some(m) = &mpris {
                        let _ = m.set_playback_status(PlaybackStatus::Stopped).await;
                    }
                }
                Event::Error(msg) => {
                    toasts.add_toast(adw::Toast::new(&msg));
                }
                Event::ShowLogin => show_login(&window_ev, ev_tx_loop.clone()),
                Event::NoAccount => {
                    *state.identity.borrow_mut() = None;
                    *state.fan.borrow_mut() = None;
                    album_header.wish_btn.set_sensitive(false);
                    for lv in [&col_view, &wish_view] {
                        lv.store.remove_all();
                        lv.syncing.set(false);
                        lv.root.set_visible_child_name("login");
                        update_status(lv);
                    }
                    pl_view.store.remove_all();
                    pl_view.syncing.set(false);
                    *pl_view.next_cursor.borrow_mut() = None;
                    pl_view.more_btn.set_visible(false);
                    pl_view.root.set_visible_child_name("login");
                    update_playlist_status(&pl_view);
                    account_btn.set_tooltip_text(Some("Se connecter à Bandcamp"));
                }
                Event::Account(Ok((fan, id, _persist))) => {
                    account_btn.set_tooltip_text(Some(&format!("Connecté : {}", fan.username)));
                    toasts.add_toast(adw::Toast::new(&format!("Connecté en tant que « {} »", fan.username)));
                    *state.identity.borrow_mut() = Some(id);
                    *state.fan.borrow_mut() = Some(fan);
                    for lv in [&col_view, &wish_view] {
                        lv.store.remove_all();
                        lv.root.set_visible_child_name("content");
                        request(lv.kind, false);
                    }
                    pl_view.store.remove_all();
                    pl_view.root.set_visible_child_name("content");
                    request_playlists(false);
                    album_header.wish_btn.set_sensitive(current_collect_ev.borrow().is_some());
                }
                Event::Account(Err(msg)) => {
                    toasts.add_toast(adw::Toast::new(&msg));
                }
                Event::ListMsg { kind, msg } => {
                    // Message tardif d'une session déjà fermée : on l'ignore.
                    if state.identity.borrow().is_none() {
                        continue;
                    }
                    let lv = if kind == ListKind::Collection { &col_view } else { &wish_view };
                    let wrap = |items: Vec<Item>| items.into_iter().map(glib::BoxedAnyObject::new).collect::<Vec<_>>();
                    match msg {
                        Msg::Replace(items) => lv.store.splice(0, lv.store.n_items(), &wrap(items)),
                        Msg::Insert { at, items } => {
                            let at = (at as u32).min(lv.store.n_items());
                            lv.store.splice(at, 0, &wrap(items));
                        }
                    }
                    update_status(lv);
                }
                Event::SyncDone { kind, result } => {
                    let lv = if kind == ListKind::Collection { &col_view } else { &wish_view };
                    lv.syncing.set(false);
                    lv.refresh_btn.set_sensitive(true);
                    update_status(lv);
                    match result {
                        Err(msg) => toasts.add_toast(adw::Toast::new(&msg)),
                        Ok(()) => {
                            // Cache hors ligne : après une synchro réussie, pré-télécharge en
                            // arrière-plan les infos d'album + pochettes (une fois par session).
                            if !offline_prefetched.replace(true) {
                                if let (Some(id), Some(fan)) = (state.identity.borrow().clone(), state.fan.borrow().clone()) {
                                    thread::spawn(move || {
                                        let _ = library::prefetch_offline(Some(&id), fan.id, 100);
                                    });
                                }
                            }
                        }
                    }
                }
                Event::AlbumInfo { url, result } => {
                    // Une autre piste est passée entre-temps : on ignore.
                    if url != *header_url.borrow() {
                        continue;
                    }
                    match result {
                        Ok(info) => {
                            *current_collect_ev.borrow_mut() = info.collect.clone();
                            album_header.wish_btn.set_sensitive(state.identity.borrow().is_some() && info.collect.is_some());
                            set_album(&album_header, &info, &covers);
                        }
                        Err(msg) => toasts.add_toast(adw::Toast::new(&msg)),
                    }
                }
                Event::Playlists { page, append } => {
                    // Message tardif d'une session déjà fermée : on l'ignore.
                    if state.identity.borrow().is_none() {
                        continue;
                    }
                    match page {
                        Ok(p) => {
                            let items: Vec<glib::BoxedAnyObject> =
                                p.items.clone().into_iter().map(glib::BoxedAnyObject::new).collect();
                            if append {
                                let at = pl_view.store.n_items();
                                pl_view.store.splice(at, 0, &items);
                            } else {
                                pl_view.store.splice(0, pl_view.store.n_items(), &items);
                            }
                            *pl_view.next_cursor.borrow_mut() = p.next_cursor.clone();
                            pl_view.more_btn.set_visible(p.next_cursor.is_some());
                        }
                        Err(msg) => toasts.add_toast(adw::Toast::new(&msg)),
                    }
                    pl_view.syncing.set(false);
                    pl_view.refresh_btn.set_sensitive(true);
                    update_playlist_status(&pl_view);
                }
                Event::Toast(result) => {
                    downloading.set(false);
                    let msg = match result {
                        Ok(m) => m,
                        Err(m) => format!("Erreur : {m}"),
                    };
                    toasts.add_toast(adw::Toast::new(&msg));
                }
                Event::Explorer { mode, page, result, append } => {
                    eprintln!("[explorer] événement mode={mode:?} page={page} append={append} résultat={}", match &result { Ok((r, t)) => format!("OK {} ligne(s), total {t}", r.len()), Err(e) => format!("ERREUR {e}") });
                    // Mise à jour différée à l'idle : évite de modifier la vue pendant la
                    // présentation d'une frame (warning Gdk « discarded frame » au changement d'onglet).
                    let (xv, x_state, toasts) = (xv.clone(), x_state.clone(), toasts.clone());
                    glib::idle_add_local_once(move || {
                        xv.filters.set_visible(mode == XMode::Discover);
                        match result {
                            Ok((rows, total)) => {
                                let wrap = |items: Vec<XRow>| items.into_iter().map(glib::BoxedAnyObject::new).collect::<Vec<_>>();
                                if append {
                                    let at = xv.store.n_items();
                                    xv.store.splice(at, 0, &wrap(rows));
                                } else {
                                    xv.store.splice(0, xv.store.n_items(), &wrap(rows));
                                }
                                *x_state.borrow_mut() = (page, total);
                                let n = xv.store.n_items();
                                xv.status.set_label(&match mode {
                                    XMode::Search => format!("{n} résultat(s)"),
                                    XMode::Discover => format!("{n} affiché(s) sur {total}"),
                                });
                                xv.more_btn.set_visible(mode == XMode::Discover && (n as u64) < total);
                            }
                            Err(msg) => {
                                xv.status.set_label(&format!("Erreur : {msg}"));
                                toasts.add_toast(adw::Toast::new(&msg));
                            }
                        }
                    });
                }
                Event::Local(result) => {
                    rebuild_local();
                    let msg = match result {
                        Ok(m) => m,
                        Err(m) => format!("Erreur : {m}"),
                    };
                    toasts.add_toast(adw::Toast::new(&msg));
                }
                Event::Cover(url, bytes) => covers.arrived(url, bytes),
            }
        }
    });

    window.present();
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run()
}
