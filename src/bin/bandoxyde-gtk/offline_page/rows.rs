//! Onglet Téléchargés, lignes de la liste : groupe dépliable d'un artiste, ligne d'un album, bouton ⋮ et clic droit.

use super::{album_subtitle, artist_subtitle, counted, AlbumGroup, AlbumRow};
use crate::prelude::*;

/// Bouton ⋮ d'une ligne : ouvre le menu de `target` sous le bouton (voir `make_offline_menu`).
fn more_button(menu: &OfflineMenu, target: OfflineTarget) -> gtk::Button {
    let menu = menu.clone();
    let btn = gtk::Button::from_icon_name("view-more-symbolic");
    btn.add_css_class("flat");
    btn.set_valign(gtk::Align::Center);
    btn.set_tooltip_text(Some("Actions (ou clic droit sur la ligne)"));
    btn.connect_clicked(move |b| {
        let open = menu.borrow().clone();
        if let Some(open) = open {
            open(b.upcast_ref::<gtk::Widget>(), None, b, target.clone());
        }
    });
    btn
}

/// Clic droit sur `row` : même menu que le bouton `more`, ouvert au point cliqué. `skip` : lignes filles de `row` dont le clic ne
/// la concerne pas (les albums d'un artiste, dans sa ligne dépliable).
fn add_right_click(row: &impl IsA<gtk::Widget>, menu: OfflineMenu, more: gtk::Button, target: OfflineTarget, skip: Vec<gtk::Widget>) {
    let right_click = gtk::GestureClick::builder().button(3).build();
    right_click.connect_pressed(glib::clone!(
        #[strong]
        more,
        move |g, _, x, y| {
            let Some(widget) = g.widget() else { return };
            if let Some(hit) = widget.pick(x, y, gtk::PickFlags::DEFAULT) {
                if skip.iter().any(|s| hit == *s || hit.is_ancestor(s)) {
                    return;
                }
            }
            let open = menu.borrow().clone();
            if let Some(open) = open {
                g.set_state(gtk::EventSequenceState::Claimed);
                open(&widget, Some((x as i32, y as i32)), &more, target.clone());
            }
        }
    ));
    row.add_controller(right_click);
}

/// Ligne dépliable d'un artiste avec ses albums téléchargés (`items` : albums consécutifs du même artiste). Elle est dépliée si
/// l'artiste (nom plié) figure dans `open`. Suffixes : ▶ (lire tous ses albums) et ⋮ (menu).
pub(super) fn build_artist_group(
    items: &[offline::OfflineAlbum],
    open: &HashSet<String>,
    ev_tx: &async_channel::Sender<Event>,
    covers: &Rc<CoverCache>,
    menu: &OfflineMenu,
) -> AlbumGroup {
    let artist_name = items[0].artist.clone();
    let row = adw::ExpanderRow::builder().title(glib::markup_escape_text(&artist_name)).subtitle(artist_subtitle(items)).build();
    let artist_img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    artist_img.set_pixel_size(48);
    covers.show(&artist_img, items.iter().find_map(|a| a.cover_url.as_deref()));
    row.add_prefix(&artist_img);
    let play_all = gtk::Button::from_icon_name("media-playback-start-symbolic");
    play_all.add_css_class("flat");
    play_all.set_valign(gtk::Align::Center);
    play_all.set_tooltip_text(Some("Lire tous les albums téléchargés de cet artiste"));
    let dirs: Vec<_> = items.iter().map(|a| a.dir.clone()).collect();
    play_all.connect_clicked(glib::clone!(
        #[strong]
        ev_tx,
        #[strong]
        artist_name,
        move |_| play_dirs(&ev_tx, artist_name.clone(), dirs.clone())
    ));
    row.add_suffix(&play_all);
    let target = OfflineTarget::Artist { name: artist_name.clone(), albums: items.to_vec() };
    let more = more_button(menu, target.clone());
    row.add_suffix(&more);

    let mut rows = vec![];
    let mut pending: Vec<(gtk::Image, String)> = vec![];
    for a in items {
        let arow = build_album_row(a, ev_tx, menu, &mut pending);
        row.add_row(&arow);
        rows.push(AlbumRow { row: arow, hay: library::fold(&format!("{} {}", a.title, a.artist)), tracks: a.tracks, bytes: a.bytes });
    }
    // Le clic droit sur un album ouvre le menu de l'album, pas celui de l'artiste.
    let album_rows = rows.iter().map(|r| r.row.clone().upcast::<gtk::Widget>()).collect();
    add_right_click(&row, menu.clone(), more, target, album_rows);
    // Pochettes des albums : chargées au premier dépliage seulement.
    let pending = RefCell::new(pending);
    row.connect_expanded_notify(glib::clone!(
        #[strong]
        covers,
        move |r| {
            if r.is_expanded() {
                for (img, url) in pending.take() {
                    covers.show(&img, Some(&url));
                }
            }
        }
    ));
    let folded_artist = library::fold(&artist_name);
    row.set_expanded(open.contains(&folded_artist));
    AlbumGroup { row, artist: folded_artist, albums: rows }
}

/// Pastille « Incomplet » d'un album téléchargé en partie.
fn partial_badge(a: &offline::OfflineAlbum) -> gtk::Label {
    let badge = gtk::Label::new(Some("Incomplet"));
    badge.add_css_class("caption");
    badge.add_css_class("partial-badge");
    badge.set_valign(gtk::Align::Center);
    badge.set_tooltip_text(Some(&format!(
        "Téléchargé en partie : {} sur {}. « Retélécharger » dans le menu ⋮ de l'album récupère les pistes manquantes.",
        counted(a.tracks, "piste", "pistes"),
        a.expected
    )));
    badge
}

/// Ligne d'un album téléchargé : un clic le lit ; ▶ (indicateur) et ⋮ (menu), précédés de la pastille « Incomplet » s'il manque
/// des pistes. Sa pochette est ajoutée à `pending` : elle n'est chargée qu'au dépliage de l'artiste.
fn build_album_row(
    a: &offline::OfflineAlbum,
    ev_tx: &async_channel::Sender<Event>,
    menu: &OfflineMenu,
    pending: &mut Vec<(gtk::Image, String)>,
) -> adw::ActionRow {
    let arow = adw::ActionRow::builder().title(glib::markup_escape_text(&a.title)).subtitle(album_subtitle(a)).activatable(true).build();
    arow.set_tooltip_text(Some(&a.dir.display().to_string()));
    let img = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    img.set_pixel_size(40);
    if let Some(u) = &a.cover_url {
        pending.push((img.clone(), u.clone()));
    }
    arow.add_prefix(&img);
    if a.is_partial() {
        arow.add_suffix(&partial_badge(a));
    }
    arow.add_suffix(&gtk::Image::from_icon_name("media-playback-start-symbolic"));
    let target = OfflineTarget::Album(a.clone());
    let more = more_button(menu, target.clone());
    arow.add_suffix(&more);
    add_right_click(&arow, menu.clone(), more, target, vec![]);
    let (name, dir) = (a.title.clone(), a.dir.clone());
    arow.connect_activated(glib::clone!(
        #[strong]
        ev_tx,
        move |_| play_dirs(&ev_tx, name.clone(), vec![dir.clone()])
    ));
    arow
}
