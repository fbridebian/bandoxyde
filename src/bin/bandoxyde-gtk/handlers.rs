//! Gestionnaires d'événements : tout ce que le thread audio et les tâches de fond renvoient à l'interface.

use crate::prelude::*;

/// Aiguille un événement vers le gestionnaire de son thème.
pub(crate) async fn handle_event(ui: &Ui, act: &Actions, mpris: &Option<MprisPlayer>, ev: Event) {
    match ev {
        Event::Now(_) | Event::Paused(_) | Event::Position(_) | Event::Seeked(_) | Event::Volume(_) | Event::Modes(..) | Event::Ended => {
            on_playback(ui, mpris, ev).await
        }
        Event::Tracks(_) | Event::Queue(_) | Event::AlbumInfo { .. } => on_album(ui, ev),
        Event::ShowLogin | Event::NoAccount | Event::Account(_) => on_account(ui, act, ev),
        Event::ListMsg { .. }
        | Event::SyncDone { .. }
        | Event::Playlists { .. }
        | Event::Location(..)
        | Event::LocationsDone { .. }
        | Event::Tags(..)
        | Event::TagsDone { .. } => on_lists(ui, ev),
        Event::Error(_)
        | Event::Info(_)
        | Event::Toast(_)
        | Event::DownloadDone(_)
        | Event::Wishlisted { .. }
        | Event::BatchProgress { .. }
        | Event::BatchDone(_)
        | Event::Explorer { .. }
        | Event::Places { .. }
        | Event::ArtistUrls { .. }
        | Event::Local(_)
        | Event::LocalAlbumsChanged(_)
        | Event::LocalAlbums(_)
        | Event::Cover(..)
        | Event::CoverFailed(_) => on_misc(ui, act, ev),
    }
}

/// Lecture : piste en cours, pause, position, volume, modes, fin de lecture (met aussi MPRIS à jour).
async fn on_playback(ui: &Ui, mpris: &Option<MprisPlayer>, ev: Event) {
    let Ui {
        covers,
        state,
        elapsed,
        total,
        progress,
        now_title,
        now_sub,
        now_cover,
        play_btn,
        shuffle_btn,
        repeat_btn,
        tracks,
        rows,
        cur_pos,
        now_idx,
        album_art,
        header_url,
        playing,
        seeking,
        ev_tx,
        ..
    } = ui;
    match ev {
        Event::Now(idx) => {
            now_idx.set(idx);
            // Clone : aucun borrow de `tracks` ne doit rester actif pendant les await MPRIS
            // ci-dessous (un borrow_mut d'un callback du main context paniquerait sinon).
            let tr: Vec<bandcamp::Track> = tracks.borrow().clone();
            for (j, (_, num)) in rows.borrow().iter().enumerate() {
                if let Some(t) = tr.get(j) {
                    if j == idx {
                        num.set_label("▶");
                    } else {
                        num.set_label(&t.number.to_string());
                    }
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
                covers.show(now_cover, art.as_deref());
                // En lecture de playlist, l'en-tête reprend les infos complètes de l'album
                // de la piste en cours (date de sortie, tags, à propos, crédits, lien),
                // comme en lecture d'album direct.
                if let Some(au) = t.album_url.clone() {
                    if au != *header_url.borrow() {
                        *header_url.borrow_mut() = au.clone();
                        let identity = state.identity.borrow().clone();
                        let ev_tx = ev_tx.clone();
                        thread::spawn(move || {
                            // Cache disque : instantané si déjà vu, sinon réseau + mise en cache.
                            let r = infocache::album_info(&au, identity.as_deref()).map_err(|e| format!("{e:#}"));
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
                    if let Ok(id) = TrackId::try_from(format!("/io/github/bandoxyde/track/{idx}")) {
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
        _ => {}
    }
}

/// Ajoute à la liste de l'onglet Lecteur les lignes des pistes `new`, qui occupent les places `start..` de la file.
fn append_track_rows(
    list: &gtk::ListBox,
    rows: &Rc<RefCell<Vec<(adw::ActionRow, gtk::Label)>>>,
    tx: &Sender<Cmd>,
    start: usize,
    new: &[Track],
) {
    for (k, t) in new.iter().enumerate() {
        let i = start + k;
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
        row.connect_activated(move |_| {
            let _ = tx.send(Cmd::Play(i));
        });
        list.append(&row);
        rows.borrow_mut().push((row, num));
    }
}

/// Chargement d'un album ou d'une playlist dans l'onglet Lecteur.
fn on_album(ui: &Ui, ev: Event) {
    let Ui {
        load_btn,
        list,
        album_header,
        toasts,
        covers,
        state,
        view_stack,
        now_cover,
        tracks,
        rows,
        album_art,
        header_url,
        current_page_url,
        queue_search,
        tx,
        ..
    } = ui;
    match ev {
        Event::Queue(Ok(album)) => {
            // File vide : rien à compléter, l'album est chargé et lu comme d'habitude.
            if tracks.borrow().is_empty() {
                return on_album(ui, Event::Tracks(Ok(album)));
            }
            let start = tracks.borrow().len();
            // Les pistes d'un album chargé seul n'ont pas d'`album_url` (« l'album est déjà affiché en entier ») :
            // sans elle, `Event::Now` ne sait pas que l'en-tête doit changer quand la lecture passe d'un album
            // à l'autre. On la renseigne donc des deux côtés : pour les pistes déjà en file (album affiché
            // actuellement) et pour celles qu'on ajoute (leur propre album).
            {
                let shown = header_url.borrow().clone();
                if !shown.is_empty() {
                    for t in tracks.borrow_mut().iter_mut().filter(|t| t.album_url.is_none()) {
                        t.album_url = Some(shown.clone());
                    }
                }
            }
            let new_url = album.info.url.clone();
            let mut added = album.tracks;
            for (k, t) in added.iter_mut().enumerate() {
                t.number = (start + k) as u32 + 1; // numérotation à la suite de la file
                if t.album_url.is_none() && !new_url.is_empty() {
                    t.album_url = Some(new_url.clone());
                }
            }
            append_track_rows(list, rows, tx, start, &added);
            tracks.borrow_mut().extend(added.iter().cloned());
            let n = added.len();
            let _ = tx.send(Cmd::Enqueue(added));
            queue_search.emit_by_name::<()>("search-changed", &[]); // le filtre de la file s'applique aussi aux nouvelles lignes
            toasts.add_toast(toast(&format!("{n} piste(s) ajoutée(s) à la file")));
        }
        Event::Queue(Err(msg)) => toasts.add_toast(toast(&msg)),
        Event::Tracks(Ok(album)) => {
            let Album { info, tracks: new_tracks } = album;
            set_album(album_header, &info, covers);
            *header_url.borrow_mut() = info.url.clone();
            // Page album/morceau chargée (vide si playlist) : active le « + » de l'en-tête.
            *current_page_url.borrow_mut() = local::page_kind(&info.url).map(|_| info.url.clone()).unwrap_or_default();
            album_header.add_btn.set_sensitive(!current_page_url.borrow().is_empty());
            album_header.dl_btn.set_sensitive(!current_page_url.borrow().is_empty());
            album_header.wish_btn.set_sensitive(!current_page_url.borrow().is_empty());
            refresh_wish_btn(album_header, &current_page_url.borrow(), &ui.wish_view, &ui.col_view);
            refresh_download_btn(album_header, &current_page_url.borrow());
            covers.show(now_cover, info.art_url.as_deref());
            *album_art.borrow_mut() = info.art_url.clone();
            load_btn.set_sensitive(true);
            view_stack.set_visible_child_name("player");
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            rows.borrow_mut().clear();
            append_track_rows(list, rows, tx, 0, &new_tracks);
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
            toasts.add_toast(toast(&msg));
        }
        Event::AlbumInfo { url, result } => {
            // Une autre piste est passée entre-temps : on ignore.
            if url != *header_url.borrow() {
                return;
            }
            match result {
                Ok(info) => {
                    set_album(album_header, &info, covers);
                    // Les boutons de l'en-tête (♥, +, téléchargement) doivent viser l'album affiché.
                    *current_page_url.borrow_mut() = local::page_kind(&url).map(|_| url.clone()).unwrap_or_default();
                    let has_page = !current_page_url.borrow().is_empty();
                    album_header.add_btn.set_sensitive(has_page);
                    album_header.dl_btn.set_sensitive(has_page);
                    album_header.wish_btn.set_sensitive(has_page);
                    refresh_wish_btn(album_header, &current_page_url.borrow(), &ui.wish_view, &ui.col_view);
                    refresh_download_btn(album_header, &current_page_url.borrow());
                }
                Err(msg) => toasts.add_toast(toast(&msg)),
            }
        }
        _ => {}
    }
}

/// Connexion, déconnexion et vérification de la session.
fn on_account(ui: &Ui, act: &Actions, ev: Event) {
    let Ui { account_btn, account_item_label, toasts, state, col_view, wish_view, pl_view, window, tx, ev_tx, .. } = ui;
    let Actions { request, request_playlists, .. } = act;
    match ev {
        Event::ShowLogin => show_login(window, ev_tx.clone()),
        Event::NoAccount => {
            let _ = tx.send(Cmd::Identity(None));
            *state.identity.borrow_mut() = None;
            *state.fan.borrow_mut() = None;
            // Les lieux des artistes révèlent la collection : lecteur de fond arrêté, table vidée.
            col_view.locs.loc_read.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            col_view.locs.map.borrow_mut().clear();
            col_view.locs.loc_read.failed.borrow_mut().clear();
            col_view.locs.tag_read.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            col_view.locs.tags.borrow_mut().clear();
            col_view.locs.tag_read.failed.borrow_mut().clear();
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
            update_playlist_status(pl_view);
            account_btn.set_tooltip_text(Some("Menu"));
            account_item_label.set_label("Se connecter");
        }
        Event::Account(Ok((fan, id, _persist))) => {
            let _ = tx.send(Cmd::Identity(Some(id.clone())));
            account_btn.set_tooltip_text(Some(&format!("Menu · connecté : {}", fan.username)));
            account_item_label.set_label("Se déconnecter");
            toasts.add_toast(toast(&format!("Connecté en tant que « {} »", fan.username)));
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
        }
        Event::Account(Err(msg)) => {
            toasts.add_toast(toast(&msg));
        }
        _ => {}
    }
}

/// Collection, Souhaits et playlists du compte.
fn on_lists(ui: &Ui, ev: Event) {
    let Ui { toasts, state, col_view, wish_view, pl_view, offline_prefetched, ev_tx, .. } = ui;
    match ev {
        Event::Location(origin, result) => {
            let locs = &col_view.locs; // même table pour Collection et Souhaits
            match result {
                Ok(loc) => {
                    let raw = loc.unwrap_or_default();
                    let folded = library::fold(&raw);
                    locs.map.borrow_mut().insert(origin, (raw, folded));
                }
                Err(_) => {
                    locs.loc_read.failed.borrow_mut().insert(origin);
                }
            }
            for lv in [col_view, wish_view] {
                if !lv.loc_query.borrow().is_empty() {
                    // Un lieu lu ne peut qu'ajouter des correspondances (inconnu = hors filtre) : seuls les éléments
                    // écartés sont réévalués.
                    lv.filter.changed(gtk::FilterChange::LessStrict);
                }
                update_status(lv);
            }
        }
        Event::Tags(url, result) => {
            let locs = &col_view.locs;
            match result {
                Ok(t) => {
                    locs.tags.borrow_mut().insert(url, fold_tags(&t));
                }
                Err(_) => {
                    locs.tag_read.failed.borrow_mut().insert(url);
                }
            }
            for lv in [col_view, wish_view] {
                if !lv.tag_query.borrow().is_empty() {
                    // Même principe que pour les lieux : des tags lus ne font qu'ajouter des correspondances.
                    lv.filter.changed(gtk::FilterChange::LessStrict);
                }
                update_status(lv);
            }
        }
        Event::TagsDone { aborted, last_error } => {
            col_view.locs.tag_read.busy.set(false);
            if aborted {
                let cause = last_error.map(|e| format!(" Dernière erreur : {e}.")).unwrap_or_default();
                let retry = "Modifie le champ « Tag » pour réessayer.";
                toasts.add_toast(toast(&format!("Lecture des tags interrompue (erreurs réseau).{cause} {retry}")));
                col_view.locs.tag_read.failed.borrow_mut().clear();
            } else {
                sync_tags(col_view, wish_view, ev_tx);
            }
            update_status(col_view);
            update_status(wish_view);
        }
        Event::LocationsDone { aborted } => {
            col_view.locs.loc_read.busy.set(false);
            if aborted {
                toasts.add_toast(toast("Lecture des lieux interrompue (erreurs réseau). Modifie le champ « Lieu » pour réessayer."));
                col_view.locs.loc_read.failed.borrow_mut().clear(); // le prochain essai repart de zéro
            } else {
                // Un champ « Lieu » modifié pendant la lecture peut avoir laissé des artistes en attente.
                sync_locations(col_view, wish_view, ev_tx);
            }
            update_status(col_view);
            update_status(wish_view);
        }
        Event::ListMsg { kind, msg } => {
            // Message tardif d'une session déjà fermée : on l'ignore.
            if state.identity.borrow().is_none() {
                return;
            }
            let lv = if kind == ListKind::Collection { &col_view } else { &wish_view };
            let wrap = |items: Vec<Item>| items.into_iter().map(|it| glib::BoxedAnyObject::new(ListEntry::new(it))).collect::<Vec<_>>();
            match msg {
                Msg::Replace(items) => lv.store.splice(0, lv.store.n_items(), &wrap(items)),
                Msg::Insert { at, items } => {
                    let at = (at as u32).min(lv.store.n_items());
                    lv.store.splice(at, 0, &wrap(items));
                }
            }
            update_status(lv);
            // La collection peut arriver après l'album affiché : l'icône « possédé » doit suivre aussi.
            refresh_wish_btn(&ui.album_header, &ui.current_page_url.borrow(), wish_view, col_view);
        }
        Event::SyncDone { kind, result } => {
            let lv = if kind == ListKind::Collection { &col_view } else { &wish_view };
            lv.syncing.set(false);
            lv.refresh_btn.set_sensitive(true);
            update_status(lv);
            match result {
                Err(msg) => toasts.add_toast(toast(&msg)),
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
        Event::Playlists { page, append } => {
            // Message tardif d'une session déjà fermée : on l'ignore.
            if state.identity.borrow().is_none() {
                return;
            }
            match page {
                Ok(PlaylistPage { items, next_cursor }) => {
                    let items: Vec<glib::BoxedAnyObject> =
                        items.into_iter().map(|p| glib::BoxedAnyObject::new(PlaylistRow::new(p))).collect();
                    if append {
                        let at = pl_view.store.n_items();
                        pl_view.store.splice(at, 0, &items);
                    } else {
                        pl_view.store.splice(0, pl_view.store.n_items(), &items);
                    }
                    pl_view.more_btn.set_visible(next_cursor.is_some());
                    *pl_view.next_cursor.borrow_mut() = next_cursor;
                }
                Err(msg) => toasts.add_toast(toast(&msg)),
            }
            pl_view.syncing.set(false);
            pl_view.refresh_btn.set_sensitive(true);
            update_playlist_status(pl_view);
        }
        _ => {}
    }
}

/// Erreurs, notifications, Explorer, playlists locales et pochettes.
fn on_misc(ui: &Ui, act: &Actions, ev: Event) {
    let Ui { toasts, covers, xv, x_state, downloading, batch_banner, album_header, current_page_url, .. } = ui;
    let Actions { rebuild_albums, rebuild_playlists, request, load_artist, .. } = act;
    let is_download_done = matches!(ev, Event::DownloadDone(_));
    match ev {
        Event::Error(msg) | Event::Info(msg) => {
            toasts.add_toast(toast(&msg));
        }
        Event::Wishlisted { added, url, result } => {
            album_header.wish_btn.set_sensitive(!current_page_url.borrow().is_empty());
            match result {
                Ok(title) if added => {
                    toasts.add_toast(toast(&format!("« {title} » ajouté à tes souhaits.")));
                    request(ListKind::Wishlist, false); // l'onglet Souhaits récupère la nouveauté
                }
                Ok(title) => {
                    // Retrait : on l'enlève aussi de la liste affichée (le cache disque l'a déjà été par le thread).
                    let store = &ui.wish_view.store;
                    let mut i = 0;
                    while i < store.n_items() {
                        let hit = store
                            .item(i)
                            .and_downcast::<glib::BoxedAnyObject>()
                            .is_some_and(|o| o.borrow::<ListEntry>().url.as_deref() == Some(url.as_str()));
                        if hit {
                            store.remove(i);
                        } else {
                            i += 1;
                        }
                    }
                    update_status(&ui.wish_view);
                    toasts.add_toast(toast(&format!("« {title} » retiré de tes souhaits.")));
                }
                Err(msg) => {
                    let what = if added { "Ajout aux souhaits" } else { "Retrait des souhaits" };
                    toasts.add_toast(toast(&format!("{what} impossible : {msg}")));
                }
            }
            refresh_wish_btn(album_header, &current_page_url.borrow(), &ui.wish_view, &ui.col_view);
        }
        Event::BatchProgress { index, total, label } => {
            batch_banner.set_title(&format!("Téléchargement {index}/{total} : {label}"));
        }
        Event::BatchDone(summary) => {
            batch_banner.set_revealed(false);
            downloading.set(false);
            if summary.downloaded > 0 {
                rebuild_albums(); // « Albums locaux » à jour
            }
            toasts.add_toast(toast(&summary.message()));
        }
        Event::Toast(result) | Event::DownloadDone(result) => {
            if is_download_done {
                downloading.set(false); // fin d'un album seul (un lot relâche le verrou à `BatchDone`)
            }
            if result.is_ok() {
                rebuild_albums(); // un album vient peut-être d'être téléchargé (ou le dossier a changé) : « Albums locaux » à jour
            }
            let msg = match result {
                Ok(m) => m,
                Err(m) => format!("Erreur : {m}"),
            };
            toasts.add_toast(toast(&msg));
        }
        Event::ArtistUrls { name, result } => match result {
            Ok(urls) if !urls.is_empty() => load_artist(name, urls),
            Ok(_) => toasts.add_toast(toast(&format!("Aucun album trouvé pour « {name} »."))),
            Err(msg) => toasts.add_toast(toast(&format!("Erreur : {msg}"))),
        },
        Event::Explorer { mode, page, result, append, artist } => {
            // Mise à jour différée à l'idle : évite de modifier la vue pendant la
            // présentation d'une frame (warning Gdk « discarded frame » au changement d'onglet).
            let (xv, x_state, toasts) = (xv.clone(), x_state.clone(), toasts.clone());
            glib::idle_add_local_once(move || {
                xv.filters.set_visible(mode == XMode::Discover);
                // Filtre Tout / Artistes / Albums / Morceaux : pour toute recherche. La vue d'un artiste n'a pas de
                // bouton « Artistes » (elle ne liste que des albums et morceaux) : s'il était actif, retour à « Tout ».
                xv.artist_view.set(artist && mode == XMode::Search);
                xv.kind_bar.set_visible(mode == XMode::Search);
                for (k, b) in &xv.kind_btns {
                    if *k == 'b' {
                        b.set_visible(!xv.artist_view.get());
                    }
                }
                if xv.artist_view.get() && xv.kind_mode.get() == 'b' {
                    xv.kind_btns[0].1.set_active(true);
                }
                xv.kind_filter.changed(gtk::FilterChange::Different);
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
                        // discover_web ne donne pas de total : « inconnu » (reste des pages) ou 0 (terminé).
                        let total_unknown = total == discover::TOTAL_UNKNOWN || (total == 0 && n > 0);
                        xv.status.set_label(&match mode {
                            XMode::Search => search_status(&xv.store, &xv.shown),
                            XMode::Discover if total_unknown => format!("{n} affiché(s)"),
                            XMode::Discover => format!("{n} affiché(s) sur {total}"),
                        });
                        xv.more_btn.set_visible(mode == XMode::Discover && (n as u64) < total);
                    }
                    Err(msg) => {
                        xv.status.set_label(&format!("Erreur : {msg}"));
                        toasts.add_toast(toast(&msg));
                    }
                }
            });
        }
        Event::Places { query, result } => {
            // Réponse périmée (le texte a changé depuis la requête) : ignorée.
            if xv.loc.text().trim() != query {
                return;
            }
            match result {
                Ok(places) => fill_places(xv, places),
                Err(msg) => toasts.add_toast(toast(&msg)),
            }
        }
        Event::Local(result) => {
            if result.is_ok() {
                rebuild_playlists(); // une erreur n'a rien modifié : rien à relire
            }
            let msg = match result {
                Ok(m) => m,
                Err(m) => format!("Erreur : {m}"),
            };
            toasts.add_toast(toast(&msg));
        }
        Event::LocalAlbumsChanged(result) => {
            rebuild_albums(); // même après une erreur : une suppression en lot a pu réussir en partie
            let msg = match result {
                Ok(m) => m,
                Err(m) => format!("Erreur : {m}"),
            };
            toasts.add_toast(toast(&msg));
        }
        Event::LocalAlbums(albums) => {
            fill_local_albums(&ui.local_view, &albums, &ui.ev_tx, &ui.covers);
            // Chaque changement des albums téléchargés (téléchargement, suppression, autre dossier) passe par ici :
            // le bouton de téléchargement de l'en-tête suit.
            refresh_download_btn(album_header, &current_page_url.borrow());
        }
        Event::Cover(url, bytes) => covers.arrived(url, bytes),
        Event::CoverFailed(url) => covers.failed(&url),
        _ => {}
    }
}
