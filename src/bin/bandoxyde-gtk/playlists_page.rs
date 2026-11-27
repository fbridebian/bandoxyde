//! Onglet Playlists du compte Bandcamp (privées et publiques).

use crate::prelude::*;

/// Page « Playlists » : playlists du compte connecté (privées + publiques), comme la collection.
pub(crate) struct PlaylistView {
    pub(crate) root: gtk::Stack, // "login" | "content"
    pub(crate) store: gtk::gio::ListStore,
    pub(crate) filter: gtk::CustomFilter,
    pub(crate) filtered: gtk::FilterListModel,
    pub(crate) view: gtk::ListView,
    pub(crate) search: gtk::SearchEntry,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) more_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    pub(crate) query: Rc<RefCell<String>>,
    pub(crate) next_cursor: Rc<RefCell<Option<String>>>,
    pub(crate) syncing: Cell<bool>,
}

/// Élément du store des playlists : la playlist et son titre passé par `fold`, calculé une seule fois à l'insertion
/// (le filtre, appelé pour chaque playlist à chaque saisie, ne fait plus qu'une recherche de sous-chaînes).
/// Se déréférence en `PlaylistSummary`.
pub(crate) struct PlaylistRow {
    summary: PlaylistSummary,
    hay: String,
}

impl PlaylistRow {
    pub(crate) fn new(summary: PlaylistSummary) -> Self {
        let hay = library::fold(&summary.title);
        Self { summary, hay }
    }
}

impl std::ops::Deref for PlaylistRow {
    type Target = PlaylistSummary;
    fn deref(&self) -> &PlaylistSummary {
        &self.summary
    }
}

pub(crate) fn update_playlist_status(pv: &PlaylistView) {
    let total = pv.store.n_items();
    let shown = pv.filtered.n_items();
    let base = if pv.query.borrow().is_empty() { format!("{total} playlists") } else { format!("{shown} sur {total}") };
    pv.status.set_label(&if pv.syncing.get() { format!("{base} · chargement…") } else { base });
}

pub(crate) fn build_playlist_page(covers: Rc<CoverCache>, on_login: impl Fn() + 'static) -> Rc<PlaylistView> {
    let login_btn = gtk::Button::with_label("Se connecter");
    login_btn.add_css_class("suggested-action");
    login_btn.add_css_class("pill");
    login_btn.set_halign(gtk::Align::Center);
    login_btn.connect_clicked(move |_| on_login());
    let login_page = adw::StatusPage::builder()
        .icon_name("avatar-default-symbolic")
        .title("Connexion requise")
        .description("Connecte-toi à Bandcamp pour afficher tes playlists (privées et publiques).")
        .child(&login_btn)
        .build();

    let query = Rc::new(RefCell::new(String::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = gtk::CustomFilter::new({
        let query = query.clone();
        move |obj| {
            let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
            library::words_match(&o.borrow::<PlaylistRow>().hay, &query.borrow())
        }
    });
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let selection = gtk::NoSelection::new(Some(filtered.clone()));

    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
        img.set_pixel_size(48);
        let title = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        sub.add_css_class("dim-label");
        sub.add_css_class("caption");
        let txt = gtk::Box::new(gtk::Orientation::Vertical, 2);
        txt.set_hexpand(true);
        txt.set_valign(gtk::Align::Center);
        txt.append(&title);
        txt.append(&sub);
        let play = gtk::Image::from_icon_name("media-playback-start-symbolic");
        play.add_css_class("dim-label");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        row.set_margin_start(10);
        row.set_margin_end(12);
        row.append(&img);
        row.append(&txt);
        row.append(&play);
        item.set_child(Some(&row));
    });
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(row) = item.child().and_downcast::<gtk::Box>() else { return };
            let Some(img) = row.first_child().and_downcast::<gtk::Image>() else { return };
            let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
            let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
            let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
            let p = obj.borrow::<PlaylistRow>();
            title.set_label(&p.title);
            let vis = if p.is_private { "privée" } else { "publique" };
            sub.set_label(&format!("{} piste(s) · {}", p.num_tracks, vis));
            covers.show(&img, p.art_url.as_deref());
        }
    });
    factory.connect_unbind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            if let Some(img) = item.child().and_downcast::<gtk::Box>().and_then(|r| r.first_child()).and_downcast::<gtk::Image>() {
                covers.show(&img, None);
            }
        }
    });
    let view = gtk::ListView::new(Some(selection), Some(factory));
    view.set_single_click_activate(true);
    view.set_show_separators(true);

    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans les playlists…").hexpand(true).build();
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Recharger la liste des playlists depuis Bandcamp"));
    let more_btn = gtk::Button::with_label("Charger plus");
    more_btn.add_css_class("flat");
    more_btn.set_visible(false);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&more_btn);
    top.append(&refresh_btn);
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();
    scrolled.add_css_class("card");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&status);
    col.append(&scrolled);
    let clamp =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();

    let root = gtk::Stack::new();
    root.add_named(&login_page, Some("login"));
    root.add_named(&clamp, Some("content"));
    root.set_visible_child_name("login");

    let pv = Rc::new(PlaylistView {
        root,
        store,
        filter,
        filtered,
        view,
        search,
        refresh_btn,
        more_btn,
        status,
        query,
        next_cursor: Rc::new(RefCell::new(None)),
        syncing: Cell::new(false),
    });
    pv.search.connect_search_changed({
        let pv = pv.clone();
        move |s| {
            *pv.query.borrow_mut() = library::fold(s.text().trim());
            pv.filter.changed(gtk::FilterChange::Different);
            if pv.filtered.n_items() > 0 {
                pv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
            update_playlist_status(&pv);
        }
    });
    pv
}
