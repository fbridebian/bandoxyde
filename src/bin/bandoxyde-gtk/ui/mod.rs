//! Interface: shared widgets and states (`Ui`), built only once.

mod header;
mod player_bar;
mod queue_page;

use crate::prelude::*;
pub(crate) use header::HeaderMenu;
use header::{build_header, HeaderParts};
pub(crate) use player_bar::PlayerBar;
use player_bar::{build_player_bar, PlayerBarParts};
pub(crate) use queue_page::QueueView;
use queue_page::{build_queue_page, QueuePage};
use std::sync::atomic::AtomicBool;

/// The six tab pages (besides “Player”, see `QueueView`) and the stack that contains them (`Ui::pages`).
#[derive(Clone)]
pub(crate) struct PageViews {
    pub(crate) col_view: Rc<ListView>,
    pub(crate) wish_view: Rc<ListView>,
    pub(crate) pl_view: Rc<PlaylistView>,
    pub(crate) offline_view: Rc<OfflineView>,
    pub(crate) explorer_view: Rc<ExplorerView>,
    pub(crate) feed_view: Rc<FeedView>,
    pub(crate) view_stack: adw::ViewStack,
}

/// What the interface knows about the current playback (`Ui::playback`): position, state, and the album or playlist shown by the header.
#[derive(Clone)]
pub(crate) struct PlaybackState {
    pub(crate) cur_pos: Rc<Cell<f64>>,
    pub(crate) playing: Rc<Cell<bool>>,
    /// True while the person drags the progress bar.
    pub(crate) seeking: Rc<Cell<bool>>,
    pub(crate) album_art: Rc<RefCell<Option<String>>>,
    /// URL of the page whose info the header currently displays (album or playlist).
    pub(crate) header_url: Rc<RefCell<String>>,
    /// Album/track page currently loaded (empty if playlist): target of the header's “+”.
    pub(crate) current_page_url: Rc<RefCell<String>>,
}

/// States specific to the Explorer tab that are not in `ExplorerView` (`Ui::explorer`).
#[derive(Clone)]
pub(crate) struct ExplorerState {
    /// Next unread page of the Explorer's discovery (may exceed the requested page when filters forced the sweep of
    /// several pages).
    pub(crate) discover_next_page: Rc<Cell<u32>>,
    /// Generation of the typing delay of the search field: a newer keystroke (or an artist view) cancels the delay already scheduled.
    pub(crate) search_gen: Rc<Generation>,
    /// “Artist view” guard: a search with the same name as the displayed artist is ignored.
    pub(crate) artist_guard: Rc<RefCell<String>>,
}

/// Lock and banner of the downloads (`Ui::download`): see `downloads/`.
#[derive(Clone)]
pub(crate) struct DownloadState {
    /// True while a download is running (only one at a time).
    pub(crate) downloading: Rc<Cell<bool>>,
    /// Progress banner of the batch download (visible = batch in progress) and cancellation request.
    pub(crate) batch_banner: adw::Banner,
    pub(crate) batch_stop: Arc<AtomicBool>,
}

/// Everything the wiring functions and event handlers share, grouped by page: `queue` (Player tab),
/// `pages` (the other tabs and their stack), `playback`, `explorer` and `download` (states), `bar` and `menu` (bottom bar, header).
/// A group field is taken with a nested pattern, which keeps the short name:
/// `let Ui { queue: QueueView { list, .. }, ev_tx, .. } = ui.clone();`.
/// Cloning a `Ui` copies nothing: they are only counted references to the same widgets.
#[derive(Clone)]
pub(crate) struct Ui {
    /// Header menu (account, download folder, shortcuts, about): see `HeaderMenu`.
    pub(crate) menu: Rc<HeaderMenu>,
    /// “Player” tab: album header, queue list and content: see `QueueView`.
    pub(crate) queue: QueueView,
    /// The other tabs and the stack: see `PageViews`.
    pub(crate) pages: PageViews,
    pub(crate) playback: PlaybackState,
    pub(crate) explorer: ExplorerState,
    pub(crate) download: DownloadState,
    /// Thin animated bar at the top of the content while an album or playlist loads (see `Ui::set_loading`).
    pub(crate) loading_bar: gtk::ProgressBar,
    pub(crate) toasts: adw::ToastOverlay,
    pub(crate) covers: Rc<CoverCache>,
    pub(crate) state: Rc<State>,
    /// Bottom bar: current track, progress, playback controls and volume: see `PlayerBar`.
    pub(crate) bar: Rc<PlayerBar>,
    pub(crate) window: adw::ApplicationWindow,
    /// True as long as the person has not changed tab: the first result of the session check then chooses
    /// the starting tab (Collection if logged in, Explorer otherwise). See `pick_start_tab` and `wire_start_tab`.
    pub(crate) start_tab_pending: Rc<Cell<bool>>,
    pub(crate) offline_prefetched: Rc<Cell<bool>>,
    pub(crate) tx: Sender<Cmd>,
    pub(crate) ev_tx: async_channel::Sender<Event>,
}

/// “Log in” function passed to the Playlists page: its button is visible as long as no account is connected, the local playlists
/// remaining displayed. Collection, Wishlist and Feed have none: their tabs are hidden when logged out (`set_account_tabs`).
fn login_requester(ev_tx: &async_channel::Sender<Event>) -> impl Fn() + 'static {
    let ev_tx = ev_tx.clone();
    move || {
        let _ = ev_tx.try_send(Event::ShowLogin);
    }
}

/// Thin loading bar (indeterminate, `osd` style: 3 px), overlaid on the top of the content so as not to shift anything.
/// Hidden at the start; the animation only runs while it is displayed (a frame callback is only called for a visible widget).
fn build_loading_bar() -> gtk::ProgressBar {
    let bar = gtk::ProgressBar::builder()
        .valign(gtk::Align::Start)
        .halign(gtk::Align::Fill)
        .visible(false)
        .can_target(false)
        .pulse_step(0.02)
        .build();
    bar.add_css_class("osd");
    bar.add_tick_callback(|bar, _| {
        bar.pulse();
        glib::ControlFlow::Continue
    });
    bar
}

/// The tabs (besides “Player”), the stack that contains them and its switcher.
struct Pages {
    views: PageViews,
    switcher_box: gtk::Box,
    /// Switcher labels: hidden by the window's breakpoint (see `build_window`).
    tab_labels: Vec<gtk::Label>,
}

/// Tabs: Player | Explorer | Feed | Collection | Wishlist | Playlists | Downloads (their pages, the stack and the centered switcher).
fn build_pages(
    player_page: &gtk::ScrolledWindow,
    search: gtk::SearchEntry,
    ev_tx: &async_channel::Sender<Event>,
    covers: &Rc<CoverCache>,
    cfg: &bandoxyde::config::Config,
) -> Pages {
    // Artist locations and tags, shared by Collection, Wishlist and Feed; the disk cache arrives with `Event::CachesLoaded`.
    let locs = LocFilter::empty();
    let col_view = build_list_page(ListKind::Collection, covers.clone(), locs.clone(), cfg);
    let wish_view = build_list_page(ListKind::Wishlist, covers.clone(), locs.clone(), cfg);
    let pl_view = build_playlist_page(covers.clone(), login_requester(ev_tx), cfg);
    let offline_view = build_offline_page(ev_tx, covers, cfg);
    let explorer_view = build_explorer_page(covers.clone(), search);
    let feed_view = build_feed_page(covers.clone(), locs.clone());
    let view_stack = adw::ViewStack::new();
    view_stack.add_titled_with_icon(player_page, Some(TAB_PLAYER), "Player", "media-playback-start-symbolic");
    view_stack.add_titled_with_icon(&explorer_view.page, Some(TAB_EXPLORER), "Explorer", "system-search-symbolic");
    view_stack.add_titled_with_icon(&feed_view.root, Some(TAB_FEED), "Feed", feed_tab_icon());
    view_stack.add_titled_with_icon(&col_view.root, Some(TAB_COLLECTION), "Collection", collection_tab_icon());
    view_stack.add_titled_with_icon(&wish_view.root, Some(TAB_WISHLIST), "Wishlist", wish_icon(true));
    view_stack.add_titled_with_icon(&pl_view.root, Some(TAB_PLAYLISTS), "Playlists", playlists_tab_icon());
    view_stack.add_titled_with_icon(&offline_view.page, Some(TAB_OFFLINE), "Downloads", "folder-download-symbolic");
    // Feed, Collection and Wishlist require an account: hidden until the session is validated (see `set_account_tabs`).
    for child in [&feed_view.root, &col_view.root, &wish_view.root] {
        view_stack.page(child).set_visible(false);
    }
    let TabSwitcher { root: switcher, labels: tab_labels } = build_tab_switcher(&view_stack);
    let switcher_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    switcher_box.set_halign(gtk::Align::Center);
    switcher_box.set_margin_bottom(6);
    switcher_box.append(&switcher);
    let views = PageViews { col_view, wish_view, pl_view, offline_view, explorer_view, feed_view, view_stack };
    Pages { views, switcher_box, tab_labels }
}

/// Minimum window width. With a breakpoint, libadwaita ignores the content's minimum: without `width-request`, the window
/// could be shrunk to almost nothing (and it warns). Measured value: the header (search field + window buttons) and the
/// playback bar need about 490 px; to revisit if either is widened.
const MIN_WINDOW_WIDTH: i32 = 500;
/// Minimum window height (measured: header, tab switcher, a page and the playback bar need about 350 px).
const MIN_WINDOW_HEIGHT: i32 = 360;

/// Window: header, tab switcher, batch download banner (returned, because driven later), content and playback bar.
/// Under `ICONS_ONLY_BELOW`, the tab labels (`tab_labels`) are hidden: only the icons remain. The minimum size
/// (`MIN_WINDOW_WIDTH` × `MIN_WINDOW_HEIGHT`) is declared here, because the breakpoint prevents libadwaita from deducing it from the content.
fn build_window(
    app: &adw::Application,
    header: &adw::HeaderBar,
    switcher_box: &gtk::Box,
    tab_labels: &[gtk::Label],
    content: &adw::ToastOverlay,
    player_bar: &gtk::Box,
) -> (adw::ApplicationWindow, adw::Banner) {
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(header);
    toolbar.add_top_bar(switcher_box);
    let batch_banner = adw::Banner::builder().revealed(false).use_markup(false).button_label("Cancel").build();
    toolbar.add_top_bar(&batch_banner);
    toolbar.set_content(Some(content));
    toolbar.add_bottom_bar(player_bar);
    toolbar.set_bottom_bar_style(adw::ToolbarStyle::Raised);
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(APP_NAME)
        .default_width(820)
        .default_height(700)
        .width_request(MIN_WINDOW_WIDTH)
        .height_request(MIN_WINDOW_HEIGHT)
        .content(&toolbar)
        .build();
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        ICONS_ONLY_BELOW,
        adw::LengthUnit::Sp,
    ));
    let hide_labels: Vec<(&gtk::Label, &str, bool)> = tab_labels.iter().map(|l| (l, "visible", false)).collect();
    narrow.add_setters(&hide_labels);
    window.add_breakpoint(narrow);
    (window, batch_banner)
}

impl Ui {
    /// Loading of an album or playlist in progress (`true`, from the request to the arrival of the tracks or of the error): thin
    /// animated bar at the top of the content and “busy” cursor. Single entry point for all the paths (clicked row, playlist, artist…).
    pub(crate) fn set_loading(&self, loading: bool) {
        self.loading_bar.set_visible(loading);
        self.window.set_cursor_from_name(loading.then_some("progress"));
    }

    /// Builds the window and all its widgets (no wiring: see `wiring`). The widgets come from the `build_*` above;
    /// the shared states are initialized in place in the literal: do not add logic here, add a function.
    /// `cfg`: the configuration read once at startup (`main`), passed to the pages that depend on it.
    pub(crate) fn build(
        app: &adw::Application,
        cmd_tx: &Sender<Cmd>,
        ev_tx: &async_channel::Sender<Event>,
        covers: Rc<CoverCache>,
        cfg: &bandoxyde::config::Config,
    ) -> Ui {
        // Parameters received by reference: we own them before the closure (`glib::clone!` would clone the reference, see `CLAUDE.md`).
        let (cmd_tx, ev_tx) = (cmd_tx.clone(), ev_tx.clone());
        let HeaderParts { bar: header, search, menu } = build_header();
        let QueuePage { page: player_page, view: queue } = build_queue_page();
        let Pages { views: pages, switcher_box, tab_labels } = build_pages(&player_page, search, &ev_tx, &covers, cfg);
        let toasts = adw::ToastOverlay::new();
        let loading_bar = build_loading_bar();
        let content = gtk::Overlay::new();
        content.set_child(Some(&pages.view_stack));
        content.add_overlay(&loading_bar);
        toasts.set_child(Some(&content));
        let PlayerBarParts { root: player_root, bar } = build_player_bar(&pages.view_stack);
        let (window, batch_banner) = build_window(app, &header, &switcher_box, &tab_labels, &toasts, &player_root);
        Ui {
            menu: Rc::new(menu),
            queue,
            pages,
            playback: PlaybackState {
                cur_pos: Rc::new(Cell::new(0.0)),
                playing: Rc::new(Cell::new(false)),
                seeking: Rc::new(Cell::new(false)),
                album_art: Rc::new(RefCell::new(None)),
                header_url: Rc::new(RefCell::new(String::new())),
                current_page_url: Rc::new(RefCell::new(String::new())),
            },
            explorer: ExplorerState {
                discover_next_page: Rc::new(Cell::new(0)),
                search_gen: Rc::new(Generation::default()),
                artist_guard: Rc::new(RefCell::new(String::new())),
            },
            download: DownloadState { downloading: Rc::new(Cell::new(false)), batch_banner, batch_stop: Arc::new(AtomicBool::new(false)) },
            loading_bar,
            toasts,
            covers,
            state: Rc::new(State::default()),
            bar: Rc::new(bar),
            window,
            start_tab_pending: Rc::new(Cell::new(true)),
            // Offline pre-download already launched this session?
            offline_prefetched: Rc::new(Cell::new(false)),
            tx: cmd_tx,
            ev_tx,
        }
    }
}
