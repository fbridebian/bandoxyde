//! Câblage de l'onglet Explorer : recherche, filtres de « Découvrir », champ « Lieu », clic sur une ligne ou sur un artiste.

use crate::prelude::*;

/// Délai de frappe avant de lancer la recherche de l'Explorer.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);

/// Délai de frappe avant de relancer le discover de l'Explorer quand le champ « Tags » change.
const TAG_DEBOUNCE: Duration = Duration::from_millis(500);

/// Délai de frappe avant de chercher des suggestions de lieux dans le champ « Lieu » de l'Explorer.
const PLACE_DEBOUNCE: Duration = Duration::from_millis(350);

/// Affiche dans l'Explorer les albums d'un artiste (`url` : racine de son site). `set_text` émet `search-changed`, dont l'anti-rebond
/// relancerait une recherche : `artist_guard` garde le nom affiché et `search_gen` annule le délai déjà programmé.
fn show_artist(
    explorer_view: &ExplorerView,
    artist_guard: &RefCell<String>,
    search_gen: &Cell<u32>,
    request_artist: &Rc<dyn Fn(String, String)>,
    url: String,
    name: String,
) {
    *artist_guard.borrow_mut() = name.clone();
    explorer_view.search.set_text(&name);
    search_gen.set(search_gen.get().wrapping_add(1));
    explorer_view.status.set_label(&format!("Albums de {name}…"));
    request_artist(url, name);
}

/// Onglet Explorer : recherche, filtres, pagination, clic sur une ligne ou sur le nom de l'artiste.
pub(crate) fn wire_explorer(ui: &Ui, act: &Actions) {
    wire_explorer_rows(ui, act);
    wire_explorer_search(ui, act);
    wire_explorer_filters(ui, act);
}

/// Explorer : menu et ▶ des lignes, clic sur une ligne, clic sur le nom de l'artiste (en-tête du lecteur).
fn wire_explorer_rows(ui: &Ui, act: &Actions) {
    let Ui {
        ev_tx,
        queue: QueueView { album_header, .. },
        pages: PageViews { explorer_view, view_stack, .. },
        playback: PlaybackState { header_url, current_page_url, .. },
        explorer: ExplorerState { artist_guard, search_gen, .. },
        ..
    } = ui.clone();
    let Actions { load_url, request_artist, .. } = act.clone();
    *explorer_view.row_menu.borrow_mut() = Some(make_row_menu(ui, act));
    // ▶ des lignes : album / morceau -> lecture ; artiste -> on lit d'abord la liste de ses sorties (réseau,
    // en arrière-plan), puis `Event::ArtistUrls` lance la lecture de toute la file.
    let play_row: Rc<dyn Fn(ItemKind, String, String)> = Rc::new(glib::clone!(
        #[strong]
        load_url,
        #[strong]
        ev_tx,
        move |kind: ItemKind, url: String, title: String| {
            if kind != ItemKind::Artist {
                load_url(url);
                return;
            }
            let _ = ev_tx.try_send(Event::Info(format!("Recherche des albums de {title}…")));
            spawn_event(&ev_tx, move || {
                let result = discover::artist_albums(&url, &title)
                    .map(|hits| hits.into_iter().filter(|h| h.kind.is_playable()).map(|h| h.url).collect::<Vec<_>>())
                    .map_err(err_text);
                Event::ArtistUrls { name: title, result }
            });
        }
    ));
    *explorer_view.play_row.borrow_mut() = Some(play_row);
    // Clic sur une ligne : album/morceau -> lecture ; artiste -> liste de ses sorties.
    explorer_view.view.connect_activate(glib::clone!(
        #[strong]
        explorer_view,
        #[strong]
        load_url,
        #[strong]
        request_artist,
        #[strong]
        search_gen,
        #[strong]
        artist_guard,
        move |_, pos| {
            let Some(obj) = explorer_view.shown.item(pos).and_downcast::<glib::BoxedAnyObject>() else { return };
            let row = obj.borrow::<ExplorerRow>();
            if row.kind == ItemKind::Artist {
                show_artist(&explorer_view, &artist_guard, &search_gen, &request_artist, row.url.clone(), row.title.clone());
            } else if !row.url.is_empty() {
                load_url(row.url.clone());
            }
        }
    ));

    // Clic sur le nom de l'artiste (en-tête du lecteur) -> onglet Explorer avec ses albums.
    album_header.artist.connect_clicked(glib::clone!(
        #[strong]
        album_header,
        #[strong]
        view_stack,
        #[strong]
        explorer_view,
        #[strong]
        request_artist,
        #[strong]
        search_gen,
        #[strong]
        current_page_url,
        #[strong]
        header_url,
        #[strong]
        artist_guard,
        move |_| {
            let name = album_header.artist.label().map(|s| s.to_string()).unwrap_or_default();
            if name.trim().is_empty() {
                return;
            }
            // URL de la page affichée (en-tête), sinon page chargée : racine = domaine de l'artiste.
            let page = {
                let h = header_url.borrow().clone();
                if h.is_empty() {
                    current_page_url.borrow().clone()
                } else {
                    h
                }
            };
            if page.is_empty() {
                return;
            }
            view_stack.set_visible_child_name(TAB_EXPLORER);
            show_artist(&explorer_view, &artist_guard, &search_gen, &request_artist, bandcamp::origin_of(&page), name);
        }
    ));
}

/// Explorer : champ de recherche de l'en-tête (avec debounce) et choix du type Tout / Artistes / Albums / Morceaux.
/// Dès qu'on y saisit quelque chose, l'onglet Explorer passe au premier plan, sans attendre le délai.
fn wire_explorer_search(ui: &Ui, act: &Actions) {
    let Ui { pages: PageViews { explorer_view, view_stack, .. }, explorer: ExplorerState { artist_guard, search_gen, .. }, .. } =
        ui.clone();
    let Actions { request_search, request_discover, .. } = act.clone();
    // Changer de genre dans une recherche relance la recherche (le filtre est côté serveur). Dans la vue d'un artiste,
    // le filtre est local et déjà appliqué par `explorer`.
    for (_, btn) in &explorer_view.kind_btns {
        btn.connect_toggled(glib::clone!(
            #[strong]
            explorer_view,
            #[strong]
            request_search,
            move |b| {
                let text = explorer_view.search.text().trim().to_string();
                if b.is_active() && explorer_view.kind_bar.is_visible() && !explorer_view.artist_view.get() && !text.is_empty() {
                    request_search(text);
                }
            }
        ));
    }
    // --- Onglet Explorer : recherche globale + discover (requêtes en arrière-plan)
    // Artiste : liste de ses sorties (grille #music-grid : /album/ + /track/).
    // Recherche : debounce `SEARCH_DEBOUNCE` ; champ vide = retour au discover.
    explorer_view.search.connect_search_changed(glib::clone!(
        #[strong]
        search_gen,
        #[strong]
        request_search,
        #[strong]
        request_discover,
        #[strong]
        artist_guard,
        #[strong]
        view_stack,
        move |s| {
            let id = search_gen.get().wrapping_add(1);
            search_gen.set(id);
            let text = s.text().to_string();
            if !text.trim().is_empty() {
                view_stack.set_visible_child_name(TAB_EXPLORER);
            }
            glib::timeout_add_local_once(
                SEARCH_DEBOUNCE,
                glib::clone!(
                    #[strong]
                    search_gen,
                    #[strong]
                    request_search,
                    #[strong]
                    request_discover,
                    #[strong]
                    artist_guard,
                    move || {
                        if search_gen.get() != id {
                            return;
                        }
                        // Vue artiste en cours : une recherche avec le même nom est ignorée.
                        let shown_artist = artist_guard.take();
                        if !shown_artist.is_empty() && text::fold(&text) == text::fold(&shown_artist) {
                            return;
                        }
                        if text.trim().is_empty() {
                            request_discover(0, false);
                        } else {
                            request_search(text);
                        }
                    }
                ),
            );
        }
    ));
}

/// Explorer : filtres de « Découvrir » (tri, période, tag, lieu), actualisation et « Charger plus ».
fn wire_explorer_filters(ui: &Ui, act: &Actions) {
    let Ui { ev_tx, pages: PageViews { explorer_view, .. }, explorer: ExplorerState { discover_next_page, .. }, .. } = ui.clone();
    let Actions { request_discover, .. } = act.clone();
    // Filtres discover : combos = relance page 0 ; champs texte = Entrée ; bouton refresh.
    for combo in [&explorer_view.sort, &explorer_view.time] {
        combo.connect_notify_local(
            Some("selected"),
            glib::clone!(
                #[strong]
                request_discover,
                move |_, _| request_discover(0, false)
            ),
        );
    }
    explorer_view.tag.connect_activate(glib::clone!(
        #[strong]
        request_discover,
        move |_| request_discover(0, false)
    ));
    wire_explorer_location(&explorer_view, &ev_tx, &request_discover);
    // Tag : changement de texte (même sans Entrée) = relance avec debounce.
    let tag_debounce = Debounce::default();
    explorer_view.tag.connect_changed(glib::clone!(
        #[strong]
        request_discover,
        move |_| {
            tag_debounce.call(
                TAG_DEBOUNCE,
                glib::clone!(
                    #[strong]
                    request_discover,
                    move || request_discover(0, false)
                ),
            );
        }
    ));
    explorer_view.refresh_btn.connect_clicked(glib::clone!(
        #[strong]
        request_discover,
        move |_| request_discover(0, false)
    ));
    explorer_view.more_btn.connect_clicked(glib::clone!(
        #[strong]
        request_discover,
        #[strong]
        discover_next_page,
        move |_| {
            // discover_next_page contient la prochaine page non lue (peut être > page demandée
            // si des filtres ont forcé le balayage de plusieurs pages).
            let page = discover_next_page.get();
            request_discover(page, true);
        }
    ));
}

/// Champ « Lieu » de l'Explorer : Entrée relance la recherche ; la frappe propose des villes (recherche de lieux, avec debounce) ;
/// en choisir une filtre côté serveur par son identifiant.
fn wire_explorer_location(
    explorer_view: &Rc<ExplorerView>,
    ev_tx: &async_channel::Sender<Event>,
    request_discover: &Rc<dyn Fn(u32, bool)>,
) {
    explorer_view.loc.connect_activate(glib::clone!(
        #[strong]
        explorer_view,
        #[strong]
        request_discover,
        move |_| {
            explorer_view.loc_pop.popdown();
            request_discover(0, false);
        }
    ));
    // Champ « Lieu » : la frappe propose des villes (recherche de lieux, avec debounce) ; en choisir une filtre côté
    // serveur par son identifiant. Entrée sans choix = filtre sur le texte, côté client, comme avant.
    let loc_debounce = Debounce::default();
    explorer_view.loc.connect_changed(glib::clone!(
        #[strong]
        explorer_view,
        #[strong]
        ev_tx,
        #[strong]
        request_discover,
        move |e| {
            if explorer_view.loc_silent.get() {
                return;
            }
            explorer_view.loc_id.set(0); // le texte a changé : le lieu choisi ne vaut plus
            let text = e.text().trim().to_string();
            loc_debounce.call(
                PLACE_DEBOUNCE,
                glib::clone!(
                    #[strong]
                    explorer_view,
                    #[strong]
                    ev_tx,
                    #[strong]
                    request_discover,
                    move || {
                        if text.is_empty() {
                            explorer_view.loc_pop.popdown();
                            request_discover(0, false); // champ vidé : retour à « partout »
                        } else if text.chars().count() < 2 {
                            explorer_view.loc_pop.popdown();
                        } else {
                            spawn_event(&ev_tx, move || {
                                let result = discover::search_places(&text, 10).map_err(err_text);
                                Event::Places { query: text, result }
                            });
                        }
                    }
                ),
            );
        }
    ));
    explorer_view.loc_list.connect_row_activated(glib::clone!(
        #[strong]
        explorer_view,
        #[strong]
        request_discover,
        move |_, row| {
            let Some(place) = explorer_view.loc_places.borrow().get(row.index() as usize).cloned() else { return };
            explorer_view.loc_silent.set(true);
            explorer_view.loc.set_text(&place.fullname);
            explorer_view.loc.set_position(-1);
            explorer_view.loc_silent.set(false);
            explorer_view.loc_id.set(place.id);
            explorer_view.loc_pop.popdown();
            request_discover(0, false);
        }
    ));
}
