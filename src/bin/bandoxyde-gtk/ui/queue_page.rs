//! “Player” tab as built by `Ui::build`: album header, queue search and its two buttons, track list.
//! The queue itself (current row, scrolling, saving) is in `queue.rs`.

use crate::prelude::*;

/// What the rest of the interface shares of the “Player” tab (`Ui::queue`): its widgets and the queue's content.
/// Cloning a `QueueView` copies nothing: they are only counted references.
#[derive(Clone)]
pub(crate) struct QueueView {
    pub(crate) list: gtk::ListBox,
    pub(crate) album_header: Rc<AlbumHeader>,
    /// Queue search, and the two buttons to its right: save it as a local playlist, clear it (greyed out while it is empty).
    pub(crate) search: gtk::SearchEntry,
    pub(crate) save_btn: gtk::Button,
    pub(crate) clear_btn: gtk::Button,
    /// Tracks of the queue, their rows (and each one's duration label), and the index of the current track.
    pub(crate) tracks: Rc<RefCell<Vec<Track>>>,
    pub(crate) rows: Rc<RefCell<Vec<(adw::ActionRow, gtk::Label)>>>,
    pub(crate) now_idx: Rc<Cell<usize>>,
}

/// “Player” tab: the page itself and what is kept of it in `Ui` (`view`).
pub(super) struct QueuePage {
    pub(super) page: gtk::ScrolledWindow,
    pub(super) view: QueueView,
}

pub(super) fn build_queue_page() -> QueuePage {
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    // Shown as soon as no row is visible: empty queue, but also a queue search with no result (see `wire_queue_search`).
    // There is no URL field any more: an album is started from another tab or with the header search.
    let placeholder = gtk::Label::new(Some("No track to display.\nStart an album from another tab, or search for it with the top bar."));
    placeholder.add_css_class("dim-label");
    placeholder.set_wrap(true);
    placeholder.set_justify(gtk::Justification::Center);
    placeholder.set_margin_top(48);
    placeholder.set_margin_bottom(48);
    placeholder.set_margin_start(12);
    placeholder.set_margin_end(12);
    list.set_placeholder(Some(&placeholder));

    let album_header = Rc::new(build_album_header());
    let search = gtk::SearchEntry::builder().placeholder_text("Search the queue…").hexpand(true).build();
    // “Playlist” icon (the Playlists tab's): “document-save” looked too much like the ⤓ download one.
    let save_btn = flat_icon_button(playlists_tab_icon(), "Save the queue as a local playlist");
    let clear_btn = flat_icon_button("edit-clear-all-symbolic", "Clear the queue");
    // Sensitive as long as the queue is not empty: see `sync_queue_buttons`.
    save_btn.set_sensitive(false);
    clear_btn.set_sensitive(false);
    let queue_tools = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    queue_tools.append(&search);
    queue_tools.append(&save_btn);
    queue_tools.append(&clear_btn);
    let page_col = gtk::Box::new(gtk::Orientation::Vertical, 16);
    page_col.append(&album_header.root);
    page_col.append(&queue_tools);
    page_col.append(&list);
    let clamp = page_clamp(&page_col);
    let page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();
    let view = QueueView {
        list,
        album_header,
        search,
        save_btn,
        clear_btn,
        tracks: Rc::new(RefCell::new(vec![])),
        rows: Rc::new(RefCell::new(vec![])),
        now_idx: Rc::new(Cell::new(0)),
    };
    QueuePage { page, view }
}
