//! Câblage des signaux : chaque fonction relie un groupe de widgets à ses actions.
//!
//! Les fermetures capturent leurs widgets et états partagés avec `glib::clone!(#[strong] a, #[strong] b, move |…| …)` (syntaxe de
//! glib ≥ 0.20) plutôt qu'avec un `let (a, b) = (a.clone(), b.clone());` avant chaque fermeture.

use crate::prelude::*;

/// Délai de frappe avant de lancer la recherche de l'Explorer.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);

/// Délai de frappe avant de relancer le discover de l'Explorer quand le champ « Tags » change.
const TAG_DEBOUNCE: Duration = Duration::from_millis(500);

/// Délai de frappe avant de chercher des suggestions de lieux dans le champ « Lieu » de l'Explorer.
const PLACE_DEBOUNCE: Duration = Duration::from_millis(350);

/// Délai après le dernier déplacement du curseur de progression avant d'envoyer la position au lecteur.
const SEEK_DELAY: Duration = Duration::from_millis(200);

/// Lit en arrière-plan les lieux ou les tags manquants (`sync` : `sync_locations` ou `sync_tags`) quand `entry` change.
/// Même anti-rebond que le refiltrage : la lecture ne démarre qu'à la fin de la frappe.
fn connect_debounced_sync(entry: &gtk::Entry, ui: &Ui, sync: fn(&ListView, &ListView, &async_channel::Sender<Event>)) {
    let Ui { col_view, wish_view, ev_tx, .. } = ui.clone();
    let debounce = Debounce::default();
    entry.connect_changed(glib::clone!(
        #[strong]
        col_view,
        #[strong]
        wish_view,
        #[strong]
        ev_tx,
        move |_| {
            debounce.call(
                FILTER_DEBOUNCE,
                glib::clone!(
                    #[strong]
                    col_view,
                    #[strong]
                    wish_view,
                    #[strong]
                    ev_tx,
                    move || {
                        sync(&col_view, &wish_view, &ev_tx);
                    }
                ),
            );
        }
    ));
}

/// Collection et Souhaits : actualisation et clic sur une ligne.
pub(crate) fn wire_lists(ui: &Ui, act: &Actions) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui { col_view, wish_view, .. } = ui.clone();
    let Actions { load_url, load_artist, request, .. } = act.clone();
    let row_menu = make_row_menu(&ui, act); // menu contextuel (clic droit / ⋮) des lignes
    for lv in [col_view, wish_view] {
        let kind = lv.kind;
        *lv.row_menu.borrow_mut() = Some(row_menu.clone());
        // Bouton ▶ des lignes d'artiste.
        *lv.play_artist.borrow_mut() = Some(load_artist.clone());
        // Champs « Lieu » et « Tag » : les valeurs manquantes sont lues en arrière-plan (voir `sync_locations` et `sync_tags`).
        // Ces gestionnaires sont connectés après ceux de `build_list_page`, qui ont déjà mis la requête à jour.
        connect_debounced_sync(&lv.loc, &ui, sync_locations);
        connect_debounced_sync(&lv.tag, &ui, sync_tags);
        lv.refresh_btn.connect_clicked(glib::clone!(
            #[strong]
            request,
            move |_| request(kind, true)
        ));
        if kind == ListKind::Collection {
            lv.dl_btn.connect_clicked(glib::clone!(
                #[strong]
                ui,
                #[strong]
                lv,
                move |_| download_displayed(&ui, &lv)
            ));
        }
        lv.view.connect_activate(glib::clone!(
            #[strong]
            lv,
            #[strong]
            load_url,
            move |_, pos| {
                let Some(row) = lv.selection.item(pos).and_downcast::<gtk::TreeListRow>() else { return };
                if row.depth() == 0 {
                    row.set_expanded(!row.is_expanded()); // artiste : (dé)plier
                    return;
                }
                let Some(obj) = row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
                let url = match &*obj.borrow::<Node>() {
                    Node::Item(it) => it.url.clone(),
                    Node::Group(_) => None,
                };
                if let Some(u) = url {
                    load_url(u);
                }
            }
        ));
    }
}

/// Onglet Téléchargés : menu contextuel des lignes (clic droit, ⋮) et bouton « Changer… » du dossier de téléchargement.
pub(crate) fn wire_local(ui: &Ui) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let local_view = ui.local_view.clone();
    *local_view.menu.borrow_mut() = Some(make_local_menu(&ui));
    local_view.change_btn.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |_| choose_download_dir(&ui)
    ));
}

/// Onglet Playlists : actualisation et pagination des playlists du compte, clic sur une ligne (playlist locale ou du compte), création
/// d'une playlist locale et actions de leurs lignes (voir `local_playlists.rs`).
pub(crate) fn wire_playlists(ui: &Ui, act: &Actions) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui { pl_view, ev_tx, .. } = ui.clone();
    let Actions { load_playlist, load_playlist_tracks, request_playlists, download_playlist, play_local, download_local, .. } = act.clone();
    *pl_view.load_tracks.borrow_mut() = Some(load_playlist_tracks);
    *pl_view.download_playlist.borrow_mut() = Some(download_playlist);
    *pl_view.local_hook.borrow_mut() = Some(Rc::new(glib::clone!(
        #[strong]
        ui,
        move |action: LocalAction| handle_local_action(&ui, &download_local, action)
    )));
    pl_view.refresh_btn.connect_clicked(glib::clone!(
        #[strong]
        request_playlists,
        move |_| request_playlists(false)
    ));
    pl_view.more_btn.connect_clicked(glib::clone!(
        #[strong]
        request_playlists,
        move |_| request_playlists(true)
    ));
    // Clic sur une playlist (ou sur une de ses pistes ou entrées) : charge la playlist dans le lecteur. Sur une erreur de lecture :
    // réessaie.
    pl_view.view.connect_activate(glib::clone!(
        #[strong]
        pl_view,
        #[strong]
        load_playlist,
        #[strong]
        play_local,
        move |_, pos| {
            let Some(row) = pl_view.tree.item(pos).and_downcast::<gtk::TreeListRow>() else { return };
            let Some(obj) = row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            if let PlNode::Failed { url, .. } = &*obj.borrow::<PlNode>() {
                pl_view.show_loading(url);
                return;
            }
            match play_target(&row) {
                Some(PlayTarget::Online(url)) if !url.is_empty() => load_playlist(url),
                Some(PlayTarget::Local(name)) => play_local(name),
                _ => {}
            }
        }
    ));
    // --- Création d'une playlist locale (bouton « + » de la barre du haut)
    let create_local: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[strong]
        pl_view,
        #[strong]
        ev_tx,
        move || {
            let name = pl_view.new_entry.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            pl_view.new_entry.set_text("");
            pl_view.create_menu.popdown();
            if !pl_view.shows_local() {
                pl_view.all_btn.set_active(true); // la nouvelle playlist doit se voir, même si seules celles du compte étaient affichées
            }
            let n = name.clone();
            run_local(&ev_tx, move || local::create(&n), move |()| format!("Playlist « {name} » créée"));
        }
    ));
    pl_view.create_btn.connect_clicked(glib::clone!(
        #[strong]
        create_local,
        move |_| create_local()
    ));
    pl_view.new_entry.connect_activate(move |_| create_local());
}

/// Entrée de compte du menu (connexion / déconnexion) et vérification de la session au démarrage.
pub(crate) fn wire_account(ui: &Ui) {
    let Ui { account_btn, account_item, state, window, ev_tx, .. } = ui.clone();
    // --- Compte : entrée du menu d'en-tête (connexion / déconnexion) et vérification au démarrage
    account_item.connect_clicked(glib::clone!(
        #[strong]
        state,
        #[strong]
        window,
        #[strong]
        ev_tx,
        move |_| {
            account_btn.popdown();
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
            d.connect_response(
                None,
                glib::clone!(
                    #[strong]
                    ev_tx,
                    move |_, r| {
                        if r == "logout" {
                            // Trousseau (D-Bus : peut attendre un déverrouillage) et suppression du cache
                            // de listes : jamais dans le fil de l'interface, sous peine de geler la fenêtre.
                            spawn_event(&ev_tx, || {
                                secrets::delete();
                                library::clear();
                                Event::NoAccount
                            });
                        }
                    }
                ),
            );
            d.present();
        }
    ));
    spawn_event(&ev_tx, || match secrets::load() {
        None => Event::NoAccount,
        Some(id) => match Account::new(&id).fan() {
            Ok((fan, _)) => Event::Account(Ok((fan, id, true))),
            Err(e) => Event::Account(Err(format!("Session Bandcamp refusée ({e:#}). Reconnecte-toi."))),
        },
    });
}

/// Dès que l'onglet affiché change (clic, raccourci, lecture d'un album…), l'onglet de départ n'est plus à choisir : voir `pick_start_tab`.
pub(crate) fn wire_start_tab(ui: &Ui) {
    let Ui { view_stack, start_tab_pending, .. } = ui.clone();
    view_stack.connect_visible_child_name_notify(glib::clone!(
        #[strong]
        start_tab_pending,
        move |_| start_tab_pending.set(false)
    ));
}

/// Entrées « Raccourcis clavier » et « À propos » du menu d'en-tête.
pub(crate) fn wire_menu(ui: &Ui) {
    let Ui { account_btn, shortcuts_item, about_item, window, .. } = ui.clone();
    shortcuts_item.connect_clicked(glib::clone!(
        #[strong]
        account_btn,
        #[strong]
        window,
        move |_| {
            account_btn.popdown();
            show_shortcuts(&window);
        }
    ));
    about_item.connect_clicked(glib::clone!(
        #[strong]
        account_btn,
        #[strong]
        window,
        move |_| {
            account_btn.popdown();
            show_about(&window);
        }
    ));
}

/// Envoie `cmd` au thread audio à chaque clic sur `btn`.
fn send_on_click(btn: &impl IsA<gtk::Button>, tx: &Sender<Cmd>, cmd: Cmd) {
    let tx = tx.clone();
    btn.connect_clicked(move |_| {
        let _ = tx.send(cmd.clone());
    });
}

/// Boutons de lecture, lecture aléatoire, répétition et raccourcis clavier.
pub(crate) fn wire_playback(ui: &Ui) {
    let Ui { prev_btn, play_btn, next_btn, shuffle_btn, repeat_btn, window, tx, cmd_tx, .. } = ui.clone();
    // --- Contrôles de lecture
    send_on_click(&play_btn, &tx, Cmd::Toggle);
    send_on_click(&next_btn, &tx, Cmd::Next);
    send_on_click(&prev_btn, &tx, Cmd::Prev);
    send_on_click(&shuffle_btn, &tx, Cmd::ToggleShuffle);
    send_on_click(&repeat_btn, &tx, Cmd::CycleRepeat);

    // Raccourcis clavier : Ctrl+S = shuffle, Ctrl+R = cycler la répétition.
    {
        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Global);
        let mk = |key: gtk::gdk::Key, cmd: Cmd| {
            let action = gtk::CallbackAction::new(glib::clone!(
                #[strong]
                cmd_tx,
                move |_, _| {
                    let _ = cmd_tx.send(cmd.clone());
                    glib::Propagation::Proceed
                }
            ));
            gtk::Shortcut::new(Some(gtk::KeyvalTrigger::new(key, gtk::gdk::ModifierType::CONTROL_MASK)), Some(action))
        };
        keys.add_shortcut(mk(gtk::gdk::Key::s, Cmd::ToggleShuffle));
        keys.add_shortcut(mk(gtk::gdk::Key::r, Cmd::CycleRepeat));
        window.add_controller(keys);
    }
}

/// Volume : curseur et bouton muet (un seul point d'entrée, `value_changed`).
pub(crate) fn wire_volume(ui: &Ui) {
    let Ui { mute_btn, volume, tx, ev_tx, .. } = ui.clone();
    // --- Volume (curseur + mute) : un seul point d'entrée, `value_changed`
    let pre_mute = Rc::new(Cell::new(1.0_f64));
    volume.connect_value_changed(glib::clone!(
        #[strong]
        tx,
        #[strong]
        ev_tx,
        #[strong]
        mute_btn,
        #[strong]
        pre_mute,
        move |s| {
            let v = s.value();
            if v > 0.001 {
                pre_mute.set(v);
            }
            mute_btn.set_icon_name(volume_icon(v));
            let _ = tx.send(Cmd::Volume(v as f32));
            let _ = ev_tx.try_send(Event::Volume(v)); // pour MPRIS
        }
    ));
    mute_btn.connect_clicked(glib::clone!(
        #[strong]
        volume,
        #[strong]
        pre_mute,
        move |_| {
            if volume.value() > 0.001 {
                volume.set_value(0.0);
            } else {
                volume.set_value(pre_mute.get());
            }
        }
    ));
}

/// Barre de progression : déplacement dans le morceau, temporisé.
pub(crate) fn wire_progress(ui: &Ui) {
    let Ui { elapsed, progress, seeking, tx, .. } = ui.clone();
    // --- Barre de progression : `change_value` ne se déclenche que sur action de
    // l'utilisateur. On temporise pour ne chercher qu'une fois quand on glisse.
    let seek_gen = Rc::new(Cell::new(0_u32));
    progress.connect_change_value(glib::clone!(
        #[strong]
        tx,
        #[strong]
        seeking,
        #[strong]
        seek_gen,
        #[strong]
        elapsed,
        move |scale, _, value| {
            let value = value.clamp(0.0, scale.adjustment().upper());
            seeking.set(true);
            elapsed.set_label(&fmt_duration(value));
            let id = seek_gen.get().wrapping_add(1);
            seek_gen.set(id);
            glib::timeout_add_local_once(
                SEEK_DELAY,
                glib::clone!(
                    #[strong]
                    tx,
                    #[strong]
                    seeking,
                    #[strong]
                    seek_gen,
                    move || {
                        if seek_gen.get() == id {
                            let _ = tx.send(Cmd::Seek(value));
                            seeking.set(false);
                        }
                    }
                ),
            );
            glib::Propagation::Proceed
        }
    ));
}

/// Boutons « + » : ajout à une playlist locale (barre du bas et en-tête).
pub(crate) fn wire_add_buttons(ui: &Ui) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui { album_header, state, add_now_btn, tracks, now_idx, current_page_url, ev_tx, .. } = ui.clone();
    // --- « + » barre du bas : ajoute le morceau en cours (sa page /track/… si connue,
    // sinon l'album du morceau) à une playlist locale.
    add_now_btn.connect_clicked(glib::clone!(
        #[strong]
        tracks,
        #[strong]
        now_idx,
        #[strong]
        current_page_url,
        #[strong]
        state,
        #[strong]
        ev_tx,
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
    ));
    // --- « + » de l'en-tête : ajoute l'album affiché à une playlist locale.
    album_header.add_btn.connect_clicked(glib::clone!(
        #[strong]
        current_page_url,
        #[strong]
        state,
        #[strong]
        ev_tx,
        move |b| {
            let url = current_page_url.borrow().clone();
            if local::page_kind(&url).is_some() {
                add_local_popover(b, url, ev_tx.clone(), state.clone()).popup();
            }
        }
    ));
    // --- ♥ de l'en-tête : ajoute l'album affiché aux souhaits Bandcamp, ou l'en retire s'il y est déjà.
    // (Même action que l'entrée « Ajouter aux souhaits » des menus contextuels : voir `toggle_wishlist`.)
    album_header.wish_btn.connect_clicked(glib::clone!(
        #[strong]
        ui,
        #[strong]
        album_header,
        #[strong]
        current_page_url,
        move |b| {
            let url = current_page_url.borrow().clone();
            let title = album_header.title.label().to_string();
            if toggle_wishlist(&ui, url, title) {
                b.set_sensitive(false); // réactivé par `Event::Wishlisted`
            }
        }
    ));
}

/// Recherche dans la file de lecture.
pub(crate) fn wire_queue_search(ui: &Ui) {
    let Ui { queue_search, tracks, rows, .. } = ui.clone();
    // --- Recherche dans la file de lecture (lignes filtrées, insensible casse/accents)
    queue_search.connect_search_changed(glib::clone!(
        #[strong]
        tracks,
        #[strong]
        rows,
        move |s| {
            let q = library::fold(s.text().trim());
            let tr = tracks.borrow();
            for (i, (row, _)) in rows.borrow().iter().enumerate() {
                let Some(t) = tr.get(i) else { continue };
                let visible = q.is_empty() || library::words_match(&library::fold(&format!("{} {} {}", t.title, t.artist, t.album)), &q);
                row.set_visible(visible);
            }
        }
    ));
}

/// Affiche dans l'Explorer les albums d'un artiste (`url` : racine de son site). `set_text` émet `search-changed`, dont l'anti-rebond
/// relancerait une recherche : `artist_guard` garde le nom affiché et `search_gen` annule le délai déjà programmé.
fn show_artist(
    xv: &ExplorerView,
    artist_guard: &RefCell<String>,
    search_gen: &Cell<u32>,
    request_artist: &Rc<dyn Fn(String, String)>,
    url: String,
    name: String,
) {
    *artist_guard.borrow_mut() = name.clone();
    xv.search.set_text(&name);
    search_gen.set(search_gen.get().wrapping_add(1));
    xv.status.set_label(&format!("Albums de {name}…"));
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
    let Ui { album_header, xv, view_stack, header_url, current_page_url, artist_guard, search_gen, ev_tx, .. } = ui.clone();
    let Actions { load_url, request_artist, .. } = act.clone();
    *xv.row_menu.borrow_mut() = Some(make_row_menu(ui, act));
    // ▶ des lignes : album / morceau -> lecture ; artiste -> on lit d'abord la liste de ses sorties (réseau,
    // en arrière-plan), puis `Event::ArtistUrls` lance la lecture de toute la file.
    let play_row: Rc<dyn Fn(XKind, String, String)> = Rc::new(glib::clone!(
        #[strong]
        load_url,
        #[strong]
        ev_tx,
        move |kind: XKind, url: String, title: String| {
            if kind != XKind::Artist {
                load_url(url);
                return;
            }
            let _ = ev_tx.try_send(Event::Info(format!("Recherche des albums de {title}…")));
            spawn_event(&ev_tx, move || {
                let result = discover::artist_albums(&url, &title)
                    .map(|hits| hits.into_iter().filter(|h| matches!(h.kind, 'a' | 't')).map(|h| h.url).collect::<Vec<_>>())
                    .map_err(err_text);
                Event::ArtistUrls { name: title, result }
            });
        }
    ));
    *xv.play_row.borrow_mut() = Some(play_row);
    // Clic sur une ligne : album/morceau -> lecture ; artiste -> liste de ses sorties.
    xv.view.connect_activate(glib::clone!(
        #[strong]
        xv,
        #[strong]
        load_url,
        #[strong]
        request_artist,
        #[strong]
        search_gen,
        #[strong]
        artist_guard,
        move |_, pos| {
            let Some(obj) = xv.shown.item(pos).and_downcast::<glib::BoxedAnyObject>() else { return };
            let row = obj.borrow::<XRow>();
            if row.kind == XKind::Artist {
                show_artist(&xv, &artist_guard, &search_gen, &request_artist, row.url.clone(), row.title.clone());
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
        xv,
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
            view_stack.set_visible_child_name("explorer");
            show_artist(&xv, &artist_guard, &search_gen, &request_artist, bandcamp::origin_of(&page), name);
        }
    ));
}

/// Explorer : champ de recherche de l'en-tête (avec debounce) et choix du type Tout / Artistes / Albums / Morceaux.
/// Dès qu'on y saisit quelque chose, l'onglet Explorer passe au premier plan, sans attendre le délai.
fn wire_explorer_search(ui: &Ui, act: &Actions) {
    let Ui { xv, artist_guard, search_gen, view_stack, .. } = ui.clone();
    let Actions { request_search, request_discover, .. } = act.clone();
    // Changer de genre dans une recherche relance la recherche (le filtre est côté serveur). Dans la vue d'un artiste,
    // le filtre est local et déjà appliqué par `explorer`.
    for (_, btn) in &xv.kind_btns {
        btn.connect_toggled(glib::clone!(
            #[strong]
            xv,
            #[strong]
            request_search,
            move |b| {
                let text = xv.search.text().trim().to_string();
                if b.is_active() && xv.kind_bar.is_visible() && !xv.artist_view.get() && !text.is_empty() {
                    request_search(text);
                }
            }
        ));
    }
    // --- Onglet Explorer : recherche globale + discover (requêtes en arrière-plan)
    // Artiste : liste de ses sorties (grille #music-grid : /album/ + /track/).
    // Recherche : debounce `SEARCH_DEBOUNCE` ; champ vide = retour au discover.
    xv.search.connect_search_changed(glib::clone!(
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
                view_stack.set_visible_child_name("explorer");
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
                        if !shown_artist.is_empty() && library::fold(&text) == library::fold(&shown_artist) {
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
    let Ui { xv, x_state, ev_tx, .. } = ui.clone();
    let Actions { request_discover, .. } = act.clone();
    // Filtres discover : combos = relance page 0 ; champs texte = Entrée ; bouton refresh.
    for combo in [&xv.sort, &xv.time] {
        combo.connect_notify_local(
            Some("selected"),
            glib::clone!(
                #[strong]
                request_discover,
                move |_, _| request_discover(0, false)
            ),
        );
    }
    xv.tag.connect_activate(glib::clone!(
        #[strong]
        request_discover,
        move |_| request_discover(0, false)
    ));
    wire_explorer_location(&xv, &ev_tx, &request_discover);
    // Tag : changement de texte (même sans Entrée) = relance avec debounce.
    let tag_debounce = Debounce::default();
    xv.tag.connect_changed(glib::clone!(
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
    xv.refresh_btn.connect_clicked(glib::clone!(
        #[strong]
        request_discover,
        move |_| request_discover(0, false)
    ));
    xv.more_btn.connect_clicked(glib::clone!(
        #[strong]
        request_discover,
        #[strong]
        x_state,
        move |_| {
            // x_state contient la prochaine page non lue (peut être > page demandée
            // si des filtres ont forcé le balayage de plusieurs pages).
            let (page, _) = *x_state.borrow();
            request_discover(page, true);
        }
    ));
}

/// Champ « Lieu » de l'Explorer : Entrée relance la recherche ; la frappe propose des villes (recherche de lieux, avec debounce) ;
/// en choisir une filtre côté serveur par son identifiant.
fn wire_explorer_location(xv: &Rc<ExplorerView>, ev_tx: &async_channel::Sender<Event>, request_discover: &Rc<dyn Fn(u32, bool)>) {
    xv.loc.connect_activate(glib::clone!(
        #[strong]
        xv,
        #[strong]
        request_discover,
        move |_| {
            xv.loc_pop.popdown();
            request_discover(0, false);
        }
    ));
    // Champ « Lieu » : la frappe propose des villes (recherche de lieux, avec debounce) ; en choisir une filtre côté
    // serveur par son identifiant. Entrée sans choix = filtre sur le texte, côté client, comme avant.
    let loc_debounce = Debounce::default();
    xv.loc.connect_changed(glib::clone!(
        #[strong]
        xv,
        #[strong]
        ev_tx,
        #[strong]
        request_discover,
        move |e| {
            if xv.loc_silent.get() {
                return;
            }
            xv.loc_id.set(0); // le texte a changé : le lieu choisi ne vaut plus
            let text = e.text().trim().to_string();
            loc_debounce.call(
                PLACE_DEBOUNCE,
                glib::clone!(
                    #[strong]
                    xv,
                    #[strong]
                    ev_tx,
                    #[strong]
                    request_discover,
                    move || {
                        if text.is_empty() {
                            xv.loc_pop.popdown();
                            request_discover(0, false); // champ vidé : retour à « partout »
                        } else if text.chars().count() < 2 {
                            xv.loc_pop.popdown();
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
    xv.loc_list.connect_row_activated(glib::clone!(
        #[strong]
        xv,
        #[strong]
        request_discover,
        move |_, row| {
            let Some(place) = xv.loc_places.borrow().get(row.index() as usize).cloned() else { return };
            xv.loc_silent.set(true);
            xv.loc.set_text(&place.fullname);
            xv.loc.set_position(-1);
            xv.loc_silent.set(false);
            xv.loc_id.set(place.id);
            xv.loc_pop.popdown();
            request_discover(0, false);
        }
    ));
}

/// Téléchargement mp3 de l'album affiché et dossier de téléchargement (entrée du menu d'en-tête).
pub(crate) fn wire_downloads(ui: &Ui) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui { account_btn, dir_item, album_header, current_page_url, batch_banner, batch_stop, .. } = ui.clone();
    // --- Téléchargement (album seul ou lot) : le bouton du bandeau demande l'arrêt (effectif après la piste en cours).
    batch_banner.connect_button_clicked(glib::clone!(
        #[strong]
        batch_banner,
        move |_| {
            batch_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            batch_banner.set_title("Annulation après la piste en cours…");
            batch_banner.set_button_label(None);
        }
    ));
    // --- Explorer : le bouton ⤓ télécharge les résultats affichés (même confirmation et même bandeau que les autres lots).
    // Deux boutons, une action : celui du discover (ligne des filtres) et celui de la recherche (ligne Tout / Albums / Morceaux).
    for btn in [&ui.xv.dl_btn, &ui.xv.kind_dl_btn] {
        btn.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| download_explorer_results(&ui, &ui.xv)
        ));
    }
    // --- Téléchargement de l'album affiché en mp3 (hors ligne), dans le dossier de téléchargement
    album_header.dl_btn.connect_clicked(glib::clone!(
        #[strong]
        current_page_url,
        #[strong]
        ui,
        move |_| {
            let url = current_page_url.borrow().clone();
            if local::page_kind(&url).is_none() {
                return;
            }
            download_page(&ui, url);
        }
    ));
    // --- Dossier de téléchargement mp3 (entrée du menu d'en-tête)
    dir_item.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |_| {
            account_btn.popdown();
            choose_download_dir(&ui);
        }
    ));
}

/// Onglets, dans l'ordre de `Ui::build` : Ctrl+1 … Ctrl+6 (Lecteur, Collection, Souhaits, Playlists, Téléchargés, Explorer).
const TABS: [&str; 6] = ["player", "collection", "wishlist", "playlists", "local", "explorer"];

/// Champs de l'onglet affiché : (champ de recherche, autres champs de filtre).
fn tab_fields(ui: &Ui, tab: &str) -> Option<(gtk::SearchEntry, Vec<gtk::Entry>)> {
    match tab {
        "player" => Some((ui.queue_search.clone(), vec![])),
        "collection" => Some((ui.col_view.search.clone(), vec![ui.col_view.tag.clone(), ui.col_view.loc.clone()])),
        "wishlist" => Some((ui.wish_view.search.clone(), vec![ui.wish_view.tag.clone(), ui.wish_view.loc.clone()])),
        "playlists" => Some((ui.pl_view.search.clone(), vec![])),
        "local" => Some((ui.local_view.search.clone(), vec![])),
        "explorer" => Some((ui.xv.search.clone(), vec![ui.xv.tag.clone(), ui.xv.loc.clone()])),
        _ => None,
    }
}

/// Vide un champ ; vrai s'il contenait quelque chose.
fn clear_text(e: &impl IsA<gtk::Editable>) -> bool {
    if e.text().is_empty() {
        return false;
    }
    e.set_text("");
    true
}

/// Raccourcis de navigation (Ctrl+S / Ctrl+R sont dans `wire_playback`) :
/// Espace = lecture/pause (hors champ de texte), Ctrl+F = recherche de l'onglet, Échap = vider les filtres de l'onglet,
/// Ctrl+1…6 = onglets.
pub(crate) fn wire_shortcuts(ui: &Ui) {
    use gtk::gdk::{Key, ModifierType as M};

    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence

    // Phase de capture (avant le widget qui a le focus) : Ctrl+chiffre, Ctrl+F et Échap. Échap ne passe en priorité que
    // s'il y a quelque chose à vider ; sinon l'événement continue (popovers, boîtes de dialogue…).
    let capture = gtk::EventControllerKey::new();
    capture.set_propagation_phase(gtk::PropagationPhase::Capture);
    capture.connect_key_pressed(glib::clone!(
        #[strong]
        ui,
        move |_, keyval, keycode, state| {
            let ctrl_only = state.contains(M::CONTROL_MASK) && !state.intersects(M::ALT_MASK | M::SUPER_MASK | M::SHIFT_MASK);
            let no_mod = !state.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK | M::SHIFT_MASK);
            if ctrl_only {
                // Touche physique « 1 » … « 6 » (codes 10 à 15) : marche aussi en AZERTY, où Ctrl+& n'est pas Ctrl+1 ;
                // repli sur le caractère (pavé numérique).
                let by_code = if (10..=15).contains(&keycode) { Some((keycode - 10) as usize) } else { None };
                let by_char = keyval.to_unicode().and_then(|c| c.to_digit(10)).filter(|d| (1..=6).contains(d)).map(|d| d as usize - 1);
                if let Some(i) = by_code.or(by_char) {
                    ui.view_stack.set_visible_child_name(TABS[i]);
                    return glib::Propagation::Stop;
                }
                if keyval == Key::f || keyval == Key::F {
                    let tab = ui.view_stack.visible_child_name().unwrap_or_default();
                    if let Some((search, _)) = tab_fields(&ui, &tab) {
                        search.grab_focus();
                        search.select_region(0, -1);
                    }
                    return glib::Propagation::Stop;
                }
            }
            if no_mod && keyval == Key::Escape {
                let tab = ui.view_stack.visible_child_name().unwrap_or_default();
                if let Some((search, others)) = tab_fields(&ui, &tab) {
                    let mut cleared = clear_text(&search);
                    for e in &others {
                        cleared |= clear_text(e);
                    }
                    if cleared {
                        return glib::Propagation::Stop;
                    }
                }
            }
            glib::Propagation::Proceed
        }
    ));
    ui.window.add_controller(capture);

    // Phase normale (après le widget qui a le focus) : un champ de texte garde ses espaces, un bouton garde son activation ;
    // seul un Espace que personne n'a pris arrive ici.
    let bubble = gtk::EventControllerKey::new();
    let tx = ui.tx.clone();
    bubble.connect_key_pressed(move |_, keyval, _, state| {
        if keyval == Key::space && !state.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK) {
            let _ = tx.send(Cmd::Toggle);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    ui.window.add_controller(bubble);
}
