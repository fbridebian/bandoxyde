//! Wiring of the Explorer tab: search, “Discover” filters, “Location” field, click on a row or on an artist.

use crate::prelude::*;

/// Typing delay before launching the Explorer search.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);

/// Typing delay before relaunching the Explorer's discover when the “Tags” field changes.
const TAG_DEBOUNCE: Duration = Duration::from_millis(500);

/// Typing delay before looking for location suggestions in the Explorer's “Location” field.
const PLACE_DEBOUNCE: Duration = Duration::from_millis(350);

/// Shows an artist's albums in the Explorer (`url`: root of their site). `set_text` emits `search-changed`, whose debounce
/// would relaunch a search: `artist_guard` keeps the displayed name and `search_gen` cancels the delay already scheduled.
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
    explorer_view.status.set_label(&format!("Albums by {name}…"));
    request_artist(url, name);
}

/// Explorer tab: search, filters, pagination, click on a row or on the artist's name.
pub(crate) fn wire_explorer(ui: &Ui, act: &Actions) {
    wire_explorer_rows(ui, act);
    wire_explorer_search(ui, act);
    wire_explorer_filters(ui, act);
}

/// Explorer: menu and ▶ of the rows, click on a row, click on the artist's name (player header).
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
    // ▶ of the rows: album / track -> playback; artist -> we first read the list of their releases (network,
    // in the background), then `Event::ArtistUrls` starts the playback of the whole queue.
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
            let _ = ev_tx.try_send(Event::Info(format!("Looking up the albums by {title}…")));
            spawn_event(&ev_tx, move || {
                let result = discover::artist_albums(&url, &title)
                    .map(|hits| hits.into_iter().filter(|h| h.kind.is_playable()).map(|h| h.url).collect::<Vec<_>>())
                    .map_err(err_text);
                Event::ArtistUrls { name: title, result }
            });
        }
    ));
    *explorer_view.play_row.borrow_mut() = Some(play_row);
    // Click on a row: album/track -> playback; artist -> list of their releases.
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

    // Click on the artist's name (player header) -> Explorer tab with their albums.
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
            // URL of the displayed page (header), otherwise the loaded page: root = the artist's domain.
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

/// Explorer: header search field (with debounce) and choice of the All / Artists / Albums / Tracks type.
/// As soon as something is typed there, the Explorer tab comes to the front, without waiting for the delay.
fn wire_explorer_search(ui: &Ui, act: &Actions) {
    let Ui { pages: PageViews { explorer_view, view_stack, .. }, explorer: ExplorerState { artist_guard, search_gen, .. }, .. } =
        ui.clone();
    let Actions { request_search, request_discover, .. } = act.clone();
    // Changing the kind in a search relaunches the search (the filter is server-side). In an artist's view,
    // the filter is local and already applied by `explorer`.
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
    // --- Explorer tab: global search + discover (background requests)
    // Artist: list of their releases (#music-grid grid: /album/ + /track/).
    // Search: debounce `SEARCH_DEBOUNCE`; empty field = back to discover.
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
                        // Artist view in progress: a search with the same name is ignored.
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

/// Explorer: “Discover” filters (sort, period, tag, location), refresh and “Load more”.
fn wire_explorer_filters(ui: &Ui, act: &Actions) {
    let Ui { ev_tx, pages: PageViews { explorer_view, .. }, explorer: ExplorerState { discover_next_page, .. }, .. } = ui.clone();
    let Actions { request_discover, .. } = act.clone();
    // Discover filters: combos = restart at page 0; text fields = Enter; refresh button.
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
    // Tag: text change (even without Enter) = restart with debounce.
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
            // discover_next_page holds the next unread page (may be > the requested page
            // if filters forced the sweep of several pages).
            let page = discover_next_page.get();
            request_discover(page, true);
        }
    ));
}

/// “Location” field of the Explorer: Enter relaunches the search; typing offers cities (location search, with debounce);
/// choosing one filters server-side by its identifier.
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
    // “Location” field: typing offers cities (location search, with debounce); choosing one filters server-side
    // by its identifier.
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
            explorer_view.loc_id.set(0); // the text changed: the chosen location no longer applies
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
                            request_discover(0, false); // field emptied: back to “everywhere”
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
