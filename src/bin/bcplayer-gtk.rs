//! Interface GTK4 / libadwaita + MPRIS.
//!
//! Le `Player` (rodio) n'est pas `Send` : il vit dans un thread audio dédié.
//! L'UI lui envoie des `Cmd` et reçoit des `Event` via des canaux, ce qui
//! garde la fenêtre fluide pendant les téléchargements.
//! MPRIS (touches multimédia, applet du bureau) passe par la même boucle d'événements.

use adw::prelude::*;
use bcplayer::account::{Account, Fan, FanPlaylist, Item, ListKind};
use bcplayer::bandcamp::{self, Album, AlbumInfo, Track};
use bcplayer::player::Player;
use bcplayer::library::{self, Msg};
use bcplayer::playlists::{self, Entry as PlaylistEntry, Playlist};
use bcplayer::{covers, secrets};
use gtk::glib;
use mpris_server::{Metadata, PlaybackStatus, Player as MprisPlayer, Time, TrackId};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const APP_ID: &str = "io.github.bcplayer";

enum Cmd {
    Load(Vec<Track>),
    Play(usize),
    Toggle,
    Stop,
    Next,
    Prev,
    Seek(f64),
    Volume(f32),
}

enum Event {
    Tracks(Result<Album, String>),
    Now(usize),
    Paused(bool),
    Position(f64),
    Seeked(f64),
    Volume(f64),
    Ended,
    Error(String),
    /// Compte vérifié : identité + cookie (gardé en mémoire pour les requêtes).
    Account(Result<(Fan, String), String>),
    /// Aucun cookie enregistré au démarrage.
    NoAccount,
    /// Mise à jour d'une liste (cache, nouveautés…), voir `library::sync`.
    ListMsg { kind: ListKind, msg: Msg },
    SyncDone { kind: ListKind, result: Result<(), String> },
    /// File construite depuis une playlist : (piste, page source, pochette) + éléments en échec.
    PlaylistTracks { name: String, tracks: Vec<(Track, String, Option<String>)>, failed: Vec<String> },
    /// Playlists du compte Bandcamp (chargées à la demande).
    BandcampPlaylists(Result<Vec<FanPlaylist>, String>),
    Cover(String, Vec<u8>),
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
                            if player.next()? {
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
                    }
                    Ok(())
                })();
                if let Err(e) = res {
                    send(Event::Error(format!("{e:#}")));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if player.finished() {
                    // Enchaînement automatique des pistes.
                    match player.next() {
                        Ok(true) => send(Event::Now(player.current_index())),
                        Ok(false) => {
                            player.stop();
                            send(Event::Ended);
                        }
                        Err(e) => {
                            player.stop(); // évite de rejouer l'erreur en boucle
                            send(Event::Error(format!("{e:#}")));
                        }
                    }
                } else if player.has_sink() && !player.is_paused() {
                    send(Event::Position(player.position()));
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
const MAX_TEXTURES: usize = 150;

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

fn build_list_page(kind: ListKind, covers: Rc<CoverCache>, on_login: impl Fn() + 'static, ctx: Rc<UiCtx>) -> Rc<ListView> {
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
    // Accès au modèle depuis les lignes recyclées (voir le bouton « ajouter à une playlist »).
    let model_slot: Rc<RefCell<Option<gtk::SelectionModel>>> = Rc::new(RefCell::new(None));

    // Lignes : pochette | titre + artiste | icône lecture
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup({
        let ctx = ctx.clone();
        let model_slot = model_slot.clone();
        move |_, item| {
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
            let add = gtk::Button::from_icon_name("list-add-symbolic");
            add.add_css_class("flat");
            add.set_valign(gtk::Align::Center);
            add.set_tooltip_text(Some("Ajouter à une playlist"));
            add.connect_clicked({
                let ctx = ctx.clone();
                let model_slot = model_slot.clone();
                move |btn| {
                    let Ok(pos) = btn.widget_name().parse::<u32>() else { return };
                    let Some(model) = model_slot.borrow().clone() else { return };
                    let Some(obj) = model.item(pos).and_downcast::<glib::BoxedAnyObject>() else { return };
                    let entry = {
                        let it = obj.borrow::<Item>();
                        PlaylistEntry::from_item(&it, now_secs())
                    };
                    match entry {
                        Some(e) => add_to_playlist_dialog(&ctx, e),
                        None => toast(&ctx.toasts, "Cet élément n'a pas de lien de page Bandcamp"),
                    }
                }
            });
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.set_margin_top(6);
            row.set_margin_bottom(6);
            row.set_margin_start(10);
            row.set_margin_end(12);
            row.append(&img);
            row.append(&txt);
            row.append(&play);
            row.append(&add);
            item.set_child(Some(&row));
        }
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
            // Les lignes sont recyclées : le bouton connaît sa position dans la liste.
            if let Some(add) = img.next_sibling().and_downcast::<gtk::Box>().and_then(|t| t.next_sibling()).and_then(|p| p.next_sibling()).and_downcast::<gtk::Button>() {
                add.set_widget_name(&item.position().to_string());
            }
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
    let sel_model: gtk::SelectionModel = selection.clone().upcast();
    *model_slot.borrow_mut() = Some(sel_model);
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

/// État partagé de l'interface pour les playlists (et les boîtes de dialogue).
struct UiCtx {
    /// Fenêtre principale, tant qu'elle existe (parent des dialogues).
    window: Rc<RefCell<Option<adw::ApplicationWindow>>>,
    toasts: adw::ToastOverlay,
    state: Rc<State>,
    playlists: Rc<RefCell<Vec<Playlist>>>,
    /// Onglet « Playlists », rempli après sa construction.
    tab: RefCell<Option<Rc<PlaylistTab>>>,
    ev_tx: async_channel::Sender<Event>,
}

fn toast(toasts: &adw::ToastOverlay, msg: &str) {
    toasts.add_toast(adw::Toast::new(msg));
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Dialogue modal attaché à la fenêtre principale (si elle existe déjà).
fn message_dialog(ctx: &UiCtx, heading: &str, body: &str) -> adw::MessageDialog {
    let mut b = adw::MessageDialog::builder().heading(heading).body(body);
    if let Some(w) = ctx.window.borrow().clone() {
        b = b.transient_for(&w);
    }
    b.build()
}

/// Enregistre les playlists sur disque ; un échec est signalé sans perdre les données.
fn persist_playlists(ctx: &UiCtx) {
    if let Err(e) = playlists::save_all(&ctx.playlists.borrow()) {
        toast(&ctx.toasts, &format!("Enregistrement des playlists impossible : {e:#}"));
    }
}

fn playlists_create(ctx: &Rc<UiCtx>, name: &str) -> String {
    let id = playlists::create(&mut ctx.playlists.borrow_mut(), name, now_secs());
    persist_playlists(ctx);
    playlists_refresh(ctx);
    toast(&ctx.toasts, &format!("Playlist « {name} » créée"));
    id
}

fn playlists_add_entry(ctx: &Rc<UiCtx>, id: &str, entry: PlaylistEntry) {
    let (added, name) = {
        let mut pls = ctx.playlists.borrow_mut();
        let added = playlists::add_entry(&mut pls, id, entry.clone());
        let name = pls.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
        (added, name)
    };
    if added {
        persist_playlists(ctx);
        playlists_refresh(ctx);
        playlists_refresh_detail(ctx);
        toast(&ctx.toasts, &format!("Ajouté à « {name} »"));
    } else {
        toast(&ctx.toasts, &format!("Déjà présent dans « {name} »"));
    }
}

fn playlists_remove_entry(ctx: &Rc<UiCtx>, id: &str, index: usize) {
    if playlists::remove_entry(&mut ctx.playlists.borrow_mut(), id, index) {
        persist_playlists(ctx);
        playlists_refresh(ctx);
        playlists_refresh_detail(ctx);
    }
}

fn playlists_delete(ctx: &Rc<UiCtx>, id: &str) {
    let name = {
        let mut pls = ctx.playlists.borrow_mut();
        let name = pls.iter().find(|p| p.id == id).map(|p| p.name.clone());
        playlists::delete(&mut pls, id);
        name
    };
    if let Some(name) = name {
        if let Some(tab) = ctx.tab.borrow().clone() {
            if tab.open_id.borrow().as_deref() == Some(id) {
                *tab.open_id.borrow_mut() = None;
            }
        }
        persist_playlists(ctx);
        playlists_refresh(ctx);
        toast(&ctx.toasts, &format!("Playlist « {name} » supprimée"));
    }
}

/// Résout les éléments en pistes (pages retéléchargées, les flux expirent) et renvoie le tout.
fn playlists_play(ctx: &Rc<UiCtx>, name: &str, entries: Vec<PlaylistEntry>) {
    if entries.is_empty() {
        toast(&ctx.toasts, "Cette playlist est vide");
        return;
    }
    let identity = ctx.state.identity.borrow().clone();
    let name = name.to_string();
    let ev_tx = ctx.ev_tx.clone();
    thread::spawn(move || {
        let (tracks, failed) = playlists::resolve_tracks(&entries, identity.as_deref());
        let _ = ev_tx.send_blocking(Event::PlaylistTracks { name, tracks, failed });
    });
}

fn playlists_open(ctx: &Rc<UiCtx>, id: &str) {
    let Some(tab) = ctx.tab.borrow().clone() else { return };
    *tab.open_id.borrow_mut() = Some(id.to_string());
    playlists_refresh_detail(ctx);
    tab.root.set_visible_child_name("detail");
}

fn playlists_refresh(ctx: &Rc<UiCtx>) {
    let Some(tab) = ctx.tab.borrow().clone() else { return };
    let pls = ctx.playlists.borrow();
    while let Some(c) = tab.list_box.first_child() {
        tab.list_box.remove(&c);
    }
    for pl in pls.iter() {
        let row = adw::ActionRow::builder()
            .title(pl.name.as_str())
            .subtitle(format!("{} élément(s)", pl.entries.len()))
            .activatable(true)
            .build();
        let (ctx2, id) = (ctx.clone(), pl.id.clone());
        row.connect_activated(move |_| playlists_open(&ctx2, &id));
        tab.list_box.append(&row);
    }
    let n = pls.len();
    if n == 1 {
        tab.status.set_label("1 playlist");
    } else {
        tab.status.set_label(&format!("{n} playlists"));
    }
    let open_ok = tab.open_id.borrow().as_ref().is_some_and(|id| pls.iter().any(|p| p.id == *id));
    // La page « vide » ne sert qu'avant le premier chargement des playlists Bandcamp.
    let bc_ready = tab.bc_loaded.get();
    tab.root.set_visible_child_name(if open_ok {
        "detail"
    } else if n == 0 && !bc_ready {
        "empty"
    } else {
        "list"
    });
}

/// Charge les playlists du compte Bandcamp (bouton de l'onglet Playlists).
fn bandcamp_load_playlists(ctx: &Rc<UiCtx>) {
    let Some(fan) = ctx.state.fan.borrow().clone() else {
        toast(&ctx.toasts, "Connecte-toi pour voir tes playlists Bandcamp");
        return;
    };
    let identity = ctx.state.identity.borrow().clone().unwrap_or_default();
    let ev_tx = ctx.ev_tx.clone();
    thread::spawn(move || {
        let r = Account::new(&identity).playlists(fan.id).map_err(|e| format!("{e:#}"));
        let _ = ev_tx.send_blocking(Event::BandcampPlaylists(r));
    });
}

fn bandcamp_fill_list(ctx: &Rc<UiCtx>, list: &[FanPlaylist]) {
    let Some(tab) = ctx.tab.borrow().clone() else { return };
    while let Some(c) = tab.bc_box.first_child() {
        tab.bc_box.remove(&c);
    }
    for pl in list.iter() {
        let sub = format!("{} piste(s){}", pl.num_tracks, if pl.is_private { " · privée" } else { "" });
        let row = adw::ActionRow::builder().title(pl.title.as_str()).subtitle(sub.as_str()).activatable(true).build();
        {
            let (ctx2, pl) = (ctx.clone(), pl.clone());
            row.connect_activated(move |_| bandcamp_play_playlist(&ctx2, pl.clone()));
        }
        tab.bc_box.append(&row);
    }
    tab.bc_status.set_label(if list.is_empty() { "Aucune playlist sur ton compte Bandcamp." } else { "" });
    tab.bc_loaded.set(true);
    playlists_refresh(ctx);
}

/// Joue une playlist du compte Bandcamp : page retéléchargée (flux valides), pistes
/// résolues sur leurs albums, puis file envoyée au lecteur comme pour une playlist locale.
fn bandcamp_play_playlist(ctx: &Rc<UiCtx>, pl: FanPlaylist) {
    if pl.num_tracks == 0 {
        toast(&ctx.toasts, "Cette playlist est vide");
        return;
    }
    let identity = ctx.state.identity.borrow().clone();
    let ev_tx = ctx.ev_tx.clone();
    thread::spawn(move || {
        let name = pl.title.clone();
        let r = bandcamp::fetch_fan_playlist(&pl.url, identity.as_deref())
            .map(|page| playlists::resolve_fan_tracks(&page.tracks, identity.as_deref()));
        match r {
            Ok((tracks, failed)) => {
                let _ = ev_tx.send_blocking(Event::PlaylistTracks { name, tracks, failed });
            }
            Err(e) => {
                let _ = ev_tx.send_blocking(Event::Error(format!("{e:#}")));
            }
        }
    });
}

fn playlists_refresh_detail(ctx: &Rc<UiCtx>) {
    let Some(tab) = ctx.tab.borrow().clone() else { return };
    let Some(id) = tab.open_id.borrow().clone() else { return };
    let pls = ctx.playlists.borrow();
    let Some(pl) = pls.iter().find(|p| p.id == id) else { return };
    tab.detail_title.set_label(&pl.name);
    let n = pl.entries.len();
    if n == 1 {
        tab.detail_status.set_label("1 élément");
    } else {
        tab.detail_status.set_label(&format!("{n} éléments"));
    }
    while let Some(c) = tab.detail_box.first_child() {
        tab.detail_box.remove(&c);
    }
    for (i, e) in pl.entries.iter().enumerate() {
        let sub = match e.track_number {
            Some(_) => format!("{} · morceau", e.artist),
            None => format!("{} · album", e.artist),
        };
        let row = adw::ActionRow::builder().title(e.title.as_str()).subtitle(sub.as_str()).activatable(true).build();
        let rm = gtk::Button::from_icon_name("user-trash-symbolic");
        rm.add_css_class("flat");
        rm.set_valign(gtk::Align::Center);
        rm.set_tooltip_text(Some("Retirer de la playlist"));
        {
            let (ctx2, id) = (ctx.clone(), id.clone());
            rm.connect_clicked(move |_| playlists_remove_entry(&ctx2, &id, i));
        }
        row.add_suffix(&rm);
        {
            let (ctx2, e) = (ctx.clone(), e.clone());
            row.connect_activated(move |_| playlists_play(&ctx2, &e.title, vec![e.clone()]));
        }
        tab.detail_box.append(&row);
    }
}

/// Boîte de dialogue « ajouter à une playlist » : liste existante ou création.
fn add_to_playlist_dialog(ctx: &Rc<UiCtx>, entry: PlaylistEntry) {
    let dialog = message_dialog(ctx, "Ajouter à une playlist", "Choisis une playlist existante ou crée-en une.");
    let name_entry = gtk::Entry::builder().placeholder_text("Nom d'une nouvelle playlist…").hexpand(true).build();
    let existing = gtk::ListBox::new();
    existing.add_css_class("boxed-list");
    existing.set_selection_mode(gtk::SelectionMode::None);
    let empty = ctx.playlists.borrow().is_empty();
    for pl in ctx.playlists.borrow().iter() {
        let row = adw::ActionRow::builder()
            .title(pl.name.as_str())
            .subtitle(format!("{} élément(s)", pl.entries.len()))
            .activatable(true)
            .build();
        let (ctx2, id, entry, dialog) = (ctx.clone(), pl.id.clone(), entry.clone(), dialog.clone());
        row.connect_activated(move |_| {
            playlists_add_entry(&ctx2, &id, entry.clone());
            dialog.close();
        });
        existing.append(&row);
    }
    let scrolled = gtk::ScrolledWindow::builder().child(&existing).min_content_height(180).build();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 12);
    if empty {
        let hint = gtk::Label::new(Some("Aucune playlist pour le moment : donne un nom ci-dessous."));
        hint.add_css_class("dim-label");
        col.append(&hint);
    }
    col.append(&scrolled);
    col.append(&name_entry);
    dialog.set_extra_child(Some(&col));
    dialog.add_responses(&[("cancel", "Annuler"), ("ok", "Créer et ajouter")]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");
    {
        let (ctx, entry, name_entry, dlg) = (ctx.clone(), entry, name_entry, dialog.clone());
        dialog.connect_response(None, move |_, resp| {
            if resp != "ok" {
                return;
            }
            let name = name_entry.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            let id = playlists_create(&ctx, &name);
            playlists_add_entry(&ctx, &id, entry.clone());
            dlg.close();
        });
    }
    dialog.present();
}

fn new_playlist_dialog(ctx: &Rc<UiCtx>) {
    let dialog = message_dialog(ctx, "Nouvelle playlist", "Donne un nom à ta playlist.");
    let name_entry = gtk::Entry::builder().placeholder_text("Nom de la playlist").hexpand(true).build();
    dialog.set_extra_child(Some(&name_entry));
    dialog.add_responses(&[("cancel", "Annuler"), ("ok", "Créer")]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");
    {
        let (ctx, name_entry, dlg) = (ctx.clone(), name_entry, dialog.clone());
        dialog.connect_response(None, move |_, resp| {
            if resp != "ok" {
                return;
            }
            let name = name_entry.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            playlists_create(&ctx, &name);
            dlg.close();
        });
    }
    dialog.present();
}

/// L'onglet « Playlists » : liste des playlists + détail de la playlist ouverte.
struct PlaylistTab {
    root: gtk::Stack, // "empty" | "list" | "detail"
    list_box: gtk::ListBox,
    status: gtk::Label,
    /// Section « Sur ton compte Bandcamp » (chargée à la demande).
    bc_box: gtk::ListBox,
    bc_status: gtk::Label,
    bc_loaded: Cell<bool>,
    detail_title: gtk::Label,
    detail_status: gtk::Label,
    detail_box: gtk::ListBox,
    open_id: RefCell<Option<String>>,
}

fn build_playlist_tab(ctx: &Rc<UiCtx>) -> Rc<PlaylistTab> {
    let new_btn = gtk::Button::with_label("Nouvelle playlist");
    new_btn.add_css_class("suggested-action");
    new_btn.add_css_class("pill");
    let status = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    status.set_valign(gtk::Align::Center);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&new_btn);
    top.append(&status);

    let bc_btn = icon_button("view-refresh-symbolic");
    bc_btn.set_tooltip_text(Some("Charger les playlists de ton compte Bandcamp"));
    top.append(&bc_btn);

    let list_box = gtk::ListBox::new();
    list_box.add_css_class("boxed-list");
    list_box.set_selection_mode(gtk::SelectionMode::None);
    let list_scroll = gtk::ScrolledWindow::builder().vexpand(true).child(&list_box).build();
    list_scroll.add_css_class("card");
    let bc_title = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    bc_title.add_css_class("title-4");
    bc_title.set_label("Sur ton compte Bandcamp");
    let bc_status = gtk::Label::builder().xalign(0.0).wrap(true).build();
    bc_status.add_css_class("dim-label");
    bc_status.add_css_class("caption");
    bc_status.set_label("Non chargées (bouton en haut). Elles sont gérées sur bandcamp.com.");
    let bc_box = gtk::ListBox::new();
    bc_box.add_css_class("boxed-list");
    bc_box.set_selection_mode(gtk::SelectionMode::None);
    let bc_scroll = gtk::ScrolledWindow::builder().vexpand(true).child(&bc_box).build();
    bc_scroll.add_css_class("card");
    let list_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    list_col.append(&top);
    list_col.append(&list_scroll);
    list_col.append(&bc_title);
    list_col.append(&bc_status);
    list_col.append(&bc_scroll);
    let list_page = adw::Clamp::builder()
        .maximum_size(720)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .child(&list_col)
        .build();

    let back_btn = icon_button("go-previous-symbolic");
    back_btn.set_tooltip_text(Some("Toutes les playlists"));
    let detail_title = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    detail_title.add_css_class("title-3");
    detail_title.set_valign(gtk::Align::Center);
    let play_all_btn = icon_button("media-playback-start-symbolic");
    play_all_btn.set_tooltip_text(Some("Lire toute la playlist"));
    let delete_btn = icon_button("user-trash-symbolic");
    delete_btn.set_tooltip_text(Some("Supprimer la playlist"));
    let detail_top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    detail_top.append(&back_btn);
    detail_top.append(&detail_title);
    detail_top.append(&play_all_btn);
    detail_top.append(&delete_btn);
    let detail_status = gtk::Label::builder().xalign(0.0).build();
    detail_status.add_css_class("dim-label");
    detail_status.add_css_class("caption");
    let detail_box = gtk::ListBox::new();
    detail_box.add_css_class("boxed-list");
    detail_box.set_selection_mode(gtk::SelectionMode::None);
    let detail_scroll = gtk::ScrolledWindow::builder().vexpand(true).child(&detail_box).build();
    detail_scroll.add_css_class("card");
    let detail_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    detail_col.append(&detail_top);
    detail_col.append(&detail_status);
    detail_col.append(&detail_scroll);
    let detail_page = adw::Clamp::builder()
        .maximum_size(720)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .child(&detail_col)
        .build();

    let empty_bc_btn = gtk::Button::with_label("Charger mes playlists Bandcamp");
    empty_bc_btn.add_css_class("suggested-action");
    empty_bc_btn.add_css_class("pill");
    empty_bc_btn.set_halign(gtk::Align::Center);
    {
        let ctx = ctx.clone();
        empty_bc_btn.connect_clicked(move |_| bandcamp_load_playlists(&ctx));
    }
    let empty_page = adw::StatusPage::builder()
        .icon_name("view-list-symbolic")
        .title("Aucune playlist")
        .description("Crée une playlist, puis ajoute-y des albums ou des morceaux depuis ta collection, tes souhaits ou le lecteur.")
        .child(&empty_bc_btn)
        .build();

    let root = gtk::Stack::new();
    root.add_named(&empty_page, Some("empty"));
    root.add_named(&list_page, Some("list"));
    root.add_named(&detail_page, Some("detail"));
    root.set_visible_child_name("empty");

    let tab = Rc::new(PlaylistTab {
        root,
        list_box,
        status,
        bc_box,
        bc_status,
        bc_loaded: Cell::new(false),
        detail_title,
        detail_status,
        detail_box,
        open_id: RefCell::new(None),
    });

    new_btn.connect_clicked({
        let ctx = ctx.clone();
        move |_| new_playlist_dialog(&ctx)
    });
    bc_btn.connect_clicked({
        let ctx = ctx.clone();
        move |_| bandcamp_load_playlists(&ctx)
    });
    back_btn.connect_clicked({
        let ctx = ctx.clone();
        let tab = tab.clone();
        move |_| {
            *tab.open_id.borrow_mut() = None;
            playlists_refresh(&ctx);
        }
    });
    play_all_btn.connect_clicked({
        let ctx = ctx.clone();
        let tab = tab.clone();
        move |_| {
            let Some(id) = tab.open_id.borrow().clone() else { return };
            let pls = ctx.playlists.borrow();
            if let Some(pl) = pls.iter().find(|p| p.id == id) {
                let (name, entries) = (pl.name.clone(), pl.entries.clone());
                drop(pls);
                playlists_play(&ctx, &name, entries);
            }
        }
    });
    delete_btn.connect_clicked({
        let ctx = ctx.clone();
        let tab = tab.clone();
        move |_| {
            let Some(id) = tab.open_id.borrow().clone() else { return };
            let name = ctx.playlists.borrow().iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
            let dialog = message_dialog(&ctx, &format!("Supprimer « {name} » ?"), "Les albums et morceaux restent dans ta collection Bandcamp.");
            dialog.add_responses(&[("cancel", "Annuler"), ("delete", "Supprimer")]);
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            dialog.set_close_response("cancel");
            {
                let (ctx, id, dlg) = (ctx.clone(), id, dialog.clone());
                dialog.connect_response(None, move |_, resp| {
                    if resp == "delete" {
                        playlists_delete(&ctx, &id);
                        dlg.close();
                    }
                });
            }
            dialog.present();
        }
    });

    *ctx.tab.borrow_mut() = Some(tab.clone());
    playlists_refresh(&ctx);
    tab
}

/// (Re)construit les lignes de la file d'attente : numéro | titre + artiste · durée | ajout playlist.
fn fill_rows(
    list: &gtk::ListBox,
    rows: &Rc<RefCell<Vec<(adw::ActionRow, gtk::Label)>>>,
    items: &[(Track, Option<String>)],
    ctx: &Rc<UiCtx>,
    tx: &Sender<Cmd>,
) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    rows.borrow_mut().clear();
    for (i, (t, source_url)) in items.iter().enumerate() {
        let subtitle = format!("{} · {}", t.artist, fmt_duration(t.duration_secs));
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&t.title))
            .subtitle(glib::markup_escape_text(&subtitle))
            .activatable(true)
            .build();
        let num = gtk::Label::new(Some(&t.number.to_string()));
        num.add_css_class("dim-label");
        num.set_width_chars(3);
        row.add_prefix(&num);
        let add = gtk::Button::from_icon_name("list-add-symbolic");
        add.add_css_class("flat");
        add.set_valign(gtk::Align::Center);
        add.set_tooltip_text(Some("Ajouter à une playlist"));
        if let Some(url) = source_url {
            let (ctx, t, url) = (ctx.clone(), t.clone(), url.clone());
            add.connect_clicked(move |_| {
                add_to_playlist_dialog(&ctx, PlaylistEntry::from_track(&url, &t, now_secs()));
            });
        } else {
            add.set_visible(false);
        }
        row.add_suffix(&add);
        let tx = tx.clone();
        row.connect_activated(move |_| {
            let _ = tx.send(Cmd::Play(i));
        });
        list.append(&row);
        rows.borrow_mut().push((row, num));
    }
}

const COVER_SIZE: i32 = 200;


/// Bloc d'infos de l'onglet Lecteur : pochette, titre, artiste, date, tags, lien, « À propos ».
struct AlbumHeader {
    root: gtk::Box, // masqué tant qu'aucun album n'est chargé
    cover: gtk::Image,
    title: gtk::Label,
    artist: gtk::Label,
    meta: gtk::Label,
    tags: gtk::Label,
    link: gtk::Label,
    about_list: gtk::ListBox,
    about_row: adw::ExpanderRow,
    about_text: gtk::Label,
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
    let artist = info_label(&["title-4"]);
    let meta = info_label(&["dim-label"]);
    let tags = info_label(&["dim-label", "caption"]);
    let link = info_label(&[]); // lien texte : s'aligne avec les autres lignes
    link.set_margin_top(4);
    link.set_visible(false);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    for w in [&title, &artist, &meta, &tags] {
        texts.append(w);
    }
    texts.append(&link);

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    top.append(&frame);
    top.append(&texts);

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
    AlbumHeader { root, cover, title, artist, meta, tags, link, about_list, about_row, about_text }
}

fn set_album(h: &AlbumHeader, info: &AlbumInfo, covers: &CoverCache) {
    h.root.set_visible(true);
    let show = |l: &gtk::Label, text: &str| {
        l.set_label(text);
        l.set_visible(!text.is_empty());
    };
    show(&h.title, if info.title.is_empty() { "(sans titre)" } else { &info.title });
    show(&h.artist, &info.artist);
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
    let entry = gtk::PasswordEntry::builder()
        .show_peek_icon(true)
        .placeholder_text("Valeur du cookie « identity »")
        .build();
    let dialog = adw::MessageDialog::builder()
        .transient_for(window)
        .heading("Connexion à Bandcamp")
        .body("Dans ton navigateur connecté à Bandcamp : outils de développement → Stockage (Firefox) ou Application (Chromium) → Cookies → bandcamp.com, puis copie la valeur de « identity ».")
        .extra_child(&entry)
        .build();
    dialog.add_responses(&[("cancel", "Annuler"), ("ok", "Se connecter")]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");
    dialog.connect_response(None, move |_, resp| {
        if resp != "ok" {
            return;
        }
        let id = secrets::clean(&entry.text());
        if id.is_empty() {
            return;
        }
        let ev_tx = ev_tx.clone();
        thread::spawn(move || {
            let r = Account::new(&id)
                .fan()
                .map_err(|e| format!("Cookie refusé : {e:#}"))
                .and_then(|(fan, _)| secrets::save(&id).map(|_| fan).map_err(|e| format!("{e:#}")));
            let _ = ev_tx.send_blocking(Event::Account(r.map(|fan| (fan, id))));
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
    let page_col = gtk::Box::new(gtk::Orientation::Vertical, 16);
    page_col.append(&album_header.root);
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
            let job = rx.lock().unwrap().recv();
            let Ok(url) = job else { break };
            if let Ok(bytes) = covers::fetch(&url) {
                let _ = ev_tx.send_blocking(Event::Cover(url, bytes));
            }
        });
    }
    let covers = CoverCache::new(cover_tx);

    // --- Onglets : Lecteur | Playlists | Collection | Souhaits
    let state = Rc::new(State::default());
    let window_slot: Rc<RefCell<Option<adw::ApplicationWindow>>> = Rc::new(RefCell::new(None));
    let ctx = Rc::new(UiCtx {
        window: window_slot.clone(),
        toasts: toasts.clone(),
        state: state.clone(),
        playlists: Rc::new(RefCell::new(playlists::load_all())),
        tab: RefCell::new(None),
        ev_tx: ev_tx.clone(),
    });
    let col_view = build_list_page(ListKind::Collection, covers.clone(), { let t = ev_tx.clone(); move || { let _ = t.try_send(Event::ShowLogin); } }, ctx.clone());
    let wish_view = build_list_page(ListKind::Wishlist, covers.clone(), { let t = ev_tx.clone(); move || { let _ = t.try_send(Event::ShowLogin); } }, ctx.clone());
    let pl_tab = build_playlist_tab(&ctx);
    let view_stack = adw::ViewStack::new();
    view_stack.add_titled_with_icon(&player_page, Some("player"), "Lecteur", "media-playback-start-symbolic");
    view_stack.add_titled_with_icon(&pl_tab.root, Some("playlists"), "Playlists", "view-list-symbolic");
    view_stack.add_titled_with_icon(&col_view.root, Some("collection"), "Collection", "folder-music-symbolic");
    view_stack.add_titled_with_icon(&wish_view.root, Some("wishlist"), "Souhaits", "starred-symbolic");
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
        .default_width(520)
        .default_height(700)
        .content(&toolbar)
        .build();
    *window_slot.borrow_mut() = Some(window.clone());

    // --- Chargement d'une URL (champ de saisie ou clic dans la collection)
    let load_url: Rc<dyn Fn(String)> = {
        let load_btn = load_btn.clone();
        let ev_tx = ev_tx.clone();
        let state = state.clone();
        Rc::new(move |url: String| {
            load_btn.set_sensitive(false);
            // Le cookie n'est envoyé qu'aux domaines bandcamp.com (voir bandcamp::fetch_page).
            let identity = state.identity.borrow().clone();
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                let r = bandcamp::fetch_album_auth(&url, identity.as_deref()).map_err(|e| format!("{e:#}"));
                let _ = ev_tx.send_blocking(Event::Tracks(r));
            });
        })
    };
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
                    Ok((fan, _)) => Event::Account(Ok((fan, id))),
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
    let album_art: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let playing = Rc::new(Cell::new(false));
    // Par position de file : (pochette, page source) — pour l'affichage par morceau.
    let queue_extras: Rc<RefCell<Vec<(Option<String>, Option<String>)>>> = Rc::new(RefCell::new(vec![]));
    // Vrai tant que la file vient d'une playlist (en-tête du Lecteur mis à jour par morceau).
    let playing_playlist = Rc::new(Cell::new(false));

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
                    set_album(&album_header, &info, &covers);
                    covers.show(&now_cover, info.art_url.as_deref());
                    *album_art.borrow_mut() = info.art_url.clone();
                    playing_playlist.set(false);
                    load_btn.set_sensitive(true);
                    view_stack.set_visible_child_name("player");
                    let items: Vec<(Track, Option<String>)> = new_tracks.iter().map(|t| (t.clone(), Some(info.url.clone()))).collect();
                    fill_rows(&list, &rows, &items, &ctx, &tx);
                    *queue_extras.borrow_mut() = new_tracks.iter().map(|_| (info.art_url.clone(), Some(info.url.clone()))).collect();
                    *tracks.borrow_mut() = new_tracks.clone();
                    let _ = tx.send(Cmd::Load(new_tracks));
                }
                Event::Tracks(Err(msg)) => {
                    load_btn.set_sensitive(true);
                    toasts.add_toast(adw::Toast::new(&msg));
                }
                Event::BandcampPlaylists(Ok(list)) => {
                    bandcamp_fill_list(&ctx, &list);
                }
                Event::BandcampPlaylists(Err(msg)) => {
                    toast(&ctx.toasts, &msg);
                    if let Some(tab) = ctx.tab.borrow().clone() {
                        tab.bc_loaded.set(true);
                        tab.bc_status.set_label("Échec du chargement.");
                    }
                    playlists_refresh(&ctx);
                }
                Event::PlaylistTracks { name, tracks: resolved, failed } => {
                    if resolved.is_empty() {
                        let detail = if failed.is_empty() {
                            String::new()
                        } else {
                            format!(" : {}", failed.iter().take(3).cloned().collect::<Vec<_>>().join(" · "))
                        };
                        toast(&ctx.toasts, &format!("Aucune piste récupérable dans cette playlist{detail}"));
                    } else {
                        playing_playlist.set(true);
                        album_header.root.set_visible(false);
                        covers.show(&now_cover, None);
                        now_title.set_label(&name);
                        now_sub.set_label("Playlist");
                        let items: Vec<(Track, Option<String>)> = resolved.iter().map(|(t, u, _)| (t.clone(), Some(u.clone()))).collect();
                        fill_rows(&list, &rows, &items, &ctx, &tx);
                        *queue_extras.borrow_mut() = resolved.iter().map(|(_, u, a)| (a.clone(), Some(u.clone()))).collect();
                        let plain: Vec<Track> = resolved.into_iter().map(|(t, _, _)| t).collect();
                        *tracks.borrow_mut() = plain.clone();
                        let _ = tx.send(Cmd::Load(plain));
                        view_stack.set_visible_child_name("player");
                        if !failed.is_empty() {
                            toast(&ctx.toasts, &format!("{} élément(s) ignoré(s) : {}", failed.len(), failed.join(" · ")));
                        }
                    }
                }
                Event::Now(idx) => {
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
                        progress.set_range(0.0, t.duration_secs.max(1.0));
                        progress.set_value(0.0);
                        elapsed.set_label("0:00");
                        total.set_label(&fmt_duration(t.duration_secs));
                        let (art, url) = queue_extras.borrow().get(idx).cloned().unwrap_or((None, None));
                        if playing_playlist.get() {
                            *album_art.borrow_mut() = art.clone();
                            let info = AlbumInfo {
                                url: url.unwrap_or_default(),
                                title: t.album.clone(),
                                artist: t.artist.clone(),
                                art_url: art.clone(),
                                track_count: 1,
                                duration_secs: t.duration_secs,
                                ..Default::default()
                            };
                            set_album(&album_header, &info, &covers);
                        }
                        if let Some(a) = art.as_deref() {
                            covers.show(&now_cover, Some(a));
                        }
                        if let Some(m) = &mpris {
                            let mut md = Metadata::builder()
                                .title(t.title.clone())
                                .artist([t.artist.clone()])
                                .album(t.album.clone())
                                .length(micros(t.duration_secs));
                            if let Ok(id) = TrackId::try_from(format!("/io/github/bcplayer/track/{idx}")) {
                                md = md.trackid(id);
                            }
                            if let Some(u) = album_art.borrow().clone() {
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
                    for lv in [&col_view, &wish_view] {
                        lv.store.remove_all();
                        lv.syncing.set(false);
                        lv.root.set_visible_child_name("login");
                        update_status(lv);
                    }
                    account_btn.set_tooltip_text(Some("Se connecter à Bandcamp"));
                }
                Event::Account(Ok((fan, id))) => {
                    account_btn.set_tooltip_text(Some(&format!("Connecté : {}", fan.username)));
                    toasts.add_toast(adw::Toast::new(&format!("Connecté en tant que « {} »", fan.username)));
                    *state.identity.borrow_mut() = Some(id);
                    *state.fan.borrow_mut() = Some(fan);
                    for lv in [&col_view, &wish_view] {
                        lv.store.remove_all();
                        lv.root.set_visible_child_name("content");
                        request(lv.kind, false);
                    }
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
                    if let Err(msg) = result {
                        toasts.add_toast(adw::Toast::new(&msg));
                    }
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
