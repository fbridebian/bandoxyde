//! Downloads tab: the albums downloaded by the app, playable without a Bandcamp login. One expandable row per artist, their
//! albums below; ▶ plays, ⋮ (or right click) opens the row menu (`make_offline_menu`, `list_menu/`). At the top: the download
//! folder (open, change), the search and the artist order (A → Z or last downloaded, remembered in `config.json`).
//! A partly downloaded album carries the “Incomplete” badge. Local playlists are not here: see `playlists_page/`
//! and `local_playlists.rs`.
//!
//! This file holds the view (`OfflineView`), the text helpers (totals, subtitles), the page construction and the filter. The rest
//! is in two submodules:
//! - `rows.rs`: an artist's group and an album's row (⋮ button, right click, “Incomplete” badge);
//! - `folders.rs`: folder actions (`play_dirs`, `enqueue_dirs`, `open_folder`, `confirm_delete_album`,
//!   `confirm_delete_artist`), re-exported here.

use crate::prelude::*;
use std::path::PathBuf;

mod folders;
mod rows;

pub(crate) use folders::{confirm_delete_album, confirm_delete_artist, enqueue_dirs, open_folder, play_dirs};
use rows::build_artist_group;

/// “Downloads” tab: albums downloaded by the app (available without a Bandcamp login).
pub(crate) struct OfflineView {
    pub(crate) page: gtk::ScrolledWindow,
    /// List of artists (the filter field is wired in `build_offline_page`).
    list: gtk::ListBox,
    /// Status line: totals (artists, albums, tracks, size on disk), or the filter result.
    status: gtk::Label,
    pub(crate) search: gtk::SearchEntry,
    /// “Change…”: opens the download folder chooser (wired by `wire_offline`, which needs `Ui`).
    pub(crate) change_btn: gtk::Button,
    /// Row menu (right click or ⋮), set afterwards by `wire_offline` (it needs `Ui`, built after the page).
    pub(crate) menu: OfflineMenu,
    /// “Download folder” row: its subtitle is the current path.
    folder_row: adw::ActionRow,
    /// Current download folder, read in the background with the list (see `Event::OfflineAlbums`). It is the in-memory copy
    /// that the whole GTK thread consults (`download_dir`): never a re-read of `config.json` on this thread.
    dir: Rc<RefCell<PathBuf>>,
    /// Pages already downloaded, in `dir` or in another reading root (URL → root and album folder), read with the
    /// list (`downloaded_page`).
    downloaded: RefCell<HashMap<String, offline::DownloadedPage>>,
    /// Artist order: last downloaded first (true) or A to Z (false).
    sort_recent: Cell<bool>,
    /// Albums received from the disk, as is: changing the order rebuilds the rows without re-reading the disk.
    albums: RefCell<Vec<offline::OfflineAlbum>>,
    /// Built artist and album rows, for the filter.
    groups: Rc<RefCell<Vec<AlbumGroup>>>,
    ev_tx: async_channel::Sender<Event>,
    covers: Rc<CoverCache>,
}

/// An artist of the tab: expandable row + their albums (filter text already passed through `fold`).
struct AlbumGroup {
    row: adw::ExpanderRow,
    artist: String,
    albums: Vec<AlbumRow>,
}

/// An album row and what is needed for the filter and the totals.
struct AlbumRow {
    row: adw::ActionRow,
    /// Title and artist, passed through `fold`.
    hay: String,
    tracks: usize,
    bytes: u64,
}

/// “1 album”, “3 albums” (zero: plural).
fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Status line totals: “12 artists · 34 albums · 412 tracks · 3.2 GB”.
fn totals_text(artists: usize, albums: usize, tracks: usize, bytes: u64) -> String {
    format!(
        "{} · {} · {} · {}",
        counted(artists, "artist", "artists"),
        counted(albums, "album", "albums"),
        counted(tracks, "track", "tracks"),
        fmt_size(bytes)
    )
}

/// Subtitle of an album: tracks (“7 tracks of 9” if it is incomplete) and size on disk.
fn album_subtitle(a: &offline::OfflineAlbum) -> String {
    let tracks = if a.is_partial() {
        format!("{} of {}", counted(a.tracks, "track", "tracks"), a.expected)
    } else {
        counted(a.tracks, "track", "tracks")
    };
    format!("{tracks} · {}", fmt_size(a.bytes))
}

/// Subtitle of an artist: albums, tracks, size, and the number of incomplete albums if any.
fn artist_subtitle(items: &[offline::OfflineAlbum]) -> String {
    let tracks: usize = items.iter().map(|a| a.tracks).sum();
    let bytes: u64 = items.iter().map(|a| a.bytes).sum();
    let partial = items.iter().filter(|a| a.is_partial()).count();
    let mut s = format!("{} · {} · {}", counted(items.len(), "album", "albums"), counted(tracks, "track", "tracks"), fmt_size(bytes));
    if partial > 0 {
        s.push_str(&format!(" · {}", counted(partial, "incomplete", "incomplete")));
    }
    s
}

/// Builds the Downloads tab: the download folder, the search, the order and the album list. `cfg`: the configuration
/// read once at startup (`main`); the page does not read `config.json` (GTK thread).
pub(crate) fn build_offline_page(
    ev_tx: &async_channel::Sender<Event>,
    covers: &Rc<CoverCache>,
    cfg: &bandoxyde::config::Config,
) -> Rc<OfflineView> {
    let (ev_tx, covers) = (ev_tx.clone(), covers.clone()); // owned values: `glib::clone!` does not apply to a reference
    let dir = Rc::new(RefCell::new(cfg.effective_download_dir()));

    // --- Download folder: current path, open, change
    let folder_row = adw::ActionRow::builder()
        .title("Download folder")
        .subtitle(glib::markup_escape_text(&dir.borrow().display().to_string()))
        .subtitle_selectable(true)
        .build();
    let change_btn = flat_label_button("Change…");
    change_btn.set_valign(gtk::Align::Center);
    change_btn.set_tooltip_text(Some("Choose another folder for the next downloads"));
    let open_btn = flat_icon_button("folder-open-symbolic", "Open the download folder in the file manager");
    open_btn.set_valign(gtk::Align::Center);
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
            let (window, ev_tx) = (b.root().and_downcast::<gtk::Window>(), ev_tx.clone());
            // The folder may be on a NAS: the test runs in the background, never in the GTK thread.
            spawn_then(
                move || (dir.is_dir(), dir),
                move |found| match found {
                    Some((true, dir)) => open_folder(window.as_ref(), &ev_tx, &dir),
                    Some((false, _)) => {
                        let _ = ev_tx.try_send(Event::Info("The download folder will be created on the first download.".into()));
                    }
                    None => {}
                },
            );
        }
    ));

    // --- Search, artist order, status, list
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let search = gtk::SearchEntry::builder().placeholder_text("Filter albums (title, artist)…").hexpand(true).build();
    let sort_dd = gtk::DropDown::from_strings(&["A → Z", "Last downloaded"]);
    sort_dd.set_selected(u32::from(cfg.offline_sort_recent));
    sort_dd.set_tooltip_text(Some("Artist order"));
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&sort_dd);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let placeholder = gtk::Label::new(Some(
        "No downloaded albums.\nUse the download button in the player header or “Download (mp3)” in a row's menu (Collection, Wishlist, Explorer).",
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
    let clamp = page_clamp(&col);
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
    // Artist order: remembered in the config; the rows are rebuilt from the albums already read.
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
    /// Shows the `albums` read from disk and the download folder `dir`, and remembers the already downloaded pages
    /// (`downloaded`, voir `Event::OfflineAlbums`).
    pub(crate) fn show(&self, albums: Vec<offline::OfflineAlbum>, dir: PathBuf, downloaded: HashMap<String, offline::DownloadedPage>) {
        self.folder_row.set_subtitle(&glib::markup_escape_text(&dir.display().to_string()));
        *self.dir.borrow_mut() = dir;
        *self.downloaded.borrow_mut() = downloaded;
        *self.albums.borrow_mut() = albums;
        self.refill();
    }

    /// Current download folder, from the last background read (no disk access).
    pub(crate) fn download_dir(&self) -> PathBuf {
        self.dir.borrow().clone()
    }

    /// Root and folder of the album downloaded for this page, in the current download folder OR in an old one (no
    /// disk access).
    pub(crate) fn downloaded_page(&self, page_url: &str) -> Option<offline::DownloadedPage> {
        self.downloaded.borrow().get(page_url).cloned()
    }

    /// Folder of the downloaded album for this page, wherever it is (no disk access).
    pub(crate) fn downloaded_dir(&self, page_url: &str) -> Option<PathBuf> {
        self.downloaded_page(page_url).map(|p| p.dir)
    }

    /// Rebuilds the rows: one expandable row per artist, their albums below (a click loads the album from disk and
    /// plays it). The artist's cover is that of their first album; the albums' are only loaded on the artist's first expansion
    /// (memory and disk spared). Artists already expanded stay expanded.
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
            let key = text::fold(&albums[start].artist);
            let end = albums[start..].iter().position(|a| text::fold(&a.artist) != key).map_or(albums.len(), |p| start + p);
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

/// Filter: an artist stays displayed if their name or one of their albums contains all the words of the query; if it is their name,
/// all their albums stay displayed. An active filter expands the retained artists. Also updates the status line.
fn apply_album_filter(search: &gtk::SearchEntry, groups: &RefCell<Vec<AlbumGroup>>, status: &gtk::Label) {
    let q = text::fold(search.text().trim());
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
        format!("{} of {total} · {}", counted(shown, "album", "albums"), fmt_size(shown_bytes))
    });
    status.set_visible(total > 0); // empty list: the list's message is enough
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_singular_only_for_one() {
        assert_eq!(counted(0, "album", "albums"), "0 albums");
        assert_eq!(counted(1, "album", "albums"), "1 album");
        assert_eq!(counted(2, "album", "albums"), "2 albums");
    }

    #[test]
    fn totals_line_gives_artists_albums_tracks_and_size() {
        assert_eq!(totals_text(12, 34, 412, 3_200_000_000), "12 artists · 34 albums · 412 tracks · 3.2 GB");
        assert_eq!(totals_text(1, 1, 1, 0), "1 artist · 1 album · 1 track · 0 B");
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
        assert_eq!(album_subtitle(&album(9, 9, 54_300_000)), "9 tracks · 54.3 MB");
        assert_eq!(album_subtitle(&album(7, 9, 41_000_000)), "7 tracks of 9 · 41.0 MB");
        assert_eq!(album_subtitle(&album(2, 0, 800)), "2 tracks · 800 B"); // expected count unknown: no “incomplete”
        let items = [album(9, 9, 1_000_000), album(7, 9, 2_000_000)];
        assert_eq!(artist_subtitle(&items), "2 albums · 16 tracks · 3.0 MB · 1 incomplete");
        assert_eq!(artist_subtitle(&items[..1]), "1 album · 9 tracks · 1.0 MB");
    }
}
