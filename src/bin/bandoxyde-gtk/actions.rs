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
    /// Relit les albums téléchargés (section « Albums locaux » de l'onglet Local).
    pub(crate) rebuild_albums: Rc<dyn Fn()>,
    /// Relit les playlists locales (section « Playlists locales » de l'onglet Local).
    pub(crate) rebuild_playlists: Rc<dyn Fn()>,
    pub(crate) request: Rc<dyn Fn(ListKind, bool)>,
    pub(crate) request_playlists: Rc<dyn Fn(bool)>,
    pub(crate) request_discover: Rc<dyn Fn(u32, bool)>,
    pub(crate) request_search: Rc<dyn Fn(String)>,
    pub(crate) request_artist: Rc<dyn Fn(String, String)>,
}

impl Actions {
    pub(crate) fn new(ui: &Ui) -> Actions {
        let Ui { load_btn, covers, state, col_view, wish_view, pl_view, local_view, xv, window, ev_tx, .. } = ui.clone();
        let load_url: Rc<dyn Fn(String)> = {
            let load_btn = load_btn.clone();
            let ev_tx = ev_tx.clone();
            let state = state.clone();
            Rc::new(move |url: String| {
                load_btn.set_sensitive(false);
                let identity = state.identity.borrow().clone();
                let ev_tx = ev_tx.clone();
                thread::spawn(move || {
                    // Album déjà téléchargé hors ligne ? -> lecture depuis le disque, sans réseau.
                    // (Accès disque dans ce thread, pas dans celui de l'interface : un disque lent
                    // ou un partage réseau ne doit pas figer la fenêtre.)
                    for root in offline::offline_roots() {
                        if let Some(album) = offline::try_load_album(&url, &root) {
                            let _ = ev_tx.send_blocking(Event::Tracks(Ok(album)));
                            return;
                        }
                    }
                    // Le cookie n'est envoyé qu'aux domaines bandcamp.com (voir bandcamp::fetch_page).
                    let r = bandcamp::fetch_album_auth(&url, identity.as_deref()).map_err(|e| format!("{e:#}"));
                    let _ = ev_tx.send_blocking(Event::Tracks(r));
                });
            })
        };
        // Tous les albums d'un artiste de Collection / Souhaits, réunis en une file sous son nom (voir `fetch_albums`).
        let load_artist: Rc<dyn Fn(String, Vec<String>)> = {
            let (load_btn, ev_tx, state) = (load_btn.clone(), ev_tx.clone(), state.clone());
            Rc::new(move |name: String, urls: Vec<String>| {
                load_btn.set_sensitive(false);
                let identity = state.identity.borrow().clone();
                let ev_tx = ev_tx.clone();
                thread::spawn(move || fetch_albums(&name, &urls, identity.as_deref(), &ev_tx, Event::Tracks));
            })
        };
        // Mêmes albums, mais ajoutés à la fin de la file en cours (menu contextuel des listes).
        let enqueue: Rc<dyn Fn(String, Vec<String>)> = {
            let (ev_tx, state) = (ev_tx.clone(), state.clone());
            Rc::new(move |name: String, urls: Vec<String>| {
                let identity = state.identity.borrow().clone();
                let ev_tx = ev_tx.clone();
                thread::spawn(move || fetch_albums(&name, &urls, identity.as_deref(), &ev_tx, Event::Queue));
            })
        };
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
                    let r = Account::new(&id).playlist(&url).map(|pl| pl.into_album()).map_err(|e| format!("{e:#}"));
                    let _ = ev_tx.send_blocking(Event::Tracks(r));
                });
            })
        };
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
        // « Albums locaux » : l'index est lu dans un thread (disque), le résultat arrive par `Event::LocalAlbums`.
        // Appelée seulement quand des albums téléchargés ont changé (téléchargement, suppression), jamais pour une playlist.
        let rebuild_albums: Rc<dyn Fn()> = {
            let ev_tx = ev_tx.clone();
            Rc::new(move || {
                let ev_tx = ev_tx.clone();
                thread::spawn(move || {
                    let _ = ev_tx.send_blocking(Event::LocalAlbums(offline::list_albums(&offline::offline_roots())));
                });
            })
        };
        // Playlists locales : le fichier JSON est lu dans un thread, les lignes sont reconstruites au retour
        // (voir `fill_local_playlists` : playlists ouvertes mémorisées, entrées construites au dépliage).
        // Un compteur de génération écarte une lecture périmée si deux demandes se suivent de près.
        let rebuild_playlists: Rc<dyn Fn()> = {
            let (lv, covers, ev_tx, play_local, window) =
                (local_view.clone(), covers.clone(), ev_tx.clone(), play_local.clone(), window.clone());
            let generation = Rc::new(Cell::new(0_u32));
            Rc::new(move || {
                let id = generation.get().wrapping_add(1);
                generation.set(id);
                let (tx, rx) = async_channel::bounded(1);
                thread::spawn(move || {
                    let _ = tx.send_blocking(local::load().map_err(|e| format!("{e:#}")));
                });
                let (lv, covers, ev_tx, play_local, window, generation) =
                    (lv.clone(), covers.clone(), ev_tx.clone(), play_local.clone(), window.clone(), generation.clone());
                glib::spawn_future_local(async move {
                    let Ok(result) = rx.recv().await else { return };
                    if generation.get() != id {
                        return; // une demande plus récente est en route
                    }
                    match result {
                        Ok(db) => fill_local_playlists(&lv, &db, &ev_tx, &covers, &play_local, &window),
                        Err(e) => lv.status.set_label(&format!("Erreur : {e}")),
                    }
                });
            })
        };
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
                    // Relâche `syncing` et le bouton d'actualisation même si le thread panique (voir `guard`).
                    let mut done = DoneGuard::new(&ev_tx, Err(INTERNAL_ERROR.to_string()), move |result| Event::SyncDone { kind, result });
                    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    let acc = Account::new(&id);
                    let ev2 = ev_tx.clone();
                    let result = library::sync(&acc, kind, fan.id, full, now, Duration::from_millis(150), &mut |msg| {
                        let _ = ev2.send_blocking(Event::ListMsg { kind, msg });
                    });
                    *done = result.map_err(|e| format!("{e:#}"));
                });
            })
        };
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
                    let mut done = DoneGuard::new(&ev_tx, Err(INTERNAL_ERROR.to_string()), move |page| Event::Playlists { page, append });
                    let acc = Account::new(&id);
                    *done = acc.playlists(fan.id, cursor.as_deref(), 50).map(|(p, _)| p).map_err(|e| format!("{e:#}"));
                });
            })
        };
        let request_discover: Rc<dyn Fn(u32, bool)> = {
            let (ev_tx, xv) = (ev_tx.clone(), xv.clone());
            Rc::new(move |page, append| {
                let gi = xv.genre.selected() as usize;
                let si = xv.sort.selected() as usize;
                let ti = xv.time.selected() as usize;
                // Lieu choisi dans les suggestions : filtré par le serveur (geoname_id). Sinon, le texte filtre côté client.
                let place = xv.loc_id.get();
                let p = DiscoverParams {
                    genre: GENRES.get(gi).map(|(s, _)| s.to_string()).unwrap_or_else(|| "all".into()),
                    sort: SORTS.get(si).map(|(s, _)| s.to_string()).unwrap_or_else(|| "top".into()),
                    page,
                    tag: xv.tag.text().trim().to_string(),
                    window_days: TIME_WINDOWS.get(ti).map(|(d, _)| *d).unwrap_or(0),
                    geoname_id: place,
                };
                let loc = if place != 0 { String::new() } else { xv.loc.text().trim().to_string() };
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
                        match discover::discover_auto(&pp) {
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
                    let _ = ev_tx.send_blocking(Event::Explorer { mode: XMode::Discover, page: next, result, append, artist: false });
                });
            })
        };
        let request_search: Rc<dyn Fn(String)> = {
            let (ev_tx, xv) = (ev_tx.clone(), xv.clone());
            Rc::new(move |q: String| {
                let ev_tx = ev_tx.clone();
                // Filtre Tout / Artistes / Albums / Morceaux : demandé au serveur (plus de résultats du genre voulu
                // qu'en filtrant localement une recherche « tout »).
                let filter = match xv.kind_mode.get() {
                    c @ ('a' | 't' | 'b') => c.to_string(),
                    _ => String::new(),
                };
                thread::spawn(move || {
                    let r = discover::search(&q, &filter).map(|hits| {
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
                        artist: false,
                    });
                });
            })
        };
        let request_artist: Rc<dyn Fn(String, String)> = {
            let ev_tx = ev_tx.clone();
            Rc::new(move |url: String, name: String| {
                let ev_tx = ev_tx.clone();
                thread::spawn(move || {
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
                    let _ = ev_tx.send_blocking(Event::Explorer {
                        mode: XMode::Search,
                        page: 0,
                        result: r.map_err(|e| format!("{e:#}")),
                        append: false,
                        artist: true,
                    });
                });
            })
        };
        Actions {
            load_url,
            load_artist,
            enqueue,
            load_playlist,
            rebuild_albums,
            rebuild_playlists,
            request,
            request_playlists,
            request_discover,
            request_search,
            request_artist,
        }
    }
}

/// Charge les albums `urls` (depuis le disque s'ils sont téléchargés, sinon depuis Bandcamp : une requête par album,
/// espacées de 0,3 s ; ceux qui échouent sont sautés) et les envoie, réunis en une seule file sous `name`, dans l'événement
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
    let (mut albums, mut failed, mut last_err, mut fetched) = (vec![], 0_usize, None, false);
    for url in urls {
        if let Some(a) = roots.iter().find_map(|r| offline::try_load_album(url, r)) {
            albums.push(a);
            continue;
        }
        if fetched {
            thread::sleep(Duration::from_millis(300)); // discret avec Bandcamp
        }
        fetched = true;
        match bandcamp::fetch_album_auth(url, identity) {
            Ok(a) => albums.push(a),
            Err(e) => {
                failed += 1;
                last_err = Some(format!("{e:#}"));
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
