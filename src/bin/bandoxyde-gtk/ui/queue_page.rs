//! Onglet « Lecteur » tel que le construit `Ui::build` : en-tête de l'album, recherche dans la file et ses deux boutons, liste des pistes.
//! La file elle-même (ligne en cours, défilement, enregistrement) est dans `queue.rs`.

use crate::prelude::*;

/// Ce que le reste de l'interface partage de l'onglet « Lecteur » (`Ui::queue`) : ses widgets et le contenu de la file.
/// Cloner un `QueueView` ne copie rien : ce ne sont que des références comptées.
#[derive(Clone)]
pub(crate) struct QueueView {
    pub(crate) list: gtk::ListBox,
    pub(crate) album_header: Rc<AlbumHeader>,
    /// Recherche dans la file, et les deux boutons à sa droite : l'enregistrer comme playlist locale, la vider (grisés tant qu'elle est vide).
    pub(crate) search: gtk::SearchEntry,
    pub(crate) save_btn: gtk::Button,
    pub(crate) clear_btn: gtk::Button,
    /// Pistes de la file, leurs lignes (et l'étiquette de durée de chacune), et l'indice de la piste en cours.
    pub(crate) tracks: Rc<RefCell<Vec<Track>>>,
    pub(crate) rows: Rc<RefCell<Vec<(adw::ActionRow, gtk::Label)>>>,
    pub(crate) now_idx: Rc<Cell<usize>>,
}

/// Onglet « Lecteur » : la page elle-même et ce qu'on en garde dans `Ui` (`view`).
pub(super) struct QueuePage {
    pub(super) page: gtk::ScrolledWindow,
    pub(super) view: QueueView,
}

pub(super) fn build_queue_page() -> QueuePage {
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    // Affiché dès qu'aucune ligne n'est visible : file vide, mais aussi recherche dans la file sans résultat (voir `wire_queue_search`).
    // Il n'y a plus de champ d'URL : on lance un album depuis un autre onglet ou avec la recherche de l'en-tête.
    let placeholder =
        gtk::Label::new(Some("Aucune piste à afficher.\nLance un album depuis un autre onglet, ou cherche-le avec la barre du haut."));
    placeholder.add_css_class("dim-label");
    placeholder.set_wrap(true);
    placeholder.set_justify(gtk::Justification::Center);
    placeholder.set_margin_top(48);
    placeholder.set_margin_bottom(48);
    placeholder.set_margin_start(12);
    placeholder.set_margin_end(12);
    list.set_placeholder(Some(&placeholder));

    let album_header = Rc::new(build_album_header());
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans la file…").hexpand(true).build();
    // Icône « playlist » (celle de l'onglet Playlists) : « document-save » ressemblait trop au ⤓ de téléchargement.
    let save_btn = flat_icon_button(playlists_tab_icon(), "Enregistrer la file comme playlist locale");
    let clear_btn = flat_icon_button("edit-clear-all-symbolic", "Vider la file");
    // Sensibles tant que la file n'est pas vide : voir `sync_queue_buttons`.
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
