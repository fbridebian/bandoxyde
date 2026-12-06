//! Câblage des pages de listes : Collection et Souhaits, Téléchargés, Playlists.

use crate::prelude::*;

/// Lit en arrière-plan les lieux ou les tags manquants (`sync` : `sync_locations` ou `sync_tags`) quand `entry` change.
/// Même anti-rebond que le refiltrage : la lecture ne démarre qu'à la fin de la frappe. Partagé avec l'onglet Flux (`wire_feed`).
pub(super) fn connect_debounced_sync(
    entry: &gtk::Entry,
    ui: &Ui,
    sync: fn(&ListView, &ListView, &FeedView, &async_channel::Sender<Event>),
) {
    let Ui { ev_tx, pages: PageViews { col_view, wish_view, feed_view, .. }, .. } = ui.clone();
    let debounce = Debounce::default();
    entry.connect_changed(glib::clone!(
        #[strong]
        col_view,
        #[strong]
        wish_view,
        #[strong]
        feed_view,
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
                    feed_view,
                    #[strong]
                    ev_tx,
                    move || {
                        sync(&col_view, &wish_view, &feed_view, &ev_tx);
                    }
                ),
            );
        }
    ));
}

/// Collection et Souhaits : actualisation et clic sur une ligne.
pub(crate) fn wire_lists(ui: &Ui, act: &Actions) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui { pages: PageViews { col_view, wish_view, .. }, .. } = ui.clone();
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
pub(crate) fn wire_offline(ui: &Ui) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let offline_view = ui.pages.offline_view.clone();
    *offline_view.menu.borrow_mut() = Some(make_offline_menu(&ui));
    offline_view.change_btn.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |_| choose_download_dir(&ui)
    ));
}

/// Onglet Playlists : actualisation et pagination des playlists du compte, clic sur une ligne (playlist locale ou du compte), création
/// d'une playlist locale et actions de leurs lignes (voir `local_playlists.rs`).
pub(crate) fn wire_playlists(ui: &Ui, act: &Actions) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui { ev_tx, pages: PageViews { pl_view, .. }, .. } = ui.clone();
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
            run_local(&ev_tx, move || offline_playlists::create(&n), move |()| format!("Playlist « {name} » créée"));
        }
    ));
    pl_view.create_btn.connect_clicked(glib::clone!(
        #[strong]
        create_local,
        move |_| create_local()
    ));
    pl_view.new_entry.connect_activate(move |_| create_local());
}
