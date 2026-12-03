//! Onglet Playlists, lignes de la liste : widgets d'une ligne, fabrique, et actions GIO de leurs boutons (groupe `playlists`).

use super::{PlNode, PlaylistDownloader, TrackLoader};
use crate::prelude::*;

/// Groupe d'actions des boutons des lignes : `download` (playlist du compte, paramètre : son adresse), `local-*` (playlist locale,
/// paramètre : son nom) et `entry-*` (entrée d'une playlist locale, paramètre : (nom de la playlist, adresse de l'entrée)).
pub(super) fn build_row_actions(download_playlist: &PlaylistDownloader, local_hook: &LocalActionHook) -> gtk::gio::SimpleActionGroup {
    let group = gtk::gio::SimpleActionGroup::new();
    let download = gtk::gio::SimpleAction::new("download", Some(glib::VariantTy::STRING));
    download.connect_activate(glib::clone!(
        #[strong]
        download_playlist,
        move |_, param| {
            let Some(url) = param.and_then(|p| p.get::<String>()) else { return };
            let hook = download_playlist.borrow().clone();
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

/// Ajoute à `group` l'action `name`, de paramètre de type `T` : l'activer appelle l'exécuteur `hook` avec `make(paramètre)`.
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
            let exec = hook.borrow().clone();
            if let Some(exec) = exec {
                exec(make(value));
            }
        }
    ));
    group.add_action(&action);
}

/// Ce que fait un bouton d'une ligne : (action du groupe `playlists`, paramètre, info-bulle). `None` : bouton masqué.
type RowButton<'a> = Option<(&'a str, glib::Variant, &'a str)>;

/// Widgets d'une ligne de l'arbre (créés par `build_row_widget`, retrouvés à chaque liaison par `from_expander`).
struct RowParts {
    img: gtk::Image,
    title: gtk::Label,
    sub: gtk::Label,
    play: gtk::Image,
    /// Télécharger les albums de la playlist (lignes de playlist seulement).
    dl: gtk::Button,
    /// Supprimer la playlist locale, ou retirer une entrée.
    trash: gtk::Button,
    /// Renommer la playlist locale.
    edit: gtk::Button,
    /// Monter la playlist locale, ou une entrée.
    up: gtk::Button,
    /// Descendre la playlist locale, ou une entrée.
    down: gtk::Button,
}

impl RowParts {
    /// Retrouve les widgets d'une ligne construite par `build_row_widget` (`None` si la structure ne correspond pas).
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

    /// Règle les cinq boutons de la ligne : chacun reçoit son action, son paramètre et son info-bulle, ou est masqué.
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

    /// Affiche `node` dans la ligne. Renvoie l'adresse de la playlist à lire si c'est la ligne provisoire « Chargement… ».
    fn show(&self, node: &PlNode, covers: &CoverCache) -> Option<String> {
        let RowParts { img, title, sub, play, .. } = self;
        match node {
            PlNode::Playlist(p) => {
                let vis = if p.is_private { "privée" } else { "publique" };
                title.set_label(&p.title);
                sub.set_label(&format!("{} piste(s) · {}", p.num_tracks, vis));
                img.set_pixel_size(48);
                play.set_visible(true);
                self.set_buttons(
                    Some(("download", p.url.to_variant(), "Télécharger les albums de cette playlist (mp3)")),
                    None,
                    None,
                    None,
                    None,
                );
                covers.show(img, p.art_url.as_deref());
                None
            }
            PlNode::Local(l) => {
                title.set_label(&l.name);
                sub.set_label(&format!("{} entrée(s) · locale", l.entries.len()));
                img.set_pixel_size(48);
                play.set_visible(true);
                let name = l.name.to_variant();
                self.set_buttons(
                    Some(("local-download", name.clone(), "Télécharger les albums de cette playlist (mp3)")),
                    Some(("local-delete", name.clone(), "Supprimer cette playlist")),
                    Some(("local-rename", name.clone(), "Renommer cette playlist")),
                    Some(("local-up", name.clone(), "Monter cette playlist")),
                    Some(("local-down", name, "Descendre cette playlist")),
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
                    Some(("entry-remove", target.clone(), "Retirer de la playlist")),
                    None,
                    Some(("entry-up", target.clone(), "Monter cette entrée")),
                    Some(("entry-down", target, "Descendre cette entrée")),
                );
                covers.show(img, entry.art_url.as_deref());
                None
            }
            PlNode::Loading(url) => {
                title.set_label("Chargement des pistes…");
                sub.set_label("");
                img.set_pixel_size(40);
                play.set_visible(false);
                self.set_buttons(None, None, None, None, None);
                covers.show(img, None);
                Some(url.clone())
            }
            PlNode::Failed { msg, .. } => {
                title.set_label(&format!("Erreur : {msg}"));
                sub.set_label("Clique pour réessayer.");
                img.set_pixel_size(40);
                play.set_visible(false);
                self.set_buttons(None, None, None, None, None);
                covers.show(img, None);
                None
            }
        }
    }
}

/// Bouton plat à icône d'une ligne (l'action, le paramètre et l'info-bulle sont posés à chaque liaison : `RowParts::set_buttons`).
fn row_button(icon: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.set_valign(gtk::Align::Center);
    b
}

/// Widget vide d'une ligne : pochette, titre + sous-titre, icône de lecture, boutons ⤓ 🗑 ✏ ↑ ↓, dans un `TreeExpander`.
fn build_row_widget() -> gtk::TreeExpander {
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
    row.set_margin_start(4);
    row.set_margin_end(12);
    row.append(&img);
    row.append(&txt);
    row.append(&play);
    // Même ordre que `RowParts::from_expander`.
    for icon in ["folder-download-symbolic", "user-trash-symbolic", "document-edit-symbolic", "go-up-symbolic", "go-down-symbolic"] {
        row.append(&row_button(icon));
    }
    let expander = gtk::TreeExpander::new();
    expander.set_child(Some(&row));
    expander
}

/// Fabrique des lignes de l'arbre (playlists, pistes, entrées, « Chargement… », erreurs : voir `PlNode`).
pub(super) fn build_node_factory(covers: Rc<CoverCache>, load_tracks: TrackLoader) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        item.set_child(Some(&build_row_widget()));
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
            // « Chargement… » n'existe que sous une playlist du compte dépliée : son affichage déclenche la lecture des pistes.
            if let Some(url) = to_load {
                let load = load_tracks.borrow().clone();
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
