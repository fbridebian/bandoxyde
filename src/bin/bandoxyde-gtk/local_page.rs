//! Onglet Local : playlists locales (fichier JSON), création, renommage, réorganisation,
//! et albums téléchargés par l'appli (navigation, lecture hors ligne, ouverture du dossier, suppression d'un album ou d'un artiste).

use crate::prelude::*;

/// Onglet « Local » : playlists locales (disponibles sans connexion Bandcamp).
pub(crate) struct LocalView {
    pub(crate) page: gtk::ScrolledWindow,
    pub(crate) list_box: gtk::ListBox,
    pub(crate) status: gtk::Label,
    pub(crate) new_entry: gtk::Entry,
    pub(crate) create_btn: gtk::Button,
    /// Section « Albums locaux » : albums téléchargés (le champ de filtre est câblé dans `build_local_page`).
    pub(crate) albums_box: gtk::ListBox,
    pub(crate) albums_status: gtk::Label,
    pub(crate) albums_search: gtk::SearchEntry,
    /// Lignes d'artistes et d'albums construites, pour le filtre.
    groups: Rc<RefCell<Vec<AlbumGroup>>>,
    /// Lignes de playlists construites (nom, ligne) : sert à retrouver celles que l'utilisateur a dépliées.
    pl_rows: Rc<RefCell<Vec<(String, adw::ExpanderRow)>>>,
}

/// Un artiste de « Albums locaux » : ligne dépliable + ses albums (texte de filtre déjà passé par `fold`).
struct AlbumGroup {
    row: adw::ExpanderRow,
    artist: String,
    albums: Vec<(adw::ActionRow, String, usize)>,
}

/// Construit l'onglet Local : création de playlist, albums téléchargés et playlists locales.
pub(crate) fn build_local_page() -> LocalView {
    let new_entry = gtk::Entry::builder().placeholder_text("Nom de la nouvelle playlist…").hexpand(true).build();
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
    let placeholder = gtk::Label::new(Some("Aucune playlist locale.\nCharge un album ou un morceau, puis « + » pour l\'ajouter ici."));
    placeholder.add_css_class("dim-label");
    placeholder.set_wrap(true);
    placeholder.set_margin_top(48);
    placeholder.set_margin_bottom(48);
    list_box.set_placeholder(Some(&placeholder));
    let heading = |text: &str| {
        let l = gtk::Label::builder().label(text).xalign(0.0).build();
        l.add_css_class("title-4");
        l
    };
    // --- Albums locaux (téléchargés via l'appli)
    let albums_status = gtk::Label::builder().xalign(0.0).build();
    albums_status.add_css_class("dim-label");
    albums_status.add_css_class("caption");
    let albums_search = gtk::SearchEntry::builder().placeholder_text("Filtrer les albums (titre, artiste)…").hexpand(true).build();
    let albums_box = gtk::ListBox::new();
    albums_box.add_css_class("boxed-list");
    albums_box.set_selection_mode(gtk::SelectionMode::None);
    let albums_placeholder =
        gtk::Label::new(Some("Aucun album téléchargé.\nUtilise le bouton de téléchargement mp3 de l\'en-tête du lecteur."));
    albums_placeholder.add_css_class("dim-label");
    albums_placeholder.set_wrap(true);
    albums_placeholder.set_margin_top(32);
    albums_placeholder.set_margin_bottom(32);
    albums_box.set_placeholder(Some(&albums_placeholder));
    let groups: Rc<RefCell<Vec<AlbumGroup>>> = Rc::new(RefCell::new(vec![]));
    albums_search.connect_search_changed(glib::clone!(
        #[strong]
        albums_search,
        #[strong]
        groups,
        #[strong]
        albums_status,
        move |_| apply_album_filter(&albums_search, &groups, &albums_status)
    ));

    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&heading("Playlists locales"));
    col.append(&top);
    col.append(&status);
    col.append(&list_box);
    let albums_heading = heading("Albums locaux");
    albums_heading.set_margin_top(18);
    col.append(&albums_heading);
    col.append(&albums_search);
    col.append(&albums_status);
    col.append(&albums_box);
    let clamp =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();
    let page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();
    LocalView {
        page,
        list_box,
        status,
        new_entry,
        create_btn,
        albums_box,
        albums_status,
        albums_search,
        groups,
        pl_rows: Rc::new(RefCell::new(vec![])),
    }
}

/// Filtre « Albums locaux » : un artiste reste affiché si son nom ou l'un de ses albums contient tous les mots
/// de la requête ; si c'est son nom, tous ses albums restent affichés. Un filtre actif déplie les artistes retenus.
fn apply_album_filter(search: &gtk::SearchEntry, groups: &RefCell<Vec<AlbumGroup>>, status: &gtk::Label) {
    let q = library::fold(search.text().trim());
    let words: Vec<&str> = q.split_whitespace().collect();
    let all_in = |hay: &str| words.iter().all(|w| hay.contains(w));
    let (mut shown, mut total, mut tracks) = (0, 0, 0);
    for g in groups.borrow().iter() {
        let artist_hit = all_in(&g.artist);
        let mut any = false;
        for (row, hay, n) in &g.albums {
            let hit = artist_hit || all_in(hay);
            row.set_visible(hit);
            total += 1;
            tracks += n;
            if hit {
                shown += 1;
                any = true;
            }
        }
        g.row.set_visible(any);
        if !words.is_empty() && any {
            g.row.set_expanded(true);
        }
    }
    let n_artists = groups.borrow().len();
    status.set_label(&if words.is_empty() {
        format!("{n_artists} artiste(s) · {total} album(s) · {tracks} piste(s) téléchargé(s)")
    } else {
        format!("{shown} album(s) sur {total}")
    });
}

/// Charge des albums depuis le disque, en arrière-plan, et les envoie au lecteur (un seul album, ou
/// tous ceux d'un artiste réunis en une file sous le nom de l'artiste).
fn play_dirs(ev_tx: &async_channel::Sender<Event>, name: String, dirs: Vec<std::path::PathBuf>) {
    spawn_event(ev_tx, move || {
        let mut albums = vec![];
        let mut last_err = None;
        for d in &dirs {
            match offline::album_from_dir(d) {
                Ok(a) => albums.push(a),
                Err(e) => last_err = Some(err_text(e)),
            }
        }
        if dirs.len() == 1 && albums.len() == 1 {
            Event::Tracks(Ok(albums.remove(0)))
        } else {
            match offline::combine_albums(&name, albums) {
                Some(a) => Event::Tracks(Ok(a)),
                None => Event::Error(last_err.unwrap_or_else(|| "aucun album lisible".into())),
            }
        }
    });
}

/// Demande confirmation, puis supprime du disque l'album téléchargé dans `dir` (en arrière-plan).
/// Le résultat arrive par `Event::LocalAlbumsChanged`, qui affiche un message et reconstruit « Albums locaux ».
fn confirm_delete_album(btn: &gtk::Button, ev_tx: &async_channel::Sender<Event>, title: &str, dir: &std::path::Path) {
    let Some(window) = btn.root().and_downcast::<gtk::Window>() else { return };
    let body = format!(
        "« {title} » et ses fichiers mp3 seront effacés du disque ({}). Cette action est irréversible ; tu pourras toujours le retélécharger plus tard.",
        dir.display()
    );
    let dialog = adw::MessageDialog::builder().transient_for(&window).heading("Supprimer cet album ?").body(body).build();
    dialog.add_responses(&[("cancel", "Annuler"), ("delete", "Supprimer")]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (title, dir) = (title.to_string(), dir.to_path_buf());
    dialog.connect_response(
        None,
        glib::clone!(
            #[strong]
            ev_tx,
            move |_, resp| {
                if resp != "delete" {
                    return;
                }
                spawn_event(
                    &ev_tx,
                    glib::clone!(
                        #[strong]
                        title,
                        #[strong]
                        dir,
                        move || {
                            let r = offline::delete_album(&dir, &offline::offline_roots())
                                .map(|()| format!("« {title} » supprimé du disque."))
                                .map_err(err_text);
                            Event::LocalAlbumsChanged(r)
                        }
                    ),
                );
            }
        ),
    );
    dialog.present();
}

/// Ouvre le dossier `dir` dans le gestionnaire de fichiers (application par défaut des dossiers).
fn open_folder(btn: &gtk::Button, ev_tx: &async_channel::Sender<Event>, dir: &std::path::Path) {
    let window = btn.root().and_downcast::<gtk::Window>();
    let ev_tx = ev_tx.clone();
    let file = gtk::gio::File::for_path(dir);
    gtk::FileLauncher::new(Some(&file)).launch(window.as_ref(), None::<&gtk::gio::Cancellable>, move |res| {
        if res.is_err() {
            let _ = ev_tx.try_send(Event::Error("Impossible d'ouvrir le dossier dans le gestionnaire de fichiers.".into()));
        }
    });
}

/// Bouton « Ouvrir le dossier » d'une ligne de « Albums locaux ».
fn open_folder_button(ev_tx: &async_channel::Sender<Event>, dir: std::path::PathBuf, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name("folder-open-symbolic");
    b.add_css_class("flat");
    b.set_valign(gtk::Align::Center);
    b.set_tooltip_text(Some(tooltip));
    b.connect_clicked({
        let ev_tx = ev_tx.clone();
        move |b| open_folder(b, &ev_tx, &dir)
    });
    b
}

/// Demande confirmation, puis supprime du disque tous les albums téléchargés de l'artiste (en arrière-plan).
/// Le résultat arrive par `Event::LocalAlbumsChanged`, qui affiche un message et reconstruit « Albums locaux ».
fn confirm_delete_artist(btn: &gtk::Button, ev_tx: &async_channel::Sender<Event>, artist: &str, dirs: &[std::path::PathBuf]) {
    let Some(window) = btn.root().and_downcast::<gtk::Window>() else { return };
    let body = format!(
        "Les {} album(s) téléchargé(s) de « {artist} » et leurs fichiers mp3 seront effacés du disque. \
         Cette action est irréversible ; tu pourras toujours les retélécharger plus tard.",
        dirs.len()
    );
    let dialog = adw::MessageDialog::builder().transient_for(&window).heading("Supprimer les albums de cet artiste ?").body(body).build();
    dialog.add_responses(&[("cancel", "Annuler"), ("delete", "Tout supprimer")]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (artist, dirs) = (artist.to_string(), dirs.to_vec());
    dialog.connect_response(
        None,
        glib::clone!(
            #[strong]
            ev_tx,
            move |_, resp| {
                if resp != "delete" {
                    return;
                }
                spawn_event(
                    &ev_tx,
                    glib::clone!(
                        #[strong]
                        artist,
                        #[strong]
                        dirs,
                        move || {
                            let (deleted, errors) = offline::delete_albums(&dirs, &offline::offline_roots());
                            let r = if errors.is_empty() {
                                Ok(format!("{deleted} album(s) de « {artist} » supprimé(s) du disque."))
                            } else {
                                let failed = errors.len();
                                Err(format!("{deleted} album(s) de « {artist} » supprimé(s), {failed} en échec : {}", errors.join(" ; ")))
                            };
                            Event::LocalAlbumsChanged(r)
                        }
                    ),
                );
            }
        ),
    );
    dialog.present();
}

/// Remplit « Albums locaux » : une ligne dépliable par artiste (▶ = lire tous ses albums, dossier, corbeille = tout
/// supprimer), ses albums dessous (un clic charge l'album depuis le disque et le lit). La pochette de l'artiste est celle
/// de son premier album ; celles des albums ne sont chargées qu'au premier dépliage de l'artiste (mémoire et disque ménagés).
pub(crate) fn fill_local_albums(
    lv: &LocalView,
    albums: &[offline::LocalAlbum],
    ev_tx: &async_channel::Sender<Event>,
    covers: &Rc<CoverCache>,
) {
    while let Some(child) = lv.albums_box.first_child() {
        lv.albums_box.remove(&child);
    }
    // Rangés par artiste (liste déjà triée) ; ouverts par l'utilisateur : on garde l'état des lignes déjà dépliées.
    let open: HashSet<String> = lv.groups.borrow().iter().filter(|g| g.row.is_expanded()).map(|g| g.artist.clone()).collect();
    let mut groups: Vec<AlbumGroup> = vec![];
    let mut start = 0;
    while start < albums.len() {
        let key = library::fold(&albums[start].artist);
        let end = albums[start..].iter().position(|a| library::fold(&a.artist) != key).map_or(albums.len(), |p| start + p);
        let items = &albums[start..end];
        start = end;
        let artist_name = items[0].artist.clone();
        let n_tracks: usize = items.iter().map(|a| a.tracks).sum();
        let row = adw::ExpanderRow::builder()
            .title(glib::markup_escape_text(&artist_name))
            .subtitle(format!("{} album(s) · {} piste(s)", items.len(), n_tracks))
            .build();
        let artist_img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
        artist_img.set_pixel_size(48);
        covers.show(&artist_img, items.iter().find_map(|a| a.cover_url.as_deref()));
        row.add_prefix(&artist_img);
        let play_all = gtk::Button::from_icon_name("media-playback-start-symbolic");
        play_all.add_css_class("flat");
        play_all.set_valign(gtk::Align::Center);
        play_all.set_tooltip_text(Some("Lire tous les albums téléchargés de cet artiste"));
        let dirs: Vec<_> = items.iter().map(|a| a.dir.clone()).collect();
        play_all.connect_clicked(glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            artist_name,
            move |_| play_dirs(&ev_tx, artist_name.clone(), dirs.clone())
        ));
        row.add_suffix(&play_all);
        // Dossier de l'artiste (le parent de ses albums ; le premier si les albums sont répartis dans plusieurs dossiers).
        if let Some(parent) = items[0].dir.parent() {
            row.add_suffix(&open_folder_button(ev_tx, parent.to_path_buf(), "Ouvrir le dossier de l'artiste"));
        }
        // Corbeille : supprime tous les albums téléchargés de l'artiste (après confirmation).
        let del_all = gtk::Button::from_icon_name("user-trash-symbolic");
        del_all.add_css_class("flat");
        del_all.set_valign(gtk::Align::Center);
        del_all.set_tooltip_text(Some("Supprimer du disque tous les albums de cet artiste"));
        let dirs: Vec<_> = items.iter().map(|a| a.dir.clone()).collect();
        del_all.connect_clicked(glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            artist_name,
            move |b| confirm_delete_artist(b, &ev_tx, &artist_name, &dirs)
        ));
        row.add_suffix(&del_all);
        let mut rows = vec![];
        let mut pending: Vec<(gtk::Image, String)> = vec![];
        for a in items {
            let arow = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&a.title))
                .subtitle(format!("{} piste(s)", a.tracks))
                .activatable(true)
                .build();
            arow.set_tooltip_text(Some(&a.dir.display().to_string()));
            let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
            img.set_pixel_size(40);
            if let Some(u) = &a.cover_url {
                pending.push((img.clone(), u.clone()));
            }
            arow.add_prefix(&img);
            arow.add_suffix(&gtk::Image::from_icon_name("media-playback-start-symbolic"));
            arow.add_suffix(&open_folder_button(ev_tx, a.dir.clone(), "Ouvrir le dossier de l'album"));
            // Corbeille : supprime l'album du disque (après confirmation).
            let del = gtk::Button::from_icon_name("user-trash-symbolic");
            del.add_css_class("flat");
            del.set_valign(gtk::Align::Center);
            del.set_tooltip_text(Some("Supprimer cet album du disque"));
            let (title, dir) = (a.title.clone(), a.dir.clone());
            del.connect_clicked(glib::clone!(
                #[strong]
                ev_tx,
                move |b| confirm_delete_album(b, &ev_tx, &title, &dir)
            ));
            arow.add_suffix(&del);
            let (name, dir) = (a.title.clone(), a.dir.clone());
            arow.connect_activated(glib::clone!(
                #[strong]
                ev_tx,
                move |_| play_dirs(&ev_tx, name.clone(), vec![dir.clone()])
            ));
            row.add_row(&arow);
            rows.push((arow, library::fold(&format!("{} {}", a.title, a.artist)), a.tracks));
        }
        // Pochettes des albums : chargées au premier dépliage seulement.
        let pending = RefCell::new(pending);
        row.connect_expanded_notify(glib::clone!(
            #[strong]
            covers,
            move |r| {
                if r.is_expanded() {
                    for (img, url) in pending.take() {
                        covers.show(&img, Some(&url));
                    }
                }
            }
        ));
        let folded_artist = library::fold(&artist_name);
        row.set_expanded(open.contains(&folded_artist));
        lv.albums_box.append(&row);
        groups.push(AlbumGroup { row, artist: folded_artist, albums: rows });
    }
    *lv.groups.borrow_mut() = groups;
    apply_album_filter(&lv.albums_search, &lv.groups, &lv.albums_status);
}

/// Bouton plat à icône, avec info-bulle et action au clic (les lignes de playlists en comptent cinq).
fn flat_button(icon: &str, tooltip: &str, on_click: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.set_valign(gtk::Align::Center);
    b.set_tooltip_text(Some(tooltip));
    b.connect_clicked(move |_| on_click());
    b
}

/// Exécute une opération sur les fichiers de playlists locales (`op` : lecture, verrou, écriture) dans un thread, pour
/// ne jamais bloquer la fenêtre sur un disque lent, puis envoie le résultat à l'interface. `done` fabrique le message
/// de succès à partir de ce que renvoie `op` (par ex. « introuvable » quand rien n'a été trouvé à modifier).
/// Seul un succès relit les playlists (voir `Event::Local`) : un message « introuvable » en est un, pour réafficher l'état réel.
pub(crate) fn run_local<T: Send + 'static>(
    ev_tx: &async_channel::Sender<Event>,
    op: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    done: impl FnOnce(T) -> String + Send + 'static,
) {
    spawn_event(ev_tx, move || Event::Local(op().map(done).map_err(err_text)));
}

/// Ligne d'une entrée (album ou morceau) d'une playlist : pochette, monter, descendre, retirer.
fn playlist_entry_row(
    playlist: &str,
    e: &local::LocalEntry,
    ev_tx: &async_channel::Sender<Event>,
    covers: &Rc<CoverCache>,
) -> adw::ActionRow {
    // Titre et sous-titre d'une ligne libadwaita sont lus comme du balisage Pango : « & » et « < » doivent être échappés.
    let erow = adw::ActionRow::builder()
        .title(glib::markup_escape_text(&e.title))
        .subtitle(glib::markup_escape_text(&format!("{} · {}", e.artist, e.kind.label())))
        .build();
    erow.set_tooltip_text(Some(&e.url));
    let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    img.set_pixel_size(32);
    covers.show(&img, e.art_url.as_deref());
    erow.add_prefix(&img);
    let (name, url) = (playlist.to_string(), e.url.clone());
    erow.add_suffix(&flat_button(
        "go-up-symbolic",
        "Monter cette entrée",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            url,
            move || {
                run_local(
                    &ev_tx,
                    glib::clone!(
                        #[strong]
                        name,
                        #[strong]
                        url,
                        move || local::move_entry(&name, &url, local::MoveDir::Up)
                    ),
                    |pos| {
                        if pos.is_some() {
                            "Entrée montée".to_string()
                        } else {
                            "Entrée introuvable : liste actualisée".to_string()
                        }
                    },
                );
            }
        ),
    ));
    erow.add_suffix(&flat_button(
        "go-down-symbolic",
        "Descendre cette entrée",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            url,
            move || {
                run_local(
                    &ev_tx,
                    glib::clone!(
                        #[strong]
                        name,
                        #[strong]
                        url,
                        move || local::move_entry(&name, &url, local::MoveDir::Down)
                    ),
                    |pos| {
                        if pos.is_some() {
                            "Entrée descendue".to_string()
                        } else {
                            "Entrée introuvable : liste actualisée".to_string()
                        }
                    },
                );
            }
        ),
    ));
    erow.add_suffix(&flat_button(
        "user-trash-symbolic",
        "Retirer de la playlist",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            url,
            move || {
                run_local(
                    &ev_tx,
                    glib::clone!(
                        #[strong]
                        name,
                        #[strong]
                        url,
                        move || local::remove_entry(&name, &url)
                    ),
                    glib::clone!(
                        #[strong]
                        name,
                        move |removed| {
                            if removed {
                                format!("Retiré de « {name} »")
                            } else {
                                "Entrée introuvable : liste actualisée".to_string()
                            }
                        }
                    ),
                );
            }
        ),
    ));
    erow
}

/// Boîte de dialogue « Renommer » d'une playlist.
fn rename_playlist_dialog(window: &adw::ApplicationWindow, ev_tx: &async_channel::Sender<Event>, old: &str) {
    let entry = gtk::Entry::builder().placeholder_text("Nouveau nom").text(old).build();
    let d = adw::MessageDialog::builder().transient_for(window).heading(format!("Renommer « {old} »")).extra_child(&entry).build();
    d.add_responses(&[("cancel", "Annuler"), ("ok", "Renommer")]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    let old = old.to_string();
    d.connect_response(
        None,
        glib::clone!(
            #[strong]
            ev_tx,
            move |_, r| {
                if r != "ok" {
                    return;
                }
                let new = entry.text().trim().to_string();
                if new.is_empty() {
                    return;
                }
                run_local(
                    &ev_tx,
                    glib::clone!(
                        #[strong]
                        old,
                        #[strong]
                        new,
                        move || local::rename(&old, &new)
                    ),
                    move |()| format!("Playlist renommée en « {new} »"),
                );
            }
        ),
    );
    d.present();
}

/// Bouton ↑ / ↓ d'une ligne de playlist ; `moved` (« montée », « descendue ») complète le message de succès.
fn move_playlist_button(name: &str, ev_tx: &async_channel::Sender<Event>, dir: local::MoveDir, moved: &'static str) -> gtk::Button {
    let (icon, tooltip) = match dir {
        local::MoveDir::Up => ("go-up-symbolic", "Monter cette playlist"),
        local::MoveDir::Down => ("go-down-symbolic", "Descendre cette playlist"),
    };
    let name = name.to_string();
    let ev_tx = ev_tx.clone();
    flat_button(icon, tooltip, move || {
        run_local(
            &ev_tx,
            glib::clone!(
                #[strong]
                name,
                move || local::move_playlist(&name, dir)
            ),
            glib::clone!(
                #[strong]
                name,
                move |pos| {
                    if pos.is_some() {
                        format!("« {name} » {moved}")
                    } else {
                        format!("Playlist « {name} » introuvable : liste actualisée")
                    }
                }
            ),
        );
    })
}

/// Boutons d'une ligne de playlist : lire, télécharger les albums, supprimer, renommer, monter, descendre.
fn add_playlist_actions(
    row: &adw::ExpanderRow,
    pl: &local::LocalPlaylist,
    ev_tx: &async_channel::Sender<Event>,
    play_local: &Rc<dyn Fn(String)>,
    download_albums: &Rc<dyn Fn(String, Vec<String>)>,
    window: &adw::ApplicationWindow,
) {
    let name = pl.name.clone();
    let (play_local, download_albums, ev_tx, window) = (play_local.clone(), download_albums.clone(), ev_tx.clone(), window.clone());
    row.add_suffix(&flat_button(
        "media-playback-start-symbolic",
        "Lire cette playlist",
        glib::clone!(
            #[strong]
            play_local,
            #[strong]
            name,
            move || play_local(name.clone())
        ),
    ));
    let albums = local::album_urls(&pl.entries);
    let download = flat_button(
        "folder-download-symbolic",
        "Télécharger les albums de cette playlist (mp3)",
        glib::clone!(
            #[strong]
            download_albums,
            #[strong]
            name,
            #[strong]
            albums,
            move || download_albums(name.clone(), albums.clone())
        ),
    );
    download.set_sensitive(!albums.is_empty());
    row.add_suffix(&download);
    row.add_suffix(&flat_button(
        "user-trash-symbolic",
        "Supprimer cette playlist",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            name,
            move || {
                run_local(
                    &ev_tx,
                    glib::clone!(
                        #[strong]
                        name,
                        move || local::remove_playlist(&name)
                    ),
                    glib::clone!(
                        #[strong]
                        name,
                        move |removed| {
                            if removed {
                                format!("Playlist « {name} » supprimée")
                            } else {
                                format!("Playlist « {name} » introuvable : liste actualisée")
                            }
                        }
                    ),
                );
            }
        ),
    ));
    row.add_suffix(&flat_button(
        "document-edit-symbolic",
        "Renommer cette playlist",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            window,
            #[strong]
            name,
            move || rename_playlist_dialog(&window, &ev_tx, &name)
        ),
    ));
    row.add_suffix(&move_playlist_button(&name, &ev_tx, local::MoveDir::Up, "montée"));
    row.add_suffix(&move_playlist_button(&name, &ev_tx, local::MoveDir::Down, "descendue"));
}

/// Ligne dépliable d'une playlist : titre, boutons d'action, et entrées construites au premier dépliage seulement.
fn playlist_row(
    pl: &local::LocalPlaylist,
    ev_tx: &async_channel::Sender<Event>,
    covers: &Rc<CoverCache>,
    play_local: &Rc<dyn Fn(String)>,
    download_albums: &Rc<dyn Fn(String, Vec<String>)>,
    window: &adw::ApplicationWindow,
) -> adw::ExpanderRow {
    let row =
        adw::ExpanderRow::builder().title(glib::markup_escape_text(&pl.name)).subtitle(format!("{} entrée(s)", pl.entries.len())).build();
    add_playlist_actions(&row, pl, ev_tx, play_local, download_albums, window);
    let built = Cell::new(false);
    let entries = pl.entries.clone();
    let name = pl.name.clone();
    let (ev_tx, covers) = (ev_tx.clone(), covers.clone());
    row.connect_expanded_notify(move |r| {
        if r.is_expanded() && !built.replace(true) {
            for e in &entries {
                r.add_row(&playlist_entry_row(&name, e, &ev_tx, &covers));
            }
        }
    });
    row
}

/// Remplit « Playlists locales » : une ligne dépliable par playlist (▶ lire, ⤓ télécharger les albums, renommer, monter, descendre, corbeille).
/// Les entrées d'une playlist ne sont construites (widgets et pochettes) qu'à son premier dépliage, et les playlists
/// que l'utilisateur avait ouvertes le restent après la reconstruction.
pub(crate) fn fill_local_playlists(
    lv: &LocalView,
    db: &local::LocalDb,
    ev_tx: &async_channel::Sender<Event>,
    covers: &Rc<CoverCache>,
    play_local: &Rc<dyn Fn(String)>,
    download_albums: &Rc<dyn Fn(String, Vec<String>)>,
    window: &adw::ApplicationWindow,
) {
    let open: HashSet<String> = lv.pl_rows.borrow().iter().filter(|(_, r)| r.is_expanded()).map(|(n, _)| n.clone()).collect();
    while let Some(child) = lv.list_box.first_child() {
        lv.list_box.remove(&child);
    }
    let total: usize = db.playlists.iter().map(|p| p.entries.len()).sum();
    lv.status.set_label(&format!("{} playlist(s) · {} entrée(s) — ~/.config/bandoxyde/local_playlists.json", db.playlists.len(), total));
    let mut built_rows = Vec::with_capacity(db.playlists.len());
    for pl in &db.playlists {
        let row = playlist_row(pl, ev_tx, covers, play_local, download_albums, window);
        lv.list_box.append(&row);
        row.set_expanded(open.contains(&pl.name)); // déclenche la construction des entrées si elle était ouverte
        built_rows.push((pl.name.clone(), row));
    }
    *lv.pl_rows.borrow_mut() = built_rows;
}

/// Popover « ajouter à une playlist locale » : choisir une playlist existante ou en
/// créer une (champ), puis ajout en arrière-plan (la page est relue pour l\'aperçu).
pub(crate) fn add_local_popover(parent: &gtk::Button, url: String, ev_tx: async_channel::Sender<Event>, state: Rc<State>) -> gtk::Popover {
    let label = url.clone();
    add_local_popover_multi(parent, vec![url], &label, ev_tx, state)
}

/// Même popover pour plusieurs pages à la fois (tous les albums d'un artiste) ; `label` décrit ce qui sera ajouté.
pub(crate) fn add_local_popover_multi(
    parent: &gtk::Button,
    urls: Vec<String>,
    label: &str,
    ev_tx: async_channel::Sender<Event>,
    state: Rc<State>,
) -> gtk::Popover {
    let pop = gtk::Popover::new();
    pop.set_parent(parent);
    pop.set_autohide(true);

    let title = gtk::Label::builder().xalign(0.0).build();
    title.add_css_class("heading");
    title.set_label("Ajouter à une playlist locale");
    let url_lbl = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
    url_lbl.add_css_class("dim-label");
    url_lbl.add_css_class("caption");
    url_lbl.set_label(label);
    url_lbl.set_tooltip_text(Some(label));

    // Playlists existantes : lues dans un thread, la liste se remplit dès que le fichier est lu (quelques ms).
    let model = gtk::StringList::new(&[]);
    let combo = adw::ComboRow::builder().title("Playlist existante").model(&model).build();
    {
        let (tx, rx) = async_channel::bounded(1);
        thread::spawn(move || {
            let names: Vec<String> = local::load().map(|db| db.playlists.into_iter().map(|p| p.name).collect()).unwrap_or_default();
            let _ = tx.send_blocking(names);
        });
        glib::spawn_future_local(glib::clone!(
            #[strong]
            model,
            #[strong]
            combo,
            async move {
                let Ok(names) = rx.recv().await else { return };
                let strs: Vec<&str> = names.iter().map(String::as_str).collect();
                model.splice(0, 0, &strs);
                if !names.is_empty() {
                    combo.set_selected(0);
                }
            }
        ));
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

    add_btn.connect_clicked(glib::clone!(
        #[strong]
        pop,
        move |_| {
            pop.popdown();
            let typed = new_entry.text().trim().to_string();
            let name = if !typed.is_empty() {
                typed
            } else {
                let Some(selected) = model.string(combo.selected()) else {
                    let _ = ev_tx.try_send(Event::Local(Err("Choisis une playlist ou un nouveau nom.".to_string())));
                    return;
                };
                selected.to_string()
            };
            let identity = identity(&state);
            let urls2 = urls.clone();
            spawn_event(&ev_tx, move || {
                let r = add_urls(&name, &urls2, identity.as_deref());
                Event::Local(r.map_err(err_text))
            });
        }
    ));
    pop
}

/// Ajoute les pages `urls` à la playlist locale `name` (créée si absente). Une page : message simple ; plusieurs
/// (albums d'un artiste) : une requête par page, espacées de `ALBUM_FETCH_PAUSE`, et un bilan.
fn add_urls(name: &str, urls: &[String], identity: Option<&str>) -> anyhow::Result<String> {
    if let [url] = urls {
        let e = local::entry_from_url(url, identity)?;
        let added = local::add_entry(name, e, true)?;
        return Ok(if added { format!("Ajouté à « {name} »") } else { format!("Déjà présent dans « {name} »") });
    }
    let (mut added, mut already, mut failed, mut last_err) = (0_usize, 0_usize, 0_usize, None);
    for (i, url) in urls.iter().enumerate() {
        if i > 0 {
            thread::sleep(ALBUM_FETCH_PAUSE); // discret avec Bandcamp
        }
        match local::entry_from_url(url, identity).and_then(|e| local::add_entry(name, e, true)) {
            Ok(true) => added += 1,
            Ok(false) => already += 1,
            Err(e) => {
                failed += 1;
                last_err = Some(e);
            }
        }
    }
    if let (0, 0, Some(e)) = (added, already, last_err) {
        return Err(e);
    }
    let mut msg = format!("{added} album(s) ajouté(s) à « {name} »");
    if already > 0 {
        msg.push_str(&format!(", {already} déjà présent(s)"));
    }
    if failed > 0 {
        msg.push_str(&format!(", {failed} en erreur"));
    }
    Ok(msg)
}
