//! Câblage des signaux : chaque fonction relie un groupe de widgets à ses actions.

use crate::prelude::*;

/// Champ d'URL et bouton « Charger ».
pub(crate) fn wire_header(ui: &Ui, act: &Actions) {
    let Ui { entry, load_btn, .. } = ui.clone();
    let Actions { load_url, .. } = act.clone();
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
}

/// Création d'une playlist locale (onglet Local).
pub(crate) fn wire_local(ui: &Ui) {
    let Ui { local_view, ev_tx, .. } = ui.clone();
    // --- Création d'une playlist locale depuis l'onglet Local
    let create_local: Rc<dyn Fn()> = {
        let (lv, ev_tx) = (local_view.clone(), ev_tx.clone());
        Rc::new(move || {
            let name = lv.new_entry.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            lv.new_entry.set_text("");
            let r = local::create(&name).map(|_| format!("Playlist « {name} » créée")).map_err(|e| format!("{e:#}"));
            let _ = ev_tx.try_send(Event::Local(r));
        })
    };
    local_view.create_btn.connect_clicked({
        let f = create_local.clone();
        move |_| f()
    });
    local_view.new_entry.connect_activate(move |_| create_local());
}

/// Collection et Souhaits : actualisation et clic sur une ligne.
pub(crate) fn wire_lists(ui: &Ui, act: &Actions) {
    let Ui { col_view, wish_view, ev_tx, .. } = ui.clone();
    let Actions { load_url, load_artist, request, .. } = act.clone();
    let row_menu = make_row_menu(ui, act); // menu contextuel (clic droit / ⋮) des lignes
    for lv in [&col_view, &wish_view] {
        let kind = lv.kind;
        *lv.row_menu.borrow_mut() = Some(row_menu.clone());
        // Bouton ▶ des lignes d'artiste.
        *lv.play_artist.borrow_mut() = Some(load_artist.clone());
        // Champ « Lieu » : les lieux manquants sont lus en arrière-plan (voir `sync_locations`).
        // Ce gestionnaire est connecté après celui de `build_list_page`, qui a déjà mis la requête à jour.
        // Même anti-rebond que le refiltrage : la lecture ne démarre qu'à la fin de la frappe.
        lv.loc.connect_changed({
            let (col, wish, ev_tx, debounce) = (col_view.clone(), wish_view.clone(), ev_tx.clone(), Debounce::default());
            move |_| {
                let (col, wish, ev_tx) = (col.clone(), wish.clone(), ev_tx.clone());
                debounce.call(FILTER_DEBOUNCE, move || sync_locations(&col, &wish, &ev_tx));
            }
        });
        // Champ « Tag » : les tags manquants sont lus en arrière-plan (voir `sync_tags`).
        lv.tag.connect_changed({
            let (col, wish, ev_tx, debounce) = (col_view.clone(), wish_view.clone(), ev_tx.clone(), Debounce::default());
            move |_| {
                let (col, wish, ev_tx) = (col.clone(), wish.clone(), ev_tx.clone());
                debounce.call(FILTER_DEBOUNCE, move || sync_tags(&col, &wish, &ev_tx));
            }
        });
        lv.refresh_btn.connect_clicked({
            let r = request.clone();
            move |_| r(kind, true)
        });
        if kind == ListKind::Collection {
            lv.dl_btn.connect_clicked({
                let (ui, lv) = (ui.clone(), lv.clone());
                move |_| download_displayed(&ui, &lv)
            });
        }
        lv.view.connect_activate({
            let (lv, load_url) = (lv.clone(), load_url.clone());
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
        });
    }
}

/// Playlists du compte : actualisation, pagination, clic sur une ligne.
pub(crate) fn wire_playlists(ui: &Ui, act: &Actions) {
    let Ui { pl_view, .. } = ui.clone();
    let Actions { load_playlist, request_playlists, .. } = act.clone();
    pl_view.refresh_btn.connect_clicked({
        let r = request_playlists.clone();
        move |_| r(false)
    });
    pl_view.more_btn.connect_clicked({
        let r = request_playlists.clone();
        move |_| r(true)
    });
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
}

/// Bouton de compte (connexion / déconnexion) et vérification de la session au démarrage.
pub(crate) fn wire_account(ui: &Ui) {
    let Ui { account_btn, state, window, ev_tx, .. } = ui.clone();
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
                    // Trousseau (D-Bus : peut attendre un déverrouillage) et suppression du cache
                    // de listes : jamais dans le fil de l'interface, sous peine de geler la fenêtre.
                    let ev_tx = ev_tx.clone();
                    thread::spawn(move || {
                        secrets::delete();
                        library::clear();
                        let _ = ev_tx.send_blocking(Event::NoAccount);
                    });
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
}

/// Boutons de lecture, lecture aléatoire, répétition et raccourcis clavier.
pub(crate) fn wire_playback(ui: &Ui) {
    let Ui { prev_btn, play_btn, next_btn, shuffle_btn, repeat_btn, window, tx, cmd_tx, .. } = ui.clone();
    // --- Contrôles de lecture
    play_btn.connect_clicked({
        let tx = tx.clone();
        move |_| {
            let _ = tx.send(Cmd::Toggle);
        }
    });
    next_btn.connect_clicked({
        let tx = tx.clone();
        move |_| {
            let _ = tx.send(Cmd::Next);
        }
    });
    prev_btn.connect_clicked({
        let tx = tx.clone();
        move |_| {
            let _ = tx.send(Cmd::Prev);
        }
    });
    shuffle_btn.connect_clicked({
        let tx = tx.clone();
        move |_| {
            let _ = tx.send(Cmd::ToggleShuffle);
        }
    });
    repeat_btn.connect_clicked({
        let tx = tx.clone();
        move |_| {
            let _ = tx.send(Cmd::CycleRepeat);
        }
    });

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
}

/// Volume : curseur et bouton muet (un seul point d'entrée, `value_changed`).
pub(crate) fn wire_volume(ui: &Ui) {
    let Ui { mute_btn, volume, tx, ev_tx, .. } = ui.clone();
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
}

/// Barre de progression : déplacement dans le morceau, temporisé.
pub(crate) fn wire_progress(ui: &Ui) {
    let Ui { elapsed, progress, seeking, tx, .. } = ui.clone();
    // --- Barre de progression : `change_value` ne se déclenche que sur action de
    // l'utilisateur. On temporise (200 ms) pour ne chercher qu'une fois quand on glisse.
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
}

/// Boutons « + » : ajout à une playlist locale (barre du bas et en-tête).
pub(crate) fn wire_add_buttons(ui: &Ui) {
    let Ui { album_header, state, add_now_btn, tracks, now_idx, current_page_url, ev_tx, .. } = ui.clone();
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
    // --- ♥ de l'en-tête : ajoute l'album affiché aux souhaits Bandcamp, ou l'en retire s'il y est déjà.
    // (Même action que l'entrée « Ajouter aux souhaits » des menus contextuels : voir `toggle_wishlist`.)
    album_header.wish_btn.connect_clicked({
        let (ui, album_header, current_page_url) = (ui.clone(), album_header.clone(), current_page_url.clone());
        move |b| {
            let url = current_page_url.borrow().clone();
            let title = album_header.title.label().to_string();
            if toggle_wishlist(&ui, url, title) {
                b.set_sensitive(false); // réactivé par `Event::Wishlisted`
            }
        }
    });
}

/// Recherche dans la file de lecture.
pub(crate) fn wire_queue_search(ui: &Ui) {
    let Ui { queue_search, tracks, rows, .. } = ui.clone();
    // --- Recherche dans la file de lecture (lignes filtrées, insensible casse/accents)
    queue_search.connect_search_changed({
        let (tracks, rows) = (tracks.clone(), rows.clone());
        move |s| {
            let q = library::fold(s.text().trim());
            let tr = tracks.borrow();
            for (i, (row, _)) in rows.borrow().iter().enumerate() {
                let Some(t) = tr.get(i) else { continue };
                let visible = q.is_empty() || library::words_match(&library::fold(&format!("{} {} {}", t.title, t.artist, t.album)), &q);
                row.set_visible(visible);
            }
        }
    });
}

/// Onglet Explorer : recherche, filtres, pagination, clic sur une ligne ou sur le nom de l'artiste.
pub(crate) fn wire_explorer(ui: &Ui, act: &Actions) {
    let Ui { album_header, xv, view_stack, header_url, current_page_url, artist_guard, x_state, search_gen, ev_tx, .. } = ui.clone();
    let Actions { load_url, request_discover, request_search, request_artist, .. } = act.clone();
    *xv.row_menu.borrow_mut() = Some(make_row_menu(ui, act));
    // ▶ des lignes : album / morceau -> lecture ; artiste -> on lit d'abord la liste de ses sorties (réseau,
    // en arrière-plan), puis `Event::ArtistUrls` lance la lecture de toute la file.
    *xv.play_row.borrow_mut() = Some({
        let (load_url, ev_tx) = (load_url.clone(), ev_tx.clone());
        Rc::new(move |kind: char, url: String, title: String| {
            if kind != 'b' {
                load_url(url);
                return;
            }
            let _ = ev_tx.try_send(Event::Info(format!("Recherche des albums de {title}…")));
            let ev_tx = ev_tx.clone();
            thread::spawn(move || {
                let result = discover::artist_albums(&url, &title)
                    .map(|hits| hits.into_iter().filter(|h| matches!(h.kind, 'a' | 't')).map(|h| h.url).collect::<Vec<_>>())
                    .map_err(|e| format!("{e:#}"));
                let _ = ev_tx.send_blocking(Event::ArtistUrls { name: title, result });
            });
        }) as Rc<dyn Fn(char, String, String)>
    });
    // Changer de genre dans une recherche relance la recherche (le filtre est côté serveur). Dans la vue d'un artiste,
    // le filtre est local et déjà appliqué par `explorer`.
    for (_, btn) in &xv.kind_btns {
        btn.connect_toggled({
            let (xv, request_search) = (xv.clone(), request_search.clone());
            move |b| {
                let text = xv.search.text().trim().to_string();
                if b.is_active() && xv.kind_bar.is_visible() && !xv.artist_view.get() && !text.is_empty() {
                    request_search(text);
                }
            }
        });
    }
    // --- Onglet Explorer : recherche globale + discover (requêtes en arrière-plan)
    // Artiste : liste de ses sorties (grille #music-grid : /album/ + /track/).
    // Recherche : debounce 300 ms ; champ vide = retour au discover.
    xv.search.connect_search_changed({
        let (search_gen, request_search, request_discover, artist_guard) =
            (search_gen.clone(), request_search.clone(), request_discover.clone(), artist_guard.clone());
        move |s| {
            let id = search_gen.get().wrapping_add(1);
            search_gen.set(id);
            let text = s.text().to_string();
            let (rs, rd, gen, guard) = (request_search.clone(), request_discover.clone(), search_gen.clone(), artist_guard.clone());
            glib::timeout_add_local_once(Duration::from_millis(300), move || {
                if gen.get() == id {
                    // Vue artiste en cours : une recherche avec le même nom est ignorée.
                    let g = guard.borrow().clone();
                    if !g.is_empty() && bandoxyde::library::fold(&text) == bandoxyde::library::fold(&g) {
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
    xv.tag.connect_activate({
        let rd = request_discover.clone();
        move |_| rd(0, false)
    });
    xv.loc.connect_activate({
        let (rd, pop) = (request_discover.clone(), xv.loc_pop.clone());
        move |_| {
            pop.popdown();
            rd(0, false);
        }
    });
    // Champ « Lieu » : la frappe propose des villes (recherche de lieux, debounce 350 ms) ; en choisir une filtre côté
    // serveur par son identifiant. Entrée sans choix = filtre sur le texte, côté client, comme avant.
    xv.loc.connect_changed({
        let (xv, ev_tx, rd) = (xv.clone(), ev_tx.clone(), request_discover.clone());
        let gen = Rc::new(Cell::new(0_u32));
        move |e| {
            if xv.loc_silent.get() {
                return;
            }
            xv.loc_id.set(0); // le texte a changé : le lieu choisi ne vaut plus
            let text = e.text().trim().to_string();
            let id = gen.get().wrapping_add(1);
            gen.set(id);
            let (xv, ev_tx, rd, gen) = (xv.clone(), ev_tx.clone(), rd.clone(), gen.clone());
            glib::timeout_add_local_once(Duration::from_millis(350), move || {
                if gen.get() != id {
                    return;
                }
                if text.is_empty() {
                    xv.loc_pop.popdown();
                    rd(0, false); // champ vidé : retour à « partout »
                } else if text.chars().count() < 2 {
                    xv.loc_pop.popdown();
                } else {
                    thread::spawn(move || {
                        let result = discover::search_places(&text, 10).map_err(|e| format!("{e:#}"));
                        let _ = ev_tx.send_blocking(Event::Places { query: text, result });
                    });
                }
            });
        }
    });
    xv.loc_list.connect_row_activated({
        let (xv, rd) = (xv.clone(), request_discover.clone());
        move |_, row| {
            let Some(place) = xv.loc_places.borrow().get(row.index() as usize).cloned() else { return };
            xv.loc_silent.set(true);
            xv.loc.set_text(&place.fullname);
            xv.loc.set_position(-1);
            xv.loc_silent.set(false);
            xv.loc_id.set(place.id);
            xv.loc_pop.popdown();
            rd(0, false);
        }
    });
    // Tag : changement de texte (même sans Entrée) = relance avec debounce 500 ms.
    let tag_gen = Rc::new(Cell::new(0_u32));
    xv.tag.connect_changed({
        let (rd, gen) = (request_discover.clone(), tag_gen.clone());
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
    xv.refresh_btn.connect_clicked({
        let rd = request_discover.clone();
        move |_| rd(0, false)
    });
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
            let Some(obj) = xv.shown.item(pos).and_downcast::<glib::BoxedAnyObject>() else { return };
            let row = obj.borrow::<XRow>();
            if row.kind == 'b' {
                // Artiste : affiche ses albums. Le set_text émet search-changed (debounce
                // programmé) : on bump la génération + garde-fou pour garder la vue artiste.
                let q = row.title.clone();
                let url = row.url.clone();
                *artist_guard.borrow_mut() = q.clone();
                xv.search.set_text(&q);
                search_gen.set(search_gen.get().wrapping_add(1));
                xv.status.set_label(&format!("Albums de {q}…"));
                request_artist(url, q);
            } else if !row.url.is_empty() {
                load_url(row.url.clone());
            }
        }
    });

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
                if h.is_empty() {
                    current_page_url.borrow().clone()
                } else {
                    h
                }
            };
            if page.is_empty() {
                return;
            }
            let url = bandcamp::origin_of(&page);
            view_stack.set_visible_child_name("explorer");
            *artist_guard.borrow_mut() = name.clone();
            xv.search.set_text(&name);
            // Annule le debounce de recherche déclenché par le set_text.
            search_gen.set(search_gen.get().wrapping_add(1));
            xv.status.set_label(&format!("Albums de {name}…"));
            request_artist(url, name);
        }
    });
}

/// Téléchargement mp3 de l'album affiché et dossier par défaut.
pub(crate) fn wire_downloads(ui: &Ui) {
    let Ui { album_header, state, window, current_page_url, downloading, ev_tx, batch_banner, batch_stop, .. } = ui.clone();
    // --- Téléchargement en lot : le bouton du bandeau demande l'arrêt (effectif après l'album en cours).
    batch_banner.connect_button_clicked({
        let batch_banner = batch_banner.clone();
        move |_| {
            batch_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            batch_banner.set_title("Annulation après l'album en cours…");
            batch_banner.set_button_label(None);
        }
    });
    // --- Téléchargement de l'album affiché en mp3 (hors ligne), dossier au choix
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
            let root = bandoxyde::config::download_dir();
            let dlg = gtk::FileDialog::builder()
                .title("Dossier de téléchargement (mp3)")
                .modal(true)
                .initial_folder(&gtk::gio::File::for_path(root))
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
                        let dir = offline::download_album(&album, &dest)?;
                        Ok(format!("« {} » téléchargé : {} ({} piste(s) mp3)", album.info.title, dir.display(), album.tracks.len()))
                    })();
                    let _ = ev_tx2.send_blocking(Event::Toast(r.map_err(|e| format!("{e:#}"))));
                });
            });
        }
    });

    // Dossier de téléchargement mp3 par défaut : enregistré dans ~/.config/bandoxyde/config.json.
    album_header.dir_btn.connect_clicked({
        let (ev_tx, window) = (ev_tx.clone(), window.clone());
        move |_| {
            let current = bandoxyde::config::download_dir();
            let dlg = gtk::FileDialog::builder()
                .title("Dossier de téléchargement mp3 par défaut")
                .modal(true)
                .initial_folder(&gtk::gio::File::for_path(current))
                .build();
            let ev_tx = ev_tx.clone();
            dlg.select_folder(Some(&window), None::<&gtk::gio::Cancellable>, move |res| {
                let Ok(file) = res else { return };
                let Some(p) = file.path() else { return };
                let msg = match bandoxyde::config::set_download_dir(&p) {
                    Ok(()) => Ok(format!("Dossier de téléchargement par défaut : {}", p.display())),
                    Err(e) => Err(format!("Erreur : {e:#}")),
                };
                let _ = ev_tx.send_blocking(Event::Toast(msg));
            });
        }
    });
}

/// Onglets, dans l'ordre de `Ui::build` : Ctrl+1 … Ctrl+6.
const TABS: [&str; 6] = ["player", "collection", "wishlist", "playlists", "local", "explorer"];

/// Champs de l'onglet affiché : (champ de recherche, autres champs de filtre).
fn tab_fields(ui: &Ui, tab: &str) -> Option<(gtk::SearchEntry, Vec<gtk::Entry>)> {
    match tab {
        "player" => Some((ui.queue_search.clone(), vec![])),
        "collection" => Some((ui.col_view.search.clone(), vec![ui.col_view.tag.clone(), ui.col_view.loc.clone()])),
        "wishlist" => Some((ui.wish_view.search.clone(), vec![ui.wish_view.tag.clone(), ui.wish_view.loc.clone()])),
        "playlists" => Some((ui.pl_view.search.clone(), vec![])),
        "local" => Some((ui.local_view.albums_search.clone(), vec![])),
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

    // Phase de capture (avant le widget qui a le focus) : Ctrl+chiffre, Ctrl+F et Échap. Échap ne passe en priorité que
    // s'il y a quelque chose à vider ; sinon l'événement continue (popovers, boîtes de dialogue…).
    let capture = gtk::EventControllerKey::new();
    capture.set_propagation_phase(gtk::PropagationPhase::Capture);
    capture.connect_key_pressed({
        let ui = ui.clone();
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
    });
    ui.window.add_controller(capture);

    // Phase normale (après le widget qui a le focus) : un champ de texte garde ses espaces, un bouton garde son activation ;
    // seul un Espace que personne n'a pris arrive ici.
    let bubble = gtk::EventControllerKey::new();
    bubble.connect_key_pressed({
        let tx = ui.tx.clone();
        move |_, keyval, _, state| {
            if keyval == Key::space && !state.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK) {
                let _ = tx.send(Cmd::Toggle);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    });
    ui.window.add_controller(bubble);
}
