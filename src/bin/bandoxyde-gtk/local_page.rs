//! Onglet Téléchargés : les albums téléchargés par l'appli, lisibles sans connexion Bandcamp. Une ligne dépliable par artiste, ses
//! albums dessous ; ▶ lit, ⋮ (ou clic droit) ouvre le menu de la ligne (`make_local_menu`, `list_menu.rs`). En tête : le dossier de
//! téléchargement (ouvrir, changer), la recherche et l'ordre des artistes (A → Z ou dernier téléchargé, mémorisé dans `config.json`).
//! Un album téléchargé en partie porte la pastille « Incomplet ». Les playlists locales ne sont pas ici : voir `playlists_page.rs`
//! et `local_playlists.rs`.

use crate::prelude::*;
use std::path::{Path, PathBuf};

/// Onglet « Téléchargés » : albums téléchargés par l'appli (disponibles sans connexion Bandcamp).
pub(crate) struct LocalView {
    pub(crate) page: gtk::ScrolledWindow,
    /// Liste des artistes (le champ de filtre est câblé dans `build_local_page`).
    list: gtk::ListBox,
    /// Ligne d'état : totaux (artistes, albums, pistes, taille sur le disque), ou résultat du filtre.
    status: gtk::Label,
    pub(crate) search: gtk::SearchEntry,
    /// « Changer… » : ouvre le sélecteur du dossier de téléchargement (câblé par `wire_local`, qui a besoin de `Ui`).
    pub(crate) change_btn: gtk::Button,
    /// Menu des lignes (clic droit ou ⋮), posé après coup par `wire_local` (il a besoin de `Ui`, construit après la page).
    pub(crate) menu: LocalMenu,
    /// Ligne « Dossier de téléchargement » : son sous-titre est le chemin courant.
    folder_row: adw::ActionRow,
    /// Dossier de téléchargement courant, lu en arrière-plan avec la liste (voir `Event::LocalAlbums`). C'est la copie en mémoire
    /// que tout le fil GTK consulte (`download_dir`) : jamais de relecture de `config.json` sur ce fil.
    dir: Rc<RefCell<PathBuf>>,
    /// Pages déjà téléchargées, dans `dir` ou dans une autre racine de lecture (URL → racine et dossier de l'album), lues avec la
    /// liste (`downloaded_page`).
    downloaded: RefCell<HashMap<String, offline::DownloadedPage>>,
    /// Ordre des artistes : dernier téléchargé d'abord (vrai) ou de A à Z (faux).
    sort_recent: Cell<bool>,
    /// Albums reçus du disque, tels quels : changer l'ordre reconstruit les lignes sans relire le disque.
    albums: RefCell<Vec<offline::LocalAlbum>>,
    /// Lignes d'artistes et d'albums construites, pour le filtre.
    groups: Rc<RefCell<Vec<AlbumGroup>>>,
    ev_tx: async_channel::Sender<Event>,
    covers: Rc<CoverCache>,
}

/// Un artiste de l'onglet : ligne dépliable + ses albums (texte de filtre déjà passé par `fold`).
struct AlbumGroup {
    row: adw::ExpanderRow,
    artist: String,
    albums: Vec<AlbumRow>,
}

/// Une ligne d'album et ce qu'il faut pour le filtre et les totaux.
struct AlbumRow {
    row: adw::ActionRow,
    /// Titre et artiste, passés par `fold`.
    hay: String,
    tracks: usize,
    bytes: u64,
}

/// « 1 album », « 3 albums » (zéro : singulier, comme en français).
fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
}

/// Totaux de la ligne d'état : « 12 artistes · 34 albums · 412 pistes · 3,2 Go ».
fn totals_text(artists: usize, albums: usize, tracks: usize, bytes: u64) -> String {
    format!(
        "{} · {} · {} · {}",
        counted(artists, "artiste", "artistes"),
        counted(albums, "album", "albums"),
        counted(tracks, "piste", "pistes"),
        fmt_size(bytes)
    )
}

/// Sous-titre d'un album : pistes (« 7 pistes sur 9 » s'il est incomplet) et taille sur le disque.
fn album_subtitle(a: &offline::LocalAlbum) -> String {
    let tracks = if a.is_partial() {
        format!("{} sur {}", counted(a.tracks, "piste", "pistes"), a.expected)
    } else {
        counted(a.tracks, "piste", "pistes")
    };
    format!("{tracks} · {}", fmt_size(a.bytes))
}

/// Sous-titre d'un artiste : albums, pistes, taille, et le nombre d'albums incomplets s'il y en a.
fn artist_subtitle(items: &[offline::LocalAlbum]) -> String {
    let tracks: usize = items.iter().map(|a| a.tracks).sum();
    let bytes: u64 = items.iter().map(|a| a.bytes).sum();
    let partial = items.iter().filter(|a| a.is_partial()).count();
    let mut s = format!("{} · {} · {}", counted(items.len(), "album", "albums"), counted(tracks, "piste", "pistes"), fmt_size(bytes));
    if partial > 0 {
        s.push_str(&format!(" · {}", counted(partial, "incomplet", "incomplets")));
    }
    s
}

/// Construit l'onglet Téléchargés : le dossier de téléchargement, la recherche, l'ordre et la liste des albums.
pub(crate) fn build_local_page(ev_tx: &async_channel::Sender<Event>, covers: &Rc<CoverCache>) -> Rc<LocalView> {
    let (ev_tx, covers) = (ev_tx.clone(), covers.clone()); // valeurs possédées : `glib::clone!` ne s'applique pas à une référence
    let cfg = bandoxyde::config::load();
    let dir = Rc::new(RefCell::new(bandoxyde::config::download_dir()));

    // --- Dossier de téléchargement : chemin courant, ouvrir, changer
    let folder_row = adw::ActionRow::builder()
        .title("Dossier de téléchargement")
        .subtitle(glib::markup_escape_text(&dir.borrow().display().to_string()))
        .subtitle_selectable(true)
        .build();
    let change_btn = gtk::Button::with_label("Changer…");
    change_btn.add_css_class("flat");
    change_btn.set_valign(gtk::Align::Center);
    change_btn.set_tooltip_text(Some("Choisir un autre dossier pour les prochains téléchargements"));
    let open_btn = gtk::Button::from_icon_name("folder-open-symbolic");
    open_btn.add_css_class("flat");
    open_btn.set_valign(gtk::Align::Center);
    open_btn.set_tooltip_text(Some("Ouvrir le dossier de téléchargement dans le gestionnaire de fichiers"));
    folder_row.add_suffix(&change_btn);
    folder_row.add_suffix(&open_btn);
    let folder_box = gtk::ListBox::new();
    folder_box.add_css_class("boxed-list");
    folder_box.set_selection_mode(gtk::SelectionMode::None);
    folder_box.append(&folder_row);
    open_btn.connect_clicked(glib::clone!(
        #[strong]
        ev_tx,
        #[strong]
        dir,
        move |b| {
            let dir = dir.borrow().clone();
            if !dir.is_dir() {
                let _ = ev_tx.try_send(Event::Info("Le dossier de téléchargement sera créé au premier téléchargement.".into()));
                return;
            }
            open_folder(b.root().and_downcast::<gtk::Window>().as_ref(), &ev_tx, &dir);
        }
    ));

    // --- Recherche, ordre des artistes, état, liste
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let search = gtk::SearchEntry::builder().placeholder_text("Filtrer les albums (titre, artiste)…").hexpand(true).build();
    let sort_dd = gtk::DropDown::from_strings(&["A → Z", "Dernier téléchargé"]);
    sort_dd.set_selected(u32::from(cfg.local_sort_recent));
    sort_dd.set_tooltip_text(Some("Ordre des artistes"));
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&sort_dd);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let placeholder = gtk::Label::new(Some(
        "Aucun album téléchargé.\nUtilise le bouton de téléchargement de l'en-tête du lecteur ou « Télécharger (mp3) » dans le menu d'une ligne (Collection, Souhaits, Explorer).",
    ));
    placeholder.add_css_class("dim-label");
    placeholder.set_wrap(true);
    placeholder.set_margin_top(32);
    placeholder.set_margin_bottom(32);
    list.set_placeholder(Some(&placeholder));

    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&folder_box);
    col.append(&top);
    col.append(&status);
    col.append(&list);
    let clamp =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();
    let page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();

    let lv = Rc::new(LocalView {
        page,
        list,
        status,
        search,
        change_btn,
        menu: Rc::new(RefCell::new(None)),
        folder_row,
        dir,
        downloaded: RefCell::new(HashMap::new()),
        sort_recent: Cell::new(cfg.local_sort_recent),
        albums: RefCell::new(vec![]),
        groups: Rc::new(RefCell::new(vec![])),
        ev_tx,
        covers,
    });
    lv.search.connect_search_changed(glib::clone!(
        #[strong]
        lv,
        move |_| lv.apply_filter()
    ));
    // Ordre des artistes : mémorisé dans la config ; les lignes sont reconstruites depuis les albums déjà lus.
    sort_dd.connect_selected_notify(glib::clone!(
        #[strong]
        lv,
        move |d| {
            let recent = d.selected() == 1;
            if lv.sort_recent.replace(recent) == recent {
                return;
            }
            lv.refill();
            lv.page.vadjustment().set_value(0.0);
            spawn_save(move || bandoxyde::config::set_local_sort_recent(recent));
        }
    ));
    lv
}

impl LocalView {
    /// Affiche les `albums` lus sur le disque et le dossier de téléchargement `dir`, et retient les pages déjà téléchargées
    /// (`downloaded`, voir `Event::LocalAlbums`).
    pub(crate) fn show(&self, albums: Vec<offline::LocalAlbum>, dir: PathBuf, downloaded: HashMap<String, offline::DownloadedPage>) {
        self.folder_row.set_subtitle(&glib::markup_escape_text(&dir.display().to_string()));
        *self.dir.borrow_mut() = dir;
        *self.downloaded.borrow_mut() = downloaded;
        *self.albums.borrow_mut() = albums;
        self.refill();
    }

    /// Dossier de téléchargement courant, d'après la dernière lecture en arrière-plan (aucun accès disque).
    pub(crate) fn download_dir(&self) -> PathBuf {
        self.dir.borrow().clone()
    }

    /// Racine et dossier de l'album téléchargé pour cette page, dans le dossier de téléchargement courant OU dans un ancien (aucun
    /// accès disque).
    pub(crate) fn downloaded_page(&self, page_url: &str) -> Option<offline::DownloadedPage> {
        self.downloaded.borrow().get(page_url).cloned()
    }

    /// Dossier de l'album téléchargé pour cette page, où que ce soit (aucun accès disque).
    pub(crate) fn downloaded_dir(&self, page_url: &str) -> Option<PathBuf> {
        self.downloaded_page(page_url).map(|p| p.dir)
    }

    /// Reconstruit les lignes : une ligne dépliable par artiste, ses albums dessous (un clic charge l'album depuis le disque et le
    /// lit). La pochette de l'artiste est celle de son premier album ; celles des albums ne sont chargées qu'au premier dépliage de
    /// l'artiste (mémoire et disque ménagés). Les artistes déjà dépliés le restent.
    fn refill(&self) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let mut albums = self.albums.borrow().clone();
        offline::sort_albums(&mut albums, self.sort_recent.get());
        let open: HashSet<String> = self.groups.borrow().iter().filter(|g| g.row.is_expanded()).map(|g| g.artist.clone()).collect();
        let mut groups: Vec<AlbumGroup> = vec![];
        let mut start = 0;
        while start < albums.len() {
            let key = library::fold(&albums[start].artist);
            let end = albums[start..].iter().position(|a| library::fold(&a.artist) != key).map_or(albums.len(), |p| start + p);
            let group = build_artist_group(&albums[start..end], &open, &self.ev_tx, &self.covers, &self.menu);
            start = end;
            self.list.append(&group.row);
            groups.push(group);
        }
        *self.groups.borrow_mut() = groups;
        self.apply_filter();
    }

    fn apply_filter(&self) {
        apply_album_filter(&self.search, &self.groups, &self.status);
    }
}

/// Filtre : un artiste reste affiché si son nom ou l'un de ses albums contient tous les mots de la requête ; si c'est son nom,
/// tous ses albums restent affichés. Un filtre actif déplie les artistes retenus. Met aussi à jour la ligne d'état.
fn apply_album_filter(search: &gtk::SearchEntry, groups: &RefCell<Vec<AlbumGroup>>, status: &gtk::Label) {
    let q = library::fold(search.text().trim());
    let words: Vec<&str> = q.split_whitespace().collect();
    let all_in = |hay: &str| words.iter().all(|w| hay.contains(w));
    let (mut shown, mut total, mut tracks) = (0, 0, 0);
    let (mut bytes, mut shown_bytes) = (0_u64, 0_u64);
    for g in groups.borrow().iter() {
        let artist_hit = all_in(&g.artist);
        let mut any = false;
        for a in &g.albums {
            let hit = artist_hit || all_in(&a.hay);
            a.row.set_visible(hit);
            total += 1;
            tracks += a.tracks;
            bytes += a.bytes;
            if hit {
                shown += 1;
                shown_bytes += a.bytes;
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
        totals_text(n_artists, total, tracks, bytes)
    } else {
        format!("{} sur {total} · {}", counted(shown, "album", "albums"), fmt_size(shown_bytes))
    });
    status.set_visible(total > 0); // liste vide : le message de la liste suffit
}

/// Lit sur le disque (fil de fond) les albums de `dirs` et n'en fait qu'un : tel quel s'il n'y en a qu'un, sinon une file réunie
/// sous `name` (tous les albums d'un artiste). Un album illisible est sauté ; aucun lisible : l'erreur du dernier.
fn read_dirs(name: &str, dirs: &[PathBuf]) -> Result<Album, String> {
    let mut albums = vec![];
    let mut last_err = None;
    for d in dirs {
        match offline::album_from_dir(d) {
            Ok(a) => albums.push(a),
            Err(e) => last_err = Some(err_text(e)),
        }
    }
    if dirs.len() == 1 && albums.len() == 1 {
        return Ok(albums.remove(0));
    }
    offline::combine_albums(name, albums).ok_or_else(|| last_err.unwrap_or_else(|| "aucun album lisible".into()))
}

/// Charge des albums depuis le disque, en arrière-plan, et envoie le résultat dans l'événement construit par `wrap`
/// (`Event::Tracks` pour lire, `Event::Queue` pour ajouter à la file). Un échec devient un message d'erreur.
fn load_dirs(ev_tx: &async_channel::Sender<Event>, name: String, dirs: Vec<PathBuf>, wrap: fn(Result<Album, String>) -> Event) {
    spawn_event(ev_tx, move || match read_dirs(&name, &dirs) {
        Ok(album) => wrap(Ok(album)),
        Err(msg) => Event::Error(msg),
    });
}

/// Lit des albums depuis le disque (un seul album, ou tous ceux d'un artiste réunis en une file sous `name`).
pub(crate) fn play_dirs(ev_tx: &async_channel::Sender<Event>, name: String, dirs: Vec<PathBuf>) {
    load_dirs(ev_tx, name, dirs, Event::Tracks);
}

/// Ajoute des albums du disque à la fin de la file en cours, sans la remplacer.
pub(crate) fn enqueue_dirs(ev_tx: &async_channel::Sender<Event>, name: String, dirs: Vec<PathBuf>) {
    load_dirs(ev_tx, name, dirs, Event::Queue);
}

/// Demande confirmation, puis supprime du disque l'album téléchargé dans `dir` (en arrière-plan).
/// Le résultat arrive par `Event::LocalAlbumsChanged`, qui affiche un message et reconstruit la liste.
pub(crate) fn confirm_delete_album(window: &gtk::Window, ev_tx: &async_channel::Sender<Event>, title: &str, dir: &Path) {
    let body = format!(
        "« {title} » et ses fichiers mp3 seront effacés du disque ({}). Cette action est irréversible ; tu pourras toujours le retélécharger plus tard.",
        dir.display()
    );
    let dialog = adw::MessageDialog::builder().transient_for(window).heading("Supprimer cet album ?").body(body).build();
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

/// Ouvre le dossier `dir` dans le gestionnaire de fichiers (application par défaut des dossiers). `window` : fenêtre parente.
pub(crate) fn open_folder(window: Option<&gtk::Window>, ev_tx: &async_channel::Sender<Event>, dir: &Path) {
    let ev_tx = ev_tx.clone();
    let file = gtk::gio::File::for_path(dir);
    gtk::FileLauncher::new(Some(&file)).launch(window, None::<&gtk::gio::Cancellable>, move |res| {
        if res.is_err() {
            let _ = ev_tx.try_send(Event::Error("Impossible d'ouvrir le dossier dans le gestionnaire de fichiers.".into()));
        }
    });
}

/// Demande confirmation, puis supprime du disque tous les albums téléchargés de l'artiste (en arrière-plan).
/// Le résultat arrive par `Event::LocalAlbumsChanged`, qui affiche un message et reconstruit la liste.
pub(crate) fn confirm_delete_artist(window: &gtk::Window, ev_tx: &async_channel::Sender<Event>, artist: &str, dirs: &[PathBuf]) {
    let body = format!(
        "Les {} album(s) téléchargé(s) de « {artist} » et leurs fichiers mp3 seront effacés du disque. \
         Cette action est irréversible ; tu pourras toujours les retélécharger plus tard.",
        dirs.len()
    );
    let dialog = adw::MessageDialog::builder().transient_for(window).heading("Supprimer les albums de cet artiste ?").body(body).build();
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

/// Bouton ⋮ d'une ligne : ouvre le menu de `target` sous le bouton (voir `make_local_menu`).
fn more_button(menu: &LocalMenu, target: LocalTarget) -> gtk::Button {
    let menu = menu.clone();
    let btn = gtk::Button::from_icon_name("view-more-symbolic");
    btn.add_css_class("flat");
    btn.set_valign(gtk::Align::Center);
    btn.set_tooltip_text(Some("Actions (ou clic droit sur la ligne)"));
    btn.connect_clicked(move |b| {
        let open = menu.borrow().clone();
        if let Some(open) = open {
            open(b.upcast_ref::<gtk::Widget>(), None, b, target.clone());
        }
    });
    btn
}

/// Clic droit sur `row` : même menu que le bouton `more`, ouvert au point cliqué. `skip` : lignes filles de `row` dont le clic ne
/// la concerne pas (les albums d'un artiste, dans sa ligne dépliable).
fn add_right_click(row: &impl IsA<gtk::Widget>, menu: LocalMenu, more: gtk::Button, target: LocalTarget, skip: Vec<gtk::Widget>) {
    let right_click = gtk::GestureClick::builder().button(3).build();
    right_click.connect_pressed(glib::clone!(
        #[strong]
        more,
        move |g, _, x, y| {
            let Some(widget) = g.widget() else { return };
            if let Some(hit) = widget.pick(x, y, gtk::PickFlags::DEFAULT) {
                if skip.iter().any(|s| hit == *s || hit.is_ancestor(s)) {
                    return;
                }
            }
            let open = menu.borrow().clone();
            if let Some(open) = open {
                g.set_state(gtk::EventSequenceState::Claimed);
                open(&widget, Some((x as i32, y as i32)), &more, target.clone());
            }
        }
    ));
    row.add_controller(right_click);
}

/// Ligne dépliable d'un artiste avec ses albums téléchargés (`items` : albums consécutifs du même artiste). Elle est dépliée si
/// l'artiste (nom plié) figure dans `open`. Suffixes : ▶ (lire tous ses albums) et ⋮ (menu).
fn build_artist_group(
    items: &[offline::LocalAlbum],
    open: &HashSet<String>,
    ev_tx: &async_channel::Sender<Event>,
    covers: &Rc<CoverCache>,
    menu: &LocalMenu,
) -> AlbumGroup {
    let artist_name = items[0].artist.clone();
    let row = adw::ExpanderRow::builder().title(glib::markup_escape_text(&artist_name)).subtitle(artist_subtitle(items)).build();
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
    let target = LocalTarget::Artist { name: artist_name.clone(), albums: items.to_vec() };
    let more = more_button(menu, target.clone());
    row.add_suffix(&more);

    let mut rows = vec![];
    let mut pending: Vec<(gtk::Image, String)> = vec![];
    for a in items {
        let arow = build_album_row(a, ev_tx, menu, &mut pending);
        row.add_row(&arow);
        rows.push(AlbumRow { row: arow, hay: library::fold(&format!("{} {}", a.title, a.artist)), tracks: a.tracks, bytes: a.bytes });
    }
    // Le clic droit sur un album ouvre le menu de l'album, pas celui de l'artiste.
    let album_rows = rows.iter().map(|r| r.row.clone().upcast::<gtk::Widget>()).collect();
    add_right_click(&row, menu.clone(), more, target, album_rows);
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
    AlbumGroup { row, artist: folded_artist, albums: rows }
}

/// Pastille « Incomplet » d'un album téléchargé en partie.
fn partial_badge(a: &offline::LocalAlbum) -> gtk::Label {
    let badge = gtk::Label::new(Some("Incomplet"));
    badge.add_css_class("caption");
    badge.add_css_class("partial-badge");
    badge.set_valign(gtk::Align::Center);
    badge.set_tooltip_text(Some(&format!(
        "Téléchargé en partie : {} sur {}. « Retélécharger » dans le menu ⋮ de l'album récupère les pistes manquantes.",
        counted(a.tracks, "piste", "pistes"),
        a.expected
    )));
    badge
}

/// Ligne d'un album téléchargé : un clic le lit ; ▶ (indicateur) et ⋮ (menu), précédés de la pastille « Incomplet » s'il manque
/// des pistes. Sa pochette est ajoutée à `pending` : elle n'est chargée qu'au dépliage de l'artiste.
fn build_album_row(
    a: &offline::LocalAlbum,
    ev_tx: &async_channel::Sender<Event>,
    menu: &LocalMenu,
    pending: &mut Vec<(gtk::Image, String)>,
) -> adw::ActionRow {
    let arow = adw::ActionRow::builder().title(glib::markup_escape_text(&a.title)).subtitle(album_subtitle(a)).activatable(true).build();
    arow.set_tooltip_text(Some(&a.dir.display().to_string()));
    let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    img.set_pixel_size(40);
    if let Some(u) = &a.cover_url {
        pending.push((img.clone(), u.clone()));
    }
    arow.add_prefix(&img);
    if a.is_partial() {
        arow.add_suffix(&partial_badge(a));
    }
    arow.add_suffix(&gtk::Image::from_icon_name("media-playback-start-symbolic"));
    let target = LocalTarget::Album(a.clone());
    let more = more_button(menu, target.clone());
    arow.add_suffix(&more);
    add_right_click(&arow, menu.clone(), more, target, vec![]);
    let (name, dir) = (a.title.clone(), a.dir.clone());
    arow.connect_activated(glib::clone!(
        #[strong]
        ev_tx,
        move |_| play_dirs(&ev_tx, name.clone(), vec![dir.clone()])
    ));
    arow
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_use_the_singular_up_to_one() {
        assert_eq!(counted(0, "album", "albums"), "0 album");
        assert_eq!(counted(1, "album", "albums"), "1 album");
        assert_eq!(counted(2, "album", "albums"), "2 albums");
    }

    #[test]
    fn totals_line_gives_artists_albums_tracks_and_size() {
        assert_eq!(totals_text(12, 34, 412, 3_200_000_000), "12 artistes · 34 albums · 412 pistes · 3,2 Go");
        assert_eq!(totals_text(1, 1, 1, 0), "1 artiste · 1 album · 1 piste · 0 o");
    }

    fn album(tracks: usize, expected: usize, bytes: u64) -> offline::LocalAlbum {
        offline::LocalAlbum {
            page_url: "https://noah390.bandcamp.com/album/lacunae".into(),
            dir: PathBuf::from("/m/Noah/Lacunae"),
            title: "Lacunae".into(),
            artist: "Noah".into(),
            tracks,
            expected,
            bytes,
            at: 1,
            cover_url: None,
        }
    }

    #[test]
    fn subtitles_show_size_and_missing_tracks() {
        assert_eq!(album_subtitle(&album(9, 9, 54_300_000)), "9 pistes · 54,3 Mo");
        assert_eq!(album_subtitle(&album(7, 9, 41_000_000)), "7 pistes sur 9 · 41,0 Mo");
        assert_eq!(album_subtitle(&album(2, 0, 800)), "2 pistes · 800 o"); // nombre attendu inconnu : pas d'« incomplet »
        let items = [album(9, 9, 1_000_000), album(7, 9, 2_000_000)];
        assert_eq!(artist_subtitle(&items), "2 albums · 16 pistes · 3,0 Mo · 1 incomplet");
        assert_eq!(artist_subtitle(&items[..1]), "1 album · 9 pistes · 1,0 Mo");
    }
}
