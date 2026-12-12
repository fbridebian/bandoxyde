//! Context menu of the Collection and Wishlist rows (right click or ⋮ button): play, add to the queue,
//! add to a local playlist, add to / remove from the wishlist, download (one album, or all those of an artist:
//! see `downloads`),
//! open on Bandcamp — without going through the player. In the Explorer, an artist row's menu does the same,
//! but their albums are first looked up on Bandcamp (in the background) when the chosen action runs.
//! The menu of the Downloads tab's rows (`make_offline_menu`) is here too: same actions on albums already on disk
//! (playback without network), plus open the folder, re-download an incomplete album and delete from disk.
//!
//! This file holds the types (menu targets and closures), the ♥ (`toggle_wishlist`), the popover, `Menu` (the entry builder:
//! `item`, `separator` and the common entries `add_to_local_playlist` / `open_on_bandcamp`) and the common helpers, then
//! `make_row_menu` and `make_offline_menu`. The contents of the menus are in two submodules:
//! - `remote.rs`: albums and artists of Collection, Wishlist and Explorer (`fill_album_menu`, `fill_artist_menu`,
//!   `fill_remote_artist_menu`);
//! - `downloaded.rs`: albums and artists of the Downloads tab (`fill_offline_album_menu`, `fill_offline_artist_menu`).

use crate::prelude::*;

mod downloaded;
mod remote;

use downloaded::{fill_offline_album_menu, fill_offline_artist_menu};
use remote::{fill_album_menu, fill_artist_menu, fill_remote_artist_menu};

/// What the menu is about: an album (or track), all the items of an artist whose albums are already known
/// (Collection / Wishlist), or an artist of the Explorer, whose albums are only known by going to fetch them.
pub(crate) enum RowTarget {
    Album {
        url: String,
        title: String,
    },
    Artist {
        name: String,
        urls: Vec<String>,
    },
    /// Artist of an Explorer result: `url` is their Bandcamp page. The albums are looked up when the action runs.
    RemoteArtist {
        name: String,
        url: String,
    },
}

/// Opens the menu: (widget to attach the popover to, point clicked in that widget, the row's ⋮ button, target).
/// The point is `None` for the ⋮ button (the menu opens under the button). The ⋮ button also serves as the popover's anchor for
/// “add to a local playlist”, which needs a parent button.
pub(crate) type MenuFn = Rc<dyn Fn(&gtk::Widget, Option<(i32, i32)>, &gtk::Button, RowTarget)>;

/// Row menu action. Set afterwards by `wire_lists` (like `PlayArtist`).
pub(crate) type RowMenu = LateHook<MenuFn>;

/// What the menu of a Downloads tab row is about: an album, or all the downloaded albums of an artist.
#[derive(Clone)]
pub(crate) enum OfflineTarget {
    Album(offline::OfflineAlbum),
    Artist { name: String, albums: Vec<offline::OfflineAlbum> },
}

/// Opens the menu of a Downloads tab row: same parameters as `MenuFn`, with an `OfflineTarget`.
pub(crate) type OfflineMenuFn = Rc<dyn Fn(&gtk::Widget, Option<(i32, i32)>, &gtk::Button, OfflineTarget)>;

/// Action of the Downloads tab rows' menu. Set afterwards by `wire_offline` (like `RowMenu`).
pub(crate) type OfflineMenu = LateHook<OfflineMenuFn>;

/// Detaches a popover from its parent once closed (otherwise each opening would leave one attached to the row).
pub(crate) fn unparent_when_closed(pop: &gtk::Popover) {
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
}

/// The popover of a row menu and its column of entries, with what the entries share: the row's ⋮ button (anchor of the
/// “add to a local playlist” popover) and the interface. `menu.item(label, f)` adds an entry; the entries common to several menus
/// are methods (`add_to_local_playlist`, `open_on_bandcamp`).
struct Menu<'a> {
    pop: &'a gtk::Popover,
    col: &'a gtk::Box,
    more: &'a gtk::Button,
    ui: &'a Ui,
}

impl Menu<'_> {
    /// Adds an entry to the menu: a click closes the popover and then runs `f`.
    fn item(&self, label: &str, f: impl Fn() + 'static) -> gtk::Button {
        let lbl = gtk::Label::builder().label(label).xalign(0.0).build();
        let b = gtk::Button::builder().child(&lbl).build();
        b.add_css_class("flat");
        b.connect_clicked({
            let pop = self.pop.clone();
            move |_| {
                pop.popdown();
                f();
            }
        });
        self.col.append(&b);
        b
    }

    /// Separator line before the destructive entries.
    fn separator(&self) {
        self.col.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    }

    /// “Add to a local playlist…”: `urls` are the pages to add, `label` the text of the popover that opens.
    fn add_to_local_playlist(&self, urls: Vec<String>, label: &str) {
        let Ui { ev_tx, state, .. } = self.ui.clone();
        let (more, label) = (self.more.clone(), label.to_string());
        self.item("Add to a local playlist…", move || show_add_popover(&more, urls.clone(), &label, &ev_tx, &state));
    }

    /// An entry of the menu of an Explorer artist (`name`, whose page is `url`): the click looks up their albums (`with_artist_urls`:
    /// network, in the background, with a message) then runs `f` with their addresses, on the interface thread.
    fn remote_artist_item(&self, label: &str, name: &str, url: &str, f: impl Fn(Vec<String>) + 'static) {
        let ev_tx = self.ui.ev_tx.clone();
        let (name, url, f) = (name.to_string(), url.to_string(), Rc::new(f));
        self.item(label, move || {
            let f = f.clone();
            with_artist_urls(name.clone(), url.clone(), ev_tx.clone(), move |urls| f(urls));
        });
    }

    /// “Open on Bandcamp”: opens `uri` in the default browser.
    fn open_on_bandcamp(&self, uri: String) {
        let Ui { window, ev_tx, .. } = self.ui.clone();
        self.item("Open on Bandcamp", move || open_in_browser(&window, &uri, &ev_tx));
    }
}

/// Adds `url` to the Bandcamp wishlist, or removes it if it is already there (same logic for the ♥ in the player header
/// and for the context menus of Collection, Wishlist and Explorer). The result arrives through `Event::Wishlisted`.
/// Returns true if a network request went out (the caller can then grey out their button until that event).
pub(crate) fn toggle_wishlist(ui: &Ui, url: String, title: String) -> bool {
    if bandcamp::page_kind(&url).is_none() {
        return false;
    }
    let ev_tx = ui.ev_tx.clone();
    let Some((identity, fan)) = session(&ui.state) else {
        let _ = ev_tx.try_send(Event::Info("Log in to Bandcamp to manage your wishlist.".into()));
        return false;
    };
    if ui.pages.wish_view.has_url(&url) {
        // Already in the wishlist: remove it.
        spawn_event(&ev_tx, move || {
            let r = bandoxyde::collect::remove_from_wishlist(&url, &identity, fan.id).map(|()| {
                // Disk cache up to date: incremental sync does not detect removals.
                let _ = library::remove_cached(ListKind::Wishlist, fan.id, &url);
                title
            });
            Event::Wishlisted { added: false, url, result: r.map_err(err_text) }
        });
        return true;
    }
    // Already known on the app side: no need to ask Bandcamp.
    if ui.pages.col_view.has_url(&url) {
        let _ = ev_tx.try_send(Event::Info("This album is already in your collection.".into()));
        return false;
    }
    spawn_event(&ev_tx, move || {
        let r = bandoxyde::collect::add_to_wishlist(&url, &identity, fan.id).map(|()| title);
        Event::Wishlisted { added: true, url, result: r.map_err(err_text) }
    });
    true
}

/// Opens an address in the default browser. Only `https://` addresses go out (`bandcamp::is_https`): an address from a remote
/// page or from an edited `album.json` must not be able to launch another scheme (`file://`, `smb://`…).
fn open_in_browser(window: &adw::ApplicationWindow, uri: &str, ev_tx: &async_channel::Sender<Event>) {
    let ev_tx = ev_tx.clone();
    if !bandcamp::is_https(uri) {
        let _ = ev_tx.try_send(Event::Error("Address refused: only https addresses are opened.".into()));
        return;
    }
    gtk::UriLauncher::new(uri).launch(Some(window), None::<&gtk::gio::Cancellable>, move |res| {
        if res.is_err() {
            let _ = ev_tx.try_send(Event::Error("Cannot open the link in the browser.".into()));
        }
    });
}

/// Shows the “add to a local playlist” popover for `urls`, attached to the row's ⋮ button.
fn show_add_popover(more: &gtk::Button, urls: Vec<String>, label: &str, ev_tx: &async_channel::Sender<Event>, state: &Rc<State>) {
    add_local_popover_multi(more, urls, label, ev_tx.clone(), state.clone()).popup();
}

/// Looks up (network, in the background) the albums and singles of an Explorer artist, then runs `f` with their addresses
/// on the interface thread. A message reports the lookup, then the absence of results or the error.
fn with_artist_urls(name: String, url: String, ev_tx: async_channel::Sender<Event>, f: impl FnOnce(Vec<String>) + 'static) {
    let _ = ev_tx.try_send(Event::Info(format!("Looking up the albums by {name}…")));
    let searched = name.clone();
    spawn_then(
        move || {
            discover::artist_albums(&url, &searched)
                .map(|hits| hits.into_iter().filter(|h| h.kind.is_playable()).map(|h| h.url).collect::<Vec<_>>())
                .map_err(err_text)
        },
        move |result| match result {
            Some(Ok(urls)) if !urls.is_empty() => f(urls),
            Some(Ok(_)) => {
                let _ = ev_tx.try_send(Event::Info(format!("No album found for “{name}”.")));
            }
            Some(Err(msg)) => {
                let _ = ev_tx.try_send(Event::Error(msg));
            }
            None => {}
        },
    );
}

/// What the menu entries share: the interface and the loading actions.
#[derive(Clone)]
struct MenuCtx {
    ui: Ui,
    load_url: Rc<dyn Fn(String)>,
    load_artist: Rc<dyn Fn(String, Vec<String>)>,
    enqueue: Rc<dyn Fn(String, Vec<String>)>,
}

/// Builds the “open the menu” action of the Collection / Wishlist rows.
pub(crate) fn make_row_menu(ui: &Ui, act: &Actions) -> MenuFn {
    let Actions { load_url, load_artist, enqueue, .. } = act.clone();
    let ctx = MenuCtx { ui: ui.clone(), load_url, load_artist, enqueue };
    Rc::new(move |parent: &gtk::Widget, point: Option<(i32, i32)>, more: &gtk::Button, target: RowTarget| {
        popup_menu(parent, point, |pop, col| {
            let menu = Menu { pop, col, more, ui: &ctx.ui };
            match target {
                RowTarget::Album { url, title } => fill_album_menu(&ctx, &menu, url, title),
                RowTarget::Artist { name, urls } => fill_artist_menu(&ctx, &menu, name, urls),
                RowTarget::RemoteArtist { name, url } => fill_remote_artist_menu(&ctx, &menu, name, url),
            }
        });
    })
}

/// Popover of a row menu: attached to `parent`, at the clicked point if there is one (otherwise under the widget); `fill` adds the
/// entries (`Menu::item`). It is detached from its parent when closed.
fn popup_menu(parent: &gtk::Widget, point: Option<(i32, i32)>, fill: impl FnOnce(&gtk::Popover, &gtk::Box)) {
    let pop = gtk::Popover::new();
    pop.set_parent(parent);
    pop.set_has_arrow(false);
    if let Some((x, y)) = point {
        pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x, y, 1, 1)));
    }
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    col.set_margin_top(4);
    col.set_margin_bottom(4);
    col.set_margin_start(4);
    col.set_margin_end(4);
    fill(&pop, &col);
    pop.set_child(Some(&col));
    unparent_when_closed(&pop);
    pop.popup();
}

/// Builds the “open the menu” action of the Downloads tab rows.
pub(crate) fn make_offline_menu(ui: &Ui) -> OfflineMenuFn {
    let ui = ui.clone();
    Rc::new(move |parent: &gtk::Widget, point: Option<(i32, i32)>, more: &gtk::Button, target: OfflineTarget| {
        popup_menu(parent, point, |pop, col| {
            let menu = Menu { pop, col, more, ui: &ui };
            match target {
                OfflineTarget::Album(album) => fill_offline_album_menu(&menu, album),
                OfflineTarget::Artist { name, albums } => fill_offline_artist_menu(&menu, name, albums),
            }
        });
    })
}
