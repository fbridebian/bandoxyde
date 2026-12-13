//! Playlists tab, list rows: row widgets, factory, and GIO actions of their buttons (`playlists` group).

use super::{PlNode, PlaylistDownloader, TrackLoader};
use crate::prelude::*;

/// Action group of the row buttons: `download` (account playlist, parameter: its address), `local-*` (local playlist,
/// parameter: its name) and `entry-*` (entry of a local playlist, parameter: (playlist name, entry address)).
pub(super) fn build_row_actions(download_playlist: &PlaylistDownloader, local_hook: &LocalActionHook) -> gtk::gio::SimpleActionGroup {
    let group = gtk::gio::SimpleActionGroup::new();
    let download = gtk::gio::SimpleAction::new("download", Some(glib::VariantTy::STRING));
    download.connect_activate(glib::clone!(
        #[strong]
        download_playlist,
        move |_, param| {
            let Some(url) = param.and_then(|p| p.get::<String>()) else { return };
            let hook = download_playlist.hook();
            if let Some(hook) = hook {
                hook(url);
            }
        }
    ));
    group.add_action(&download);
    add_local_action(&group, "local-download", local_hook, LocalAction::Download);
    add_local_action(&group, "local-rename", local_hook, LocalAction::Rename);
    add_local_action(&group, "local-delete", local_hook, LocalAction::Delete);
    add_local_action(&group, "local-up", local_hook, |name: String| LocalAction::MovePlaylist(name, offline_playlists::MoveDir::Up));
    add_local_action(&group, "local-down", local_hook, |name: String| LocalAction::MovePlaylist(name, offline_playlists::MoveDir::Down));
    add_local_action(&group, "entry-up", local_hook, |(playlist, url): (String, String)| LocalAction::MoveEntry {
        playlist,
        url,
        dir: offline_playlists::MoveDir::Up,
    });
    add_local_action(&group, "entry-down", local_hook, |(playlist, url): (String, String)| LocalAction::MoveEntry {
        playlist,
        url,
        dir: offline_playlists::MoveDir::Down,
    });
    add_local_action(&group, "entry-remove", local_hook, |(playlist, url): (String, String)| LocalAction::RemoveEntry { playlist, url });
    group
}

/// Adds to `group` the action `name`, with a parameter of type `T`: activating it calls the executor `hook` with `make(parameter)`.
fn add_local_action<T: glib::variant::StaticVariantType + glib::variant::FromVariant + 'static>(
    group: &gtk::gio::SimpleActionGroup,
    name: &str,
    hook: &LocalActionHook,
    make: impl Fn(T) -> LocalAction + 'static,
) {
    let action = gtk::gio::SimpleAction::new(name, Some(&*T::static_variant_type()));
    action.connect_activate(glib::clone!(
        #[strong]
        hook,
        move |_, param| {
            let Some(value) = param.and_then(|p| p.get::<T>()) else { return };
            let exec = hook.hook();
            if let Some(exec) = exec {
                exec(make(value));
            }
        }
    ));
    group.add_action(&action);
}

/// What a row button does: (action of the `playlists` group, parameter, tooltip). `None`: button hidden.
type RowButton<'a> = Option<(&'a str, glib::Variant, &'a str)>;

/// Widgets of a tree row (created by `build_row_widget`, found again on each binding by `from_expander`).
struct RowParts {
    img: gtk::Image,
    title: gtk::Label,
    sub: gtk::Label,
    play: gtk::Image,
    /// Download the playlist's albums (playlist rows only).
    dl: gtk::Button,
    /// Delete the local playlist, or remove an entry.
    trash: gtk::Button,
    /// Rename the local playlist.
    edit: gtk::Button,
    /// Move the local playlist, or an entry, up.
    up: gtk::Button,
    /// Move the local playlist, or an entry, down.
    down: gtk::Button,
}

impl RowParts {
    /// Finds the widgets of a row built by `build_row_widget` (`None` if the structure does not match).
    fn from_expander(expander: &gtk::TreeExpander) -> Option<RowParts> {
        let row = expander.child().and_downcast::<gtk::Box>()?;
        let img = row.first_child().and_downcast::<gtk::Image>()?;
        let txt = img.next_sibling().and_downcast::<gtk::Box>()?;
        let play = txt.next_sibling().and_downcast::<gtk::Image>()?;
        let dl = play.next_sibling().and_downcast::<gtk::Button>()?;
        let trash = dl.next_sibling().and_downcast::<gtk::Button>()?;
        let edit = trash.next_sibling().and_downcast::<gtk::Button>()?;
        let up = edit.next_sibling().and_downcast::<gtk::Button>()?;
        let down = up.next_sibling().and_downcast::<gtk::Button>()?;
        let title = txt.first_child().and_downcast::<gtk::Label>()?;
        let sub = title.next_sibling().and_downcast::<gtk::Label>()?;
        Some(RowParts { img, title, sub, play, dl, trash, edit, up, down })
    }

    /// Sets the row's five buttons: each receives its action, its parameter and its tooltip, or is hidden.
    fn set_buttons(&self, dl: RowButton<'_>, trash: RowButton<'_>, edit: RowButton<'_>, up: RowButton<'_>, down: RowButton<'_>) {
        for (button, spec) in [(&self.dl, dl), (&self.trash, trash), (&self.edit, edit), (&self.up, up), (&self.down, down)] {
            match spec {
                Some((action, target, tooltip)) => {
                    button.set_action_name(Some(&format!("playlists.{action}")));
                    button.set_action_target_value(Some(&target));
                    button.set_tooltip_text(Some(tooltip));
                    button.set_visible(true);
                }
                None => button.set_visible(false),
            }
        }
    }

    /// Displays `node` in the row. Returns the address of the playlist to read if it is the “Loading…” placeholder row.
    fn show(&self, node: &PlNode, covers: &CoverCache) -> Option<String> {
        let RowParts { img, title, sub, play, .. } = self;
        match node {
            PlNode::Playlist(p) => {
                let vis = if p.is_private { "private" } else { "public" };
                title.set_label(&p.title);
                sub.set_label(&format!("{} track(s) · {}", p.num_tracks, vis));
                img.set_pixel_size(48);
                play.set_visible(true);
                self.set_buttons(Some(("download", p.url.to_variant(), "Download this playlist's albums (mp3)")), None, None, None, None);
                covers.show(img, p.art_url.as_deref());
                None
            }
            PlNode::Local(l) => {
                title.set_label(&l.name);
                sub.set_label(&format!("{} item(s) · local", l.entries.len()));
                img.set_pixel_size(48);
                play.set_visible(true);
                let name = l.name.to_variant();
                self.set_buttons(
                    Some(("local-download", name.clone(), "Download this playlist's albums (mp3)")),
                    Some(("local-delete", name.clone(), "Delete this playlist")),
                    Some(("local-rename", name.clone(), "Rename this playlist")),
                    Some(("local-up", name.clone(), "Move this playlist up")),
                    Some(("local-down", name, "Move this playlist down")),
                );
                covers.show(img, l.entries.iter().find_map(|e| e.art_url.as_deref()));
                None
            }
            PlNode::Track(t) => {
                title.set_label(&t.title);
                let duration = fmt_duration(t.duration_secs);
                sub.set_label(&if t.artist.is_empty() { duration } else { format!("{} · {duration}", t.artist) });
                img.set_pixel_size(40);
                play.set_visible(true);
                self.set_buttons(None, None, None, None, None);
                covers.show(img, t.art_url.as_deref());
                None
            }
            PlNode::LocalEntry { playlist, entry } => {
                title.set_label(&entry.title);
                sub.set_label(&format!("{} · {}", entry.artist, entry.kind.label()));
                img.set_pixel_size(40);
                play.set_visible(true);
                let target = (playlist.clone(), entry.url.clone()).to_variant();
                self.set_buttons(
                    None,
                    Some(("entry-remove", target.clone(), "Remove from the playlist")),
                    None,
                    Some(("entry-up", target.clone(), "Move this entry up")),
                    Some(("entry-down", target, "Move this entry down")),
                );
                covers.show(img, entry.art_url.as_deref());
                None
            }
            PlNode::Loading(url) => {
                title.set_label("Loading tracks…");
                sub.set_label("");
                img.set_pixel_size(40);
                play.set_visible(false);
                self.set_buttons(None, None, None, None, None);
                covers.show(img, None);
                Some(url.clone())
            }
            PlNode::Failed { msg, .. } => {
                title.set_label(&format!("Error: {msg}"));
                sub.set_label("Click to retry.");
                img.set_pixel_size(40);
                play.set_visible(false);
                self.set_buttons(None, None, None, None, None);
                covers.show(img, None);
                None
            }
        }
    }
}

/// Empty widget of a row: cover, title + subtitle, play icon, ⤓ 🗑 ✏ ↑ ↓ buttons, in a `TreeExpander`.
fn build_row_widget() -> gtk::TreeExpander {
    let (img, txt) = row_text();
    let play = gtk::Image::from_icon_name("media-playback-start-symbolic");
    play.add_css_class("dim-label");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(6);
    row.set_margin_bottom(6);
    row.set_margin_start(4);
    row.set_margin_end(12);
    row.append(&img);
    row.append(&txt);
    row.append(&play);
    // Same order as `RowParts::from_expander`.
    // The action, parameter and tooltip are set on each binding (`RowParts::set_buttons`); the tooltips here are the starting values.
    for (icon, tip) in [
        ("folder-download-symbolic", "Download"),
        ("user-trash-symbolic", "Delete"),
        ("document-edit-symbolic", "Rename"),
        ("go-up-symbolic", "Move up"),
        ("go-down-symbolic", "Move down"),
    ] {
        let button = flat_icon_button(icon, tip);
        button.set_valign(gtk::Align::Center);
        row.append(&button);
    }
    let expander = gtk::TreeExpander::new();
    expander.set_child(Some(&row));
    expander
}

/// Row factory of the tree (playlists, tracks, entries, “Loading…”, errors: see `PlNode`).
pub(super) fn build_node_factory(covers: Rc<CoverCache>, load_tracks: TrackLoader) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let expander = build_row_widget();
        check_row_layout(RowParts::from_expander(&expander).is_some(), "Playlists row");
        item.set_child(Some(&expander));
    });
    factory.connect_bind(glib::clone!(
        #[strong]
        covers,
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(tree_row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
            let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
            expander.set_list_row(Some(&tree_row));
            let Some(obj) = tree_row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(parts) = RowParts::from_expander(&expander) else { return };
            let to_load = parts.show(&obj.borrow::<PlNode>(), &covers);
            // “Loading…” only exists under an expanded account playlist: showing it triggers the track reads.
            if let Some(url) = to_load {
                let load = load_tracks.hook();
                if let Some(load) = load {
                    load(url);
                }
            }
        }
    ));
    factory.connect_unbind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
        expander.set_list_row(None);
        if let Some(parts) = RowParts::from_expander(&expander) {
            covers.show(&parts.img, None);
        }
    });
    factory
}
