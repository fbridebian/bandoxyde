//! Lignes de la liste : cible du menu contextuel et fabrique des widgets (niveau 0 = artiste, niveau 1 = élément).

use crate::prelude::*;

/// Cible du menu contextuel pour la ligne `item` : un album (ou morceau), ou tous les éléments d'un artiste.
/// `None` si la ligne n'a pas d'adresse Bandcamp exploitable.
fn target_of(item: &gtk::ListItem) -> Option<RowTarget> {
    let tree_row = item.item().and_downcast::<gtk::TreeListRow>()?;
    let obj = tree_row.item().and_downcast::<glib::BoxedAnyObject>()?;
    let node = obj.borrow::<Node>();
    let web = |u: &Option<String>| u.clone().filter(|u| u.starts_with("https://"));
    match &*node {
        Node::Group(g) => {
            let urls: Vec<String> = g.items.iter().filter_map(|i| web(&i.url)).collect();
            (!urls.is_empty()).then(|| RowTarget::Artist { name: g.artist.clone(), urls })
        }
        Node::Item(it) => web(&it.url).map(|url| RowTarget::Album { url, title: it.title.clone() }),
    }
}

/// Fabrique des lignes : [flèche] pochette | titre + sous-titre | icône lecture. Niveau 0 = artiste (pochette de son dernier
/// élément, nombre d'éléments), niveau 1 = élément (titre, type) ; un clic sur un élément le charge.
pub(super) fn build_row_factory(covers: &Rc<CoverCache>, play_artist: &PlayArtist, row_menu: &RowMenu) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup({
        let (play_artist, row_menu) = (play_artist.clone(), row_menu.clone());
        move |_, item| {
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
            // ▶ des lignes d'artiste : lit tous ses albums. La ligne est relue au clic (la ligne GTK est recyclée).
            let play_btn = gtk::Button::from_icon_name("media-playback-start-symbolic");
            play_btn.add_css_class("flat");
            play_btn.set_valign(gtk::Align::Center);
            play_btn.set_tooltip_text(Some("Lire tous les albums de cet artiste"));
            play_btn.connect_clicked({
                let (weak, play_artist) = (item.downgrade(), play_artist.clone());
                move |_| {
                    let Some(item) = weak.upgrade() else { return };
                    let Some(tree_row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
                    let Some(obj) = tree_row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
                    let (name, urls) = match &*obj.borrow::<Node>() {
                        Node::Group(g) => (g.artist.clone(), g.items.iter().filter_map(|i| i.url.clone()).collect::<Vec<_>>()),
                        Node::Item(_) => return,
                    };
                    let action = play_artist.borrow().clone();
                    if let (Some(f), false) = (action, urls.is_empty()) {
                        f(name, urls);
                    }
                }
            });
            // ⋮ : menu contextuel (lire, ajouter à la file, playlist locale, télécharger, ouvrir sur Bandcamp).
            let more_btn = gtk::Button::from_icon_name("view-more-symbolic");
            more_btn.add_css_class("flat");
            more_btn.set_valign(gtk::Align::Center);
            more_btn.set_tooltip_text(Some("Actions (ou clic droit sur la ligne)"));
            more_btn.connect_clicked({
                let (weak, row_menu) = (item.downgrade(), row_menu.clone());
                move |b| {
                    let Some(item) = weak.upgrade() else { return };
                    let Some(target) = target_of(&item) else { return };
                    let menu = row_menu.borrow().clone();
                    if let Some(f) = menu {
                        f(b.upcast_ref::<gtk::Widget>(), None, b, target);
                    }
                }
            });
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.set_margin_top(6);
            row.set_margin_bottom(6);
            row.set_margin_start(4);
            row.set_margin_end(4);
            row.append(&img);
            row.append(&txt);
            row.append(&play);
            row.append(&play_btn);
            row.append(&more_btn);
            let expander = gtk::TreeExpander::new();
            expander.set_child(Some(&row));
            // Clic droit n'importe où sur la ligne : même menu, ouvert au point cliqué.
            let right_click = gtk::GestureClick::builder().button(3).build();
            right_click.connect_pressed({
                let (weak, row_menu, more_btn) = (item.downgrade(), row_menu.clone(), more_btn.clone());
                move |g, _, x, y| {
                    let Some(item) = weak.upgrade() else { return };
                    let Some(target) = target_of(&item) else { return };
                    let widget = g.widget();
                    let menu = row_menu.borrow().clone();
                    if let Some(f) = menu {
                        g.set_state(gtk::EventSequenceState::Claimed);
                        f(&widget, Some((x as i32, y as i32)), &more_btn, target);
                    }
                }
            });
            expander.add_controller(right_click);
            item.set_child(Some(&expander));
        }
    });
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(tree_row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
            let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
            expander.set_list_row(Some(&tree_row));
            let Some(obj) = tree_row.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(row) = expander.child().and_downcast::<gtk::Box>() else { return };
            let Some(img) = row.first_child().and_downcast::<gtk::Image>() else { return };
            let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
            let Some(play) = txt.next_sibling().and_downcast::<gtk::Image>() else { return };
            let Some(play_btn) = play.next_sibling().and_downcast::<gtk::Button>() else { return };
            let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
            let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
            let node = obj.borrow::<Node>();
            match &*node {
                Node::Group(g) => {
                    let n = g.items.len();
                    title.set_label(&g.artist);
                    title.add_css_class("heading");
                    sub.set_label(&format!("{n} {}", if n == 1 { "élément" } else { "éléments" }));
                    img.set_pixel_size(48);
                    play.set_visible(false);
                    play_btn.set_visible(true);
                    covers.show(&img, g.cover.as_deref()); // téléchargée seulement pour les lignes visibles
                }
                Node::Item(it) => {
                    title.set_label(&it.title);
                    title.remove_css_class("heading");
                    sub.set_label(kind_label(&it.kind));
                    img.set_pixel_size(40);
                    play.set_visible(true);
                    play_btn.set_visible(false);
                    covers.show(&img, it.art_url.as_deref());
                }
            }
        }
    });
    factory.connect_unbind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
            expander.set_list_row(None);
            if let Some(img) = expander.child().and_downcast::<gtk::Box>().and_then(|r| r.first_child()).and_downcast::<gtk::Image>() {
                covers.show(&img, None);
            }
        }
    });
    factory
}
