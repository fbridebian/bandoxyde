//! Onglet Téléchargés : les albums téléchargés par l'appli, lisibles sans connexion Bandcamp. Une ligne dépliable par artiste, ses
//! albums dessous ; ▶ lit, ⋮ (ou clic droit) ouvre le menu de la ligne (`make_offline_menu`, `list_menu/`). En tête : le dossier de
//! téléchargement (ouvrir, changer), la recherche et l'ordre des artistes (A → Z ou dernier téléchargé, mémorisé dans `config.json`).
//! Un album téléchargé en partie porte la pastille « Incomplet ». Les playlists locales ne sont pas ici : voir `playlists_page/`
//! et `local_playlists.rs`.
//!
//! Ce fichier porte la vue (`OfflineView`), les aides de texte (totaux, sous-titres), la construction de la page et le filtre. Le reste
//! est dans deux sous-modules :
//! - `rows.rs` : groupe d'un artiste et ligne d'un album (bouton ⋮, clic droit, pastille « Incomplet ») ;
//! - `folders.rs` : actions sur les dossiers (`play_dirs`, `enqueue_dirs`, `open_folder`, `confirm_delete_album`,
//!   `confirm_delete_artist`), ré-exportées ici.

use crate::prelude::*;
use std::path::PathBuf;

mod folders;
mod rows;

pub(crate) use folders::{confirm_delete_album, confirm_delete_artist, enqueue_dirs, open_folder, play_dirs};
use rows::build_artist_group;

/// Onglet « Téléchargés » : albums téléchargés par l'appli (disponibles sans connexion Bandcamp).
pub(crate) struct OfflineView {
    pub(crate) page: gtk::ScrolledWindow,
    /// Liste des artistes (le champ de filtre est câblé dans `build_offline_page`).
    list: gtk::ListBox,
    /// Ligne d'état : totaux (artistes, albums, pistes, taille sur le disque), ou résultat du filtre.
    status: gtk::Label,
    pub(crate) search: gtk::SearchEntry,
    /// « Changer… » : ouvre le sélecteur du dossier de téléchargement (câblé par `wire_offline`, qui a besoin de `Ui`).
    pub(crate) change_btn: gtk::Button,
    /// Menu des lignes (clic droit ou ⋮), posé après coup par `wire_offline` (il a besoin de `Ui`, construit après la page).
    pub(crate) menu: OfflineMenu,
    /// Ligne « Dossier de téléchargement » : son sous-titre est le chemin courant.
    folder_row: adw::ActionRow,
    /// Dossier de téléchargement courant, lu en arrière-plan avec la liste (voir `Event::OfflineAlbums`). C'est la copie en mémoire
    /// que tout le fil GTK consulte (`download_dir`) : jamais de relecture de `config.json` sur ce fil.
    dir: Rc<RefCell<PathBuf>>,
    /// Pages déjà téléchargées, dans `dir` ou dans une autre racine de lecture (URL → racine et dossier de l'album), lues avec la
    /// liste (`downloaded_page`).
    downloaded: RefCell<HashMap<String, offline::DownloadedPage>>,
    /// Ordre des artistes : dernier téléchargé d'abord (vrai) ou de A à Z (faux).
    sort_recent: Cell<bool>,
    /// Albums reçus du disque, tels quels : changer l'ordre reconstruit les lignes sans relire le disque.
    albums: RefCell<Vec<offline::OfflineAlbum>>,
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
fn album_subtitle(a: &offline::OfflineAlbum) -> String {
    let tracks = if a.is_partial() {
        format!("{} sur {}", counted(a.tracks, "piste", "pistes"), a.expected)
    } else {
        counted(a.tracks, "piste", "pistes")
    };
    format!("{tracks} · {}", fmt_size(a.bytes))
}

/// Sous-titre d'un artiste : albums, pistes, taille, et le nombre d'albums incomplets s'il y en a.
fn artist_subtitle(items: &[offline::OfflineAlbum]) -> String {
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
pub(crate) fn build_offline_page(ev_tx: &async_channel::Sender<Event>, covers: &Rc<CoverCache>) -> Rc<OfflineView> {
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
    sort_dd.set_selected(u32::from(cfg.offline_sort_recent));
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

    let lv = Rc::new(OfflineView {
        page,
        list,
        status,
        search,
        change_btn,
        menu: Rc::new(RefCell::new(None)),
        folder_row,
        dir,
        downloaded: RefCell::new(HashMap::new()),
        sort_recent: Cell::new(cfg.offline_sort_recent),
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
            spawn_save(move || bandoxyde::config::set_offline_sort_recent(recent));
        }
    ));
    lv
}

impl OfflineView {
    /// Affiche les `albums` lus sur le disque et le dossier de téléchargement `dir`, et retient les pages déjà téléchargées
    /// (`downloaded`, voir `Event::OfflineAlbums`).
    pub(crate) fn show(&self, albums: Vec<offline::OfflineAlbum>, dir: PathBuf, downloaded: HashMap<String, offline::DownloadedPage>) {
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

    fn album(tracks: usize, expected: usize, bytes: u64) -> offline::OfflineAlbum {
        offline::OfflineAlbum {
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
