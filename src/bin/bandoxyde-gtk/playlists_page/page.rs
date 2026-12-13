//! Playlists tab, page construction: model (filter, expandable tree), top bar, source selector, status and list.

use super::rows::{build_node_factory, build_row_actions};
use super::{update_playlist_status, PlChildren, PlNode, PlaylistDownloader, PlaylistView, TrackLoader};
use crate::prelude::*;

/// Builds the Playlists tab: search, source selector, creation of a local playlist, expandable list.
/// `on_login`: “Log in” button, visible when no account is connected. `cfg`: the configuration read once at
/// startup (`main`); the page does not read `config.json` (GTK thread).
pub(crate) fn build_playlist_page(
    covers: Rc<CoverCache>,
    on_login: impl Fn() + 'static,
    cfg: &bandoxyde::config::Config,
) -> Rc<PlaylistView> {
    let show_local = Rc::new(Cell::new(cfg.playlists_sources.shows_local()));
    let show_online = Rc::new(Cell::new(cfg.playlists_sources.shows_online()));
    let query = Rc::new(RefCell::new(String::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = build_filter(&query, &show_local, &show_online);
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let children: PlChildren = Rc::new(RefCell::new(HashMap::new()));
    let local_children: PlChildren = Rc::new(RefCell::new(HashMap::new()));
    let tree = build_tree_model(&filtered, &children, &local_children);
    let selection = gtk::NoSelection::new(Some(tree.clone()));
    let load_tracks: TrackLoader = Rc::new(RefCell::new(None));
    let download_playlist: PlaylistDownloader = Rc::new(RefCell::new(None));
    let local_hook: LocalActionHook = Rc::new(RefCell::new(None));

    let view = gtk::ListView::new(Some(selection), Some(build_node_factory(covers, load_tracks.clone())));
    view.set_single_click_activate(true);
    view.set_show_separators(true);
    // The buttons of a row trigger an action of the `playlists` group with the address, the name or the (playlist, address) pair
    // as parameter (set on each binding of the row, see `RowParts::show`): rows are recycled, nothing is captured.
    view.insert_action_group("playlists", Some(&build_row_actions(&download_playlist, &local_hook)));

    let PlaylistControls {
        content,
        search,
        refresh_btn,
        more_btn,
        login_btn,
        create_menu,
        new_entry,
        create_btn,
        all_btn,
        local_btn,
        online_btn,
        status,
    } = build_controls(&view, &show_local, &show_online, on_login);

    let pv = Rc::new(PlaylistView {
        root: content,
        store,
        filter,
        filtered,
        tree,
        view,
        search,
        refresh_btn,
        more_btn,
        login_btn,
        create_menu,
        new_entry,
        create_btn,
        all_btn,
        local_btn,
        online_btn,
        status,
        query,
        next_cursor: Rc::new(RefCell::new(None)),
        syncing: Cell::new(false),
        n_local: Cell::new(0),
        local_gen: Generation::default(),
        show_local,
        show_online,
        logged_out: Cell::new(false),
        children,
        local_children,
        requested: RefCell::new(HashSet::new()),
        load_tracks,
        download_playlist,
        local_hook,
    });
    pv.search.connect_search_changed(glib::clone!(
        #[strong]
        pv,
        move |s| {
            *pv.query.borrow_mut() = text::fold(s.text().trim());
            pv.filter.changed(gtk::FilterChange::Different);
            if pv.filtered.n_items() > 0 {
                pv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
            update_playlist_status(&pv);
        }
    ));
    connect_source_toggle(&pv, &pv.all_btn, (true, true));
    connect_source_toggle(&pv, &pv.local_btn, (true, false));
    connect_source_toggle(&pv, &pv.online_btn, (false, true));
    update_playlist_status(&pv);
    pv
}

/// A button of the source selector: once active, it sets the displayed sources to `(local, online)`.
fn connect_source_toggle(pv: &Rc<PlaylistView>, button: &gtk::ToggleButton, sources: (bool, bool)) {
    let pv = pv.clone();
    button.connect_toggled(move |b| {
        if !b.is_active() {
            return; // the button losing activation: the newly active one takes care of it
        }
        pv.show_local.set(sources.0);
        pv.show_online.set(sources.1);
        pv.sources_changed();
    });
}

/// Filter: the search and the displayed sources only apply to playlists, tracks and entries follow their playlist.
fn build_filter(query: &Rc<RefCell<String>>, show_local: &Rc<Cell<bool>>, show_online: &Rc<Cell<bool>>) -> gtk::CustomFilter {
    // Parameters received by reference: we own them before the closure (`glib::clone!` would clone the reference, see `CLAUDE.md`).
    let (query, show_local, show_online) = (query.clone(), show_local.clone(), show_online.clone());
    gtk::CustomFilter::new(move |obj| {
        let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
        let node = o.borrow::<PlNode>();
        match &*node {
            PlNode::Playlist(p) => show_online.get() && text::words_match(&p.hay, &query.borrow()),
            PlNode::Local(l) => show_local.get() && text::words_match(&l.hay, &query.borrow()),
            _ => true,
        }
    })
}

/// Tree playlists → tracks or entries. Expanding creates (once) the playlist's child rows: for an account playlist,
/// first “Loading…”, whose display starts reading its tracks; for a local playlist, its entries. `create_func`
/// is also used to know whether a row has children: it must therefore not start anything itself.
fn build_tree_model(filtered: &gtk::FilterListModel, children: &PlChildren, local_children: &PlChildren) -> gtk::TreeListModel {
    // Parameters received by reference: we own them before the closure (`glib::clone!` would clone the reference, see `CLAUDE.md`).
    let (children, local_children) = (children.clone(), local_children.clone());
    gtk::TreeListModel::new(filtered.clone(), false, false, move |obj| {
        let boxed = obj.downcast_ref::<glib::BoxedAnyObject>()?;
        match &*boxed.borrow::<PlNode>() {
            PlNode::Playlist(p) => {
                let mut map = children.borrow_mut();
                let store = map.entry(p.url.clone()).or_insert_with(|| {
                    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
                    store.append(&glib::BoxedAnyObject::new(PlNode::Loading(p.url.clone())));
                    store
                });
                Some(store.clone().upcast())
            }
            // An empty local playlist has nothing to expand.
            PlNode::Local(l) if !l.entries.is_empty() => {
                let mut map = local_children.borrow_mut();
                let store = map.entry(l.name.clone()).or_insert_with(|| {
                    let nodes: Vec<glib::BoxedAnyObject> = l
                        .entries
                        .iter()
                        .map(|e| glib::BoxedAnyObject::new(PlNode::LocalEntry { playlist: l.name.clone(), entry: e.clone() }))
                        .collect();
                    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
                    store.splice(0, 0, &nodes);
                    store
                });
                Some(store.clone().upcast())
            }
            _ => None, // a track, an entry or a placeholder row has no children
        }
    })
}

/// Top bar (search, new local playlist, “Load more”, refresh, login), source selector and list
/// status, then the list itself, in a centered column.
struct PlaylistControls {
    content: adw::Clamp,
    search: gtk::SearchEntry,
    refresh_btn: gtk::Button,
    more_btn: gtk::Button,
    login_btn: gtk::Button,
    create_menu: gtk::MenuButton,
    new_entry: gtk::Entry,
    create_btn: gtk::Button,
    all_btn: gtk::ToggleButton,
    local_btn: gtk::ToggleButton,
    online_btn: gtk::ToggleButton,
    status: gtk::Label,
}

/// “+” button: popover with the name of the new local playlist. Returns the button, the field and the “Create” button.
fn build_create_menu() -> (gtk::MenuButton, gtk::Entry, gtk::Button) {
    let new_entry = gtk::Entry::builder().placeholder_text("Name of the new local playlist…").width_request(260).build();
    let create_btn = gtk::Button::with_label("Create");
    create_btn.add_css_class("suggested-action");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.set_margin_top(12);
    row.set_margin_bottom(12);
    row.set_margin_start(12);
    row.set_margin_end(12);
    row.append(&new_entry);
    row.append(&create_btn);
    let pop = gtk::Popover::builder().child(&row).build();
    let menu = gtk::MenuButton::builder().icon_name("list-add-symbolic").popover(&pop).build();
    menu.add_css_class("flat");
    menu.set_tooltip_text(Some("Create a local playlist"));
    // The field takes focus on opening: the name can be typed right away.
    pop.connect_show(glib::clone!(
        #[strong]
        new_entry,
        move |_| {
            new_entry.grab_focus();
        }
    ));
    (menu, new_entry, create_btn)
}

/// Selector of the displayed sources: three linked buttons, only one active (All, Local, Online), set from `show_local` and
/// `show_online`. `PlaylistView` wires their signals.
fn build_source_toggle(
    show_local: &Cell<bool>,
    show_online: &Cell<bool>,
) -> (gtk::Box, gtk::ToggleButton, gtk::ToggleButton, gtk::ToggleButton) {
    let all_btn = gtk::ToggleButton::with_label("All");
    let local_btn = gtk::ToggleButton::with_label("Local");
    let online_btn = gtk::ToggleButton::with_label("Online");
    local_btn.set_group(Some(&all_btn));
    online_btn.set_group(Some(&all_btn));
    all_btn.set_tooltip_text(Some("Show local playlists and those of the account"));
    local_btn.set_tooltip_text(Some("Show only local playlists"));
    online_btn.set_tooltip_text(Some("Show only account (online) playlists"));
    match (show_local.get(), show_online.get()) {
        (true, false) => local_btn.set_active(true),
        (false, true) => online_btn.set_active(true),
        _ => all_btn.set_active(true),
    }
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("linked");
    bar.append(&all_btn);
    bar.append(&local_btn);
    bar.append(&online_btn);
    (bar, all_btn, local_btn, online_btn)
}

/// Builds the page: top bar, status and list (see `PlaylistControls`).
fn build_controls(
    view: &gtk::ListView,
    show_local: &Cell<bool>,
    show_online: &Cell<bool>,
    on_login: impl Fn() + 'static,
) -> PlaylistControls {
    let search = gtk::SearchEntry::builder().placeholder_text("Search playlists…").hexpand(true).build();
    let (create_menu, new_entry, create_btn) = build_create_menu();
    let (sources_bar, all_btn, local_btn, online_btn) = build_source_toggle(show_local, show_online);
    let refresh_btn = flat_icon_button("view-refresh-symbolic", "Reload the account's playlist list from Bandcamp");
    refresh_btn.set_sensitive(false); // active once logged in: `PlaylistView::set_session`
    let more_btn = flat_label_button("Load more");
    more_btn.set_visible(false);
    let login_btn = flat_label_button("Log in");
    login_btn.set_tooltip_text(Some("Log in to Bandcamp to show your account's playlists (private and public)"));
    login_btn.set_visible(false); // shown by `PlaylistView::set_session(false)`
    login_btn.connect_clicked(move |_| on_login());
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&login_btn);
    top.append(&more_btn);
    top.append(&create_menu);
    top.append(&refresh_btn);
    let status = gtk::Label::builder().xalign(1.0).hexpand(true).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let filter_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    filter_row.append(&sources_bar);
    filter_row.append(&status);
    let scrolled = list_frame(view);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&filter_row);
    col.append(&scrolled);
    let content = page_clamp(&col);
    PlaylistControls {
        content,
        search,
        refresh_btn,
        more_btn,
        login_btn,
        create_menu,
        new_entry,
        create_btn,
        all_btn,
        local_btn,
        online_btn,
        status,
    }
}
