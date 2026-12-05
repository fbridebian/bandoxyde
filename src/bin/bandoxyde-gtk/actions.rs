//! Actions déclenchées par l'interface : chargements en arrière-plan (albums, playlists, listes,
//! recherche, découverte). Chacune est une fermeture partageable (`Rc<dyn Fn>`).

use crate::prelude::*;

#[derive(Clone)]
pub(crate) struct Actions {
    pub(crate) load_url: Rc<dyn Fn(String)>,
    /// Lit tous les albums d'un artiste (nom, adresses des pages) en une seule file.
    pub(crate) load_artist: Rc<dyn Fn(String, Vec<String>)>,
    /// Ajoute des albums (nom du groupe, adresses des pages) à la fin de la file, sans la remplacer.
    pub(crate) enqueue: Rc<dyn Fn(String, Vec<String>)>,
    pub(crate) load_playlist: Rc<dyn Fn(String)>,
    /// Lit les pistes d'une playlist du compte dépliée dans l'onglet Playlists (une requête par playlist, au premier dépliage).
    pub(crate) load_playlist_tracks: Rc<dyn Fn(String)>,
    /// Télécharge les albums d'une playlist du compte (adresse de la playlist) : lecture de la page, confirmation, puis lot.
    pub(crate) download_playlist: Rc<dyn Fn(String)>,
    /// Relit les albums téléchargés (onglet Téléchargés).
    pub(crate) rebuild_albums: Rc<dyn Fn()>,
    /// Lit une playlist locale (son nom) comme un album.
    pub(crate) play_local: Rc<dyn Fn(String)>,
    /// Télécharge, après confirmation, les albums d'une playlist locale (son nom, adresses des pages des albums).
    pub(crate) download_local: Rc<dyn Fn(String, Vec<String>)>,
    /// Relit les playlists locales (celles de l'onglet Playlists).
    pub(crate) rebuild_playlists: Rc<dyn Fn()>,
    pub(crate) request: Rc<dyn Fn(ListKind, bool)>,
    pub(crate) request_playlists: Rc<dyn Fn(bool)>,
    /// Lit une page du flux (onglet Flux) : `true` = la suivante (« Charger plus »), `false` = les plus récentes.
    pub(crate) request_feed: Rc<dyn Fn(bool)>,
    pub(crate) request_discover: Rc<dyn Fn(u32, bool)>,
    pub(crate) request_search: Rc<dyn Fn(String)>,
    pub(crate) request_artist: Rc<dyn Fn(String, String)>,
}

impl Actions {
    /// Assemble toutes les actions (une fonction `make_*` chacune) à partir des widgets de `ui`.
    pub(crate) fn new(ui: &Ui) -> Actions {
        Actions {
            load_url: make_load_url(ui),
            load_artist: make_load_artist(ui),
            enqueue: make_enqueue(ui),
            load_playlist: make_load_playlist(ui),
            load_playlist_tracks: make_load_playlist_tracks(ui),
            download_playlist: make_download_playlist(ui),
            play_local: make_play_local(ui),
            download_local: make_download_local(ui),
            rebuild_albums: make_rebuild_albums(ui),
            rebuild_playlists: make_rebuild_playlists(ui),
            request: make_request(ui),
            request_playlists: make_request_playlists(ui),
            request_feed: make_request_feed(ui),
            request_discover: make_request_discover(ui),
            request_search: make_request_search(ui),
            request_artist: make_request_artist(ui),
        }
    }
}

fn make_load_url(ui: &Ui) -> Rc<dyn Fn(String)> {
    let ui = ui.clone();
    Rc::new(move |url: String| {
        ui.set_loading(true);
        let identity = identity(&ui.state);
        spawn_event(&ui.ev_tx, move || {
            // Album déjà téléchargé hors ligne ? -> lecture depuis le disque, sans réseau.
            // (Accès disque dans ce thread, pas dans celui de l'interface : un disque lent
            // ou un partage réseau ne doit pas figer la fenêtre.)
            for root in offline::offline_roots() {
                if let Some(album) = offline::try_load_album(&url, &root) {
                    return Event::Tracks(Ok(album));
                }
            }
            // Le cookie n'est envoyé qu'aux domaines bandcamp.com (voir bandcamp::fetch_page).
            let r = bandcamp::fetch_album_auth(&url, identity.as_deref()).map_err(err_text);
            Event::Tracks(r)
        });
    })
}

/// Tous les albums d'un artiste de Collection / Souhaits, réunis en une file sous son nom (voir `fetch_albums`).
fn make_load_artist(ui: &Ui) -> Rc<dyn Fn(String, Vec<String>)> {
    let ui = ui.clone();
    Rc::new(move |name: String, urls: Vec<String>| {
        ui.set_loading(true);
        let identity = identity(&ui.state);
        let ev_tx = ui.ev_tx.clone();
        thread::spawn(move || fetch_albums(&name, &urls, identity.as_deref(), &ev_tx, Event::Tracks));
    })
}

/// Mêmes albums, mais ajoutés à la fin de la file en cours (menu contextuel des listes).
fn make_enqueue(ui: &Ui) -> Rc<dyn Fn(String, Vec<String>)> {
    let Ui { ev_tx, state, .. } = ui.clone();
    Rc::new(move |name: String, urls: Vec<String>| {
        let identity = identity(&state);
        let ev_tx = ev_tx.clone();
        thread::spawn(move || fetch_albums(&name, &urls, identity.as_deref(), &ev_tx, Event::Queue));
    })
}

fn make_load_playlist(ui: &Ui) -> Rc<dyn Fn(String)> {
    let ui = ui.clone();
    Rc::new(move |url: String| {
        ui.set_loading(true);
        let Some(id) = identity(&ui.state) else {
            ui.set_loading(false);
            let _ = ui.ev_tx.try_send(Event::ShowLogin);
            return;
        };
        spawn_event(&ui.ev_tx, move || {
            let r = Account::new(&id).playlist(&url).map(|pl| pl.into_album()).map_err(err_text);
            Event::Tracks(r)
        });
    })
}

fn make_load_playlist_tracks(ui: &Ui) -> Rc<dyn Fn(String)> {
    let Ui { ev_tx, state, pl_view, .. } = ui.clone();
    Rc::new(move |url: String| {
        let Some(id) = identity(&state) else { return };
        // Déjà demandée (ou déjà lue) : le résultat est dans les lignes de la playlist.
        if !pl_view.requested.borrow_mut().insert(url.clone()) {
            return;
        }
        spawn_event(&ev_tx, move || {
            let result = Account::new(&id).playlist(&url).map(|pl| pl.tracks).map_err(err_text);
            Event::PlaylistTracks { url, result }
        });
    })
}

/// Albums d'une playlist du compte à télécharger : la page de la playlist est lue dans un thread (une requête, avec le cookie
/// pour les privées), puis `Event::PlaylistAlbums` ouvre la confirmation.
fn make_download_playlist(ui: &Ui) -> Rc<dyn Fn(String)> {
    let Ui { ev_tx, state, .. } = ui.clone();
    Rc::new(move |url: String| {
        let Some(id) = identity(&state) else {
            let _ = ev_tx.try_send(Event::ShowLogin);
            return;
        };
        let _ = ev_tx.try_send(Event::Info("Lecture de la playlist…".into()));
        spawn_event(&ev_tx, move || {
            let r = Account::new(&id).playlist(&url).map(|pl| (pl.title.clone(), pl.album_urls())).map_err(err_text);
            Event::PlaylistAlbums(r)
        });
    })
}

/// Albums d'une playlist locale à télécharger : les adresses sont déjà connues (`offline_playlists::album_urls`), seule la confirmation
/// reste.
fn make_download_local(ui: &Ui) -> Rc<dyn Fn(String, Vec<String>)> {
    let ui = ui.clone();
    Rc::new(move |name: String, urls: Vec<String>| download_playlist_albums(&ui, &format!("la playlist locale « {name} »"), urls))
}

/// Lit une playlist locale (par son nom) comme un album.
fn make_play_local(ui: &Ui) -> Rc<dyn Fn(String)> {
    let ui = ui.clone();
    Rc::new(move |name: String| {
        ui.set_loading(true);
        let identity = identity(&ui.state);
        spawn_event(&ui.ev_tx, move || {
            let r = offline_playlists::load_as_album(&name, identity.as_deref()).map_err(err_text);
            Event::Tracks(r)
        });
    })
}

/// Onglet Téléchargés : l'index, les dossiers des albums (tailles) et la config sont lus dans un thread (disque), le résultat arrive
/// par `Event::OfflineAlbums` (qui sert aussi de copie en mémoire du dossier de téléchargement et des pages téléchargées, voir `OfflineView`). Appelée seulement quand des albums téléchargés ont changé (téléchargement, suppression, autre dossier),
/// jamais pour une playlist.
fn make_rebuild_albums(ui: &Ui) -> Rc<dyn Fn()> {
    let ev_tx = ui.ev_tx.clone();
    Rc::new(move || {
        spawn_event(&ev_tx, || {
            let dir = bandoxyde::config::download_dir();
            let roots = offline::offline_roots(); // mêmes racines que la liste et la lecture : un album resté dans l'ancien dossier compte
            Event::OfflineAlbums { albums: offline::list_albums(&roots), downloaded: offline::downloaded_pages(&roots), dir }
        });
    })
}

/// Playlists locales : le fichier JSON est lu dans un thread, puis `Event::LocalPlaylists` remplace les lignes de l'onglet Playlists
/// (voir `PlaylistView::replace_local` : playlists ouvertes mémorisées). Chaque demande ouvre une nouvelle génération : le gestionnaire
/// écarte la lecture périmée si deux demandes se suivent de près.
fn make_rebuild_playlists(ui: &Ui) -> Rc<dyn Fn()> {
    let Ui { pl_view, ev_tx, .. } = ui.clone();
    Rc::new(move || {
        let generation = pl_view.next_local_generation();
        spawn_event(&ev_tx, move || Event::LocalPlaylists {
            generation,
            result: offline_playlists::load().map(|db| db.playlists).map_err(err_text),
        });
    })
}

/// Synchronise la Collection ou les Souhaits (`full` : relecture complète plutôt qu'incrémentale).
fn make_request(ui: &Ui) -> Rc<dyn Fn(ListKind, bool)> {
    let Ui { state, ev_tx, col_view, wish_view, .. } = ui.clone();
    Rc::new(move |kind: ListKind, full: bool| {
        let lv = if kind == ListKind::Collection { &col_view } else { &wish_view };
        if lv.syncing.get() {
            return;
        }
        let (Some(id), Some(fan)) = (identity(&state), state.fan.borrow().clone()) else { return };
        lv.syncing.set(true);
        lv.refresh_btn.set_sensitive(false);
        update_status(lv);
        let ev_tx = ev_tx.clone();
        thread::spawn(move || {
            // Relâche `syncing` et le bouton d'actualisation même si le thread panique (voir `guard`).
            let mut done = DoneGuard::new(&ev_tx, Err(INTERNAL_ERROR.to_string()), move |result| Event::SyncDone { kind, result });
            let now = now_secs();
            let acc = Account::new(&id);
            let ev2 = ev_tx.clone();
            let result = library::sync(&acc, kind, fan.id, full, now, &mut |msg| {
                let _ = ev2.send_blocking(Event::ListMsg { kind, msg });
            });
            *done = result.map_err(err_text);
        });
    })
}

fn make_request_playlists(ui: &Ui) -> Rc<dyn Fn(bool)> {
    let Ui { state, ev_tx, pl_view, .. } = ui.clone();
    Rc::new(move |append: bool| {
        if pl_view.syncing.get() {
            return;
        }
        let (Some(id), Some(fan)) = (identity(&state), state.fan.borrow().clone()) else { return };
        let cursor = if append { pl_view.next_cursor.borrow().clone() } else { None };
        if append && cursor.is_none() {
            return;
        }
        pl_view.syncing.set(true);
        pl_view.refresh_btn.set_sensitive(false);
        update_playlist_status(&pl_view);
        let ev_tx = ev_tx.clone();
        thread::spawn(move || {
            let mut done = DoneGuard::new(&ev_tx, Err(INTERNAL_ERROR.to_string()), move |page| Event::Playlists { page, append });
            let acc = Account::new(&id);
            *done = acc.playlists(fan.id, cursor.as_deref(), 50).map(|(p, _)| p).map_err(err_text);
        });
    })
}

/// Lit une page du flux du compte dans un thread (`DoneGuard` : `loading` est relâché même si le thread panique). Sans effet si une lecture
/// est en cours, hors connexion, ou sans page suivante pour `append`.
fn make_request_feed(ui: &Ui) -> Rc<dyn Fn(bool)> {
    let Ui { state, ev_tx, feed_view, .. } = ui.clone();
    Rc::new(move |append: bool| {
        if feed_view.loading.get() {
            return;
        }
        let (Some(id), Some(fan)) = (identity(&state), state.fan.borrow().clone()) else { return };
        let older_than = feed_view.next_token().filter(|_| append);
        if append && older_than.is_none() {
            return; // pas de page suivante
        }
        let generation = feed_view.generation.get();
        feed_view.set_loading(true);
        let ev_tx = ev_tx.clone();
        thread::spawn(move || {
            let mut done = DoneGuard::new(&ev_tx, Err(INTERNAL_ERROR.to_string()), move |page| Event::Feed { generation, page, append });
            *done = Account::new(&id).feed(fan.id, older_than).map(|(page, _)| page).map_err(err_text);
        });
    })
}

fn make_request_discover(ui: &Ui) -> Rc<dyn Fn(u32, bool)> {
    let Ui { ev_tx, explorer_view, .. } = ui.clone();
    Rc::new(move |page: u32, append: bool| {
        let si = explorer_view.sort.selected() as usize;
        let ti = explorer_view.time.selected() as usize;
        // Lieu choisi dans les suggestions : filtré par le serveur (geoname_id). Sinon, le texte filtre côté client.
        let place = explorer_view.loc_id.get();
        let params = DiscoverParams {
            sort: SORTS.get(si).map(|(s, _)| s.to_string()).unwrap_or_else(|| "top".into()),
            page,
            tag: explorer_view.tag.text().trim().to_string(),
            window_days: TIME_WINDOWS.get(ti).map(|(d, _)| *d).unwrap_or(0),
            geoname_id: place,
            ..DiscoverParams::default() // pas de genre : le champ Tag s'en charge
        };
        let loc = if place != 0 { String::new() } else { explorer_view.loc.text().trim().to_string() };
        spawn_event(&ev_tx, move || fetch_discover(params, &loc, append));
    })
}

fn make_request_search(ui: &Ui) -> Rc<dyn Fn(String)> {
    let Ui { ev_tx, explorer_view, .. } = ui.clone();
    Rc::new(move |q: String| {
        // Filtre Tout / Artistes / Albums / Morceaux : demandé au serveur (plus de résultats du genre voulu
        // qu'en filtrant localement une recherche « tout »).
        let filter = explorer_view.kind_mode.get().map_or("", ItemKind::search_filter);
        spawn_event(&ev_tx, move || {
            let r = discover::search(&q, filter).map(rows_from_hits);
            Event::Explorer { mode: ExplorerMode::Search, page: 0, result: r.map_err(err_text), append: false, artist: false }
        });
    })
}

fn make_request_artist(ui: &Ui) -> Rc<dyn Fn(String, String)> {
    let ev_tx = ui.ev_tx.clone();
    Rc::new(move |url: String, name: String| {
        spawn_event(&ev_tx, move || {
            let r = discover::artist_albums(&url, &name).map(rows_from_hits);
            Event::Explorer { mode: ExplorerMode::Search, page: 0, result: r.map_err(err_text), append: false, artist: true }
        });
    })
}

/// Lignes de l'explorateur (et leur nombre) pour des résultats de recherche.
fn rows_from_hits(hits: Vec<discover::SearchHit>) -> (Vec<ExplorerRow>, u64) {
    let rows: Vec<ExplorerRow> = hits
        .into_iter()
        .map(|h| ExplorerRow {
            title: h.name,
            sub: format!("{} · {}", h.band, h.kind.label()),
            url: h.url,
            art: h.art_url,
            kind: h.kind.or_album(),
        })
        .collect();
    let total = rows.len() as u64;
    (rows, total)
}

/// Charge une page de « Découvrir » (dans un thread de fond). Filtres lieu/période appliqués côté client
/// (le serveur ignore `l=`, et `w` n'accepte que 0/90/365) : si actifs, on balaie plusieurs pages.
fn fetch_discover(params: DiscoverParams, loc: &str, append: bool) -> Event {
    let (page, days) = (params.page, params.window_days);
    let filtering = !loc.trim().is_empty() || days > 0;
    let now = now_secs() as i64;
    let mut rows: Vec<ExplorerRow> = vec![];
    let mut total = 0u64;
    let mut fetched = 0u32;
    let mut err = None;
    loop {
        let mut pp = params.clone();
        pp.page = page + fetched;
        match discover::discover_auto(&pp) {
            Ok(pg) => {
                total = pg.total;
                rows.extend(pg.items.iter().filter(|it| discover::item_matches(it, loc, days, now)).map(xrow_from_discover));
            }
            Err(e) => {
                err = Some(e);
                break;
            }
        }
        fetched += 1;
        if !filtering || fetched >= MAX_AUTO_PAGES || rows.len() >= MAX_AUTO_ROWS {
            break;
        }
    }
    let next = page + fetched; // prochaine page à charger avec « Charger plus »
    let result = match err {
        Some(e) => Err(err_text(e)),
        None => Ok((rows, total)),
    };
    Event::Explorer { mode: ExplorerMode::Discover, page: next, result, append, artist: false }
}

/// Charge les albums `urls` (depuis le disque s'ils sont téléchargés, sinon depuis Bandcamp : une requête par album,
/// espacées par la cadence minimale des requêtes ; ceux qui échouent sont sautés) et les envoie, réunis en une seule file sous `name`, dans l'événement
/// construit par `wrap` (`Event::Tracks` pour lire, `Event::Queue` pour ajouter à la file). Un seul album : tel quel.
fn fetch_albums(
    name: &str,
    urls: &[String],
    identity: Option<&str>,
    ev_tx: &async_channel::Sender<Event>,
    wrap: fn(Result<Album, String>) -> Event,
) {
    if urls.len() > 1 {
        let _ = ev_tx.send_blocking(Event::Info(format!("Chargement des {} albums de {name}…", urls.len())));
    }
    let roots = offline::offline_roots();
    let (mut albums, mut failed, mut last_err) = (vec![], 0_usize, None);
    for url in urls {
        if let Some(a) = roots.iter().find_map(|r| offline::try_load_album(url, r)) {
            albums.push(a);
            continue;
        }
        match bandcamp::fetch_album_auth(url, identity) {
            Ok(a) => albums.push(a),
            Err(e) => {
                failed += 1;
                last_err = Some(err_text(e));
            }
        }
    }
    let result: Result<Album, String> = if urls.len() == 1 && albums.len() == 1 {
        Ok(albums.remove(0))
    } else {
        offline::combine_albums(name, albums).ok_or_else(|| last_err.unwrap_or_else(|| "aucun album lisible".into()))
    };
    let ok = result.is_ok();
    let _ = ev_tx.send_blocking(wrap(result));
    if ok && failed > 0 {
        let _ = ev_tx.send_blocking(Event::Info(format!("{failed} album(s) n'ont pas pu être chargés.")));
    }
}
