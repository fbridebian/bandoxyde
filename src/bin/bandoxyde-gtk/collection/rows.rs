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

/// ▶ des lignes d'artiste : lit tous ses albums. La ligne est relue au clic (la ligne GTK est recyclée).
fn artist_play_button(item: &gtk::ListItem, play_artist: &PlayArtist) -> gtk::Button {
    let play_artist = play_artist.clone();
    let btn = gtk::Button::from_icon_name("media-playback-start-symbolic");
    btn.add_css_class("flat");
    btn.set_valign(gtk::Align::Center);
    btn.set_tooltip_text(Some("Lire tous les albums de cet artiste"));
    let weak = item.downgrade();
    btn.connect_clicked(move |_| {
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
    });
    btn
}

/// ⋮ : menu contextuel (lire, ajouter à la file, playlist locale, télécharger, ouvrir sur Bandcamp).
fn more_button(item: &gtk::ListItem, row_menu: &RowMenu) -> gtk::Button {
    let row_menu = row_menu.clone();
    let btn = gtk::Button::from_icon_name("view-more-symbolic");
    btn.add_css_class("flat");
    btn.set_valign(gtk::Align::Center);
    btn.set_tooltip_text(Some("Actions (ou clic droit sur la ligne)"));
    let weak = item.downgrade();
    btn.connect_clicked(move |b| {
        let Some(item) = weak.upgrade() else { return };
        let Some(target) = target_of(&item) else { return };
        let menu = row_menu.borrow().clone();
        if let Some(f) = menu {
            f(b.upcast_ref::<gtk::Widget>(), None, b, target);
        }
    });
    btn
}

/// Clic droit n'importe où sur la ligne : même menu que `more_btn`, ouvert au point cliqué.
fn add_right_click_menu(expander: &gtk::TreeExpander, item: &gtk::ListItem, row_menu: &RowMenu, more_btn: &gtk::Button) {
    let (row_menu, more_btn) = (row_menu.clone(), more_btn.clone());
    let right_click = gtk::GestureClick::builder().button(3).build();
    let weak = item.downgrade();
    right_click.connect_pressed(move |g, _, x, y| {
        let Some(item) = weak.upgrade() else { return };
        let Some(target) = target_of(&item) else { return };
        let Some(widget) = g.widget() else { return };
        let menu = row_menu.borrow().clone();
        if let Some(f) = menu {
            g.set_state(gtk::EventSequenceState::Claimed);
            f(&widget, Some((x as i32, y as i32)), &more_btn, target);
        }
    });
    expander.add_controller(right_click);
}

/// Construit les widgets d'une ligne : [flèche] pochette | titre + sous-titre | icône lecture | ▶ | ⋮. Leur contenu vient de `bind_row`.
fn setup_row(item: &gtk::ListItem, play_artist: &PlayArtist, row_menu: &RowMenu) {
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
    let play_btn = artist_play_button(item, play_artist);
    let more_btn = more_button(item, row_menu);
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
    add_right_click_menu(&expander, item, row_menu, &more_btn);
    item.set_child(Some(&expander));
}

/// Remplit la ligne de `item` d'après son nœud : artiste (pochette de son dernier élément, nombre d'éléments) ou élément (titre, type).
fn bind_row(item: &gtk::ListItem, covers: &CoverCache) {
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

/// Détache la ligne de son nœud (le widget est recyclé) et libère sa pochette.
fn unbind_row(item: &gtk::ListItem, covers: &CoverCache) {
    let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
    expander.set_list_row(None);
    if let Some(img) = expander.child().and_downcast::<gtk::Box>().and_then(|r| r.first_child()).and_downcast::<gtk::Image>() {
        covers.show(&img, None);
    }
}

/// Fabrique des lignes : [flèche] pochette | titre + sous-titre | icône lecture. Niveau 0 = artiste (pochette de son dernier
/// élément, nombre d'éléments), niveau 1 = élément (titre, type) ; un clic sur un élément le charge.
pub(super) fn build_row_factory(covers: &Rc<CoverCache>, play_artist: &PlayArtist, row_menu: &RowMenu) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(glib::clone!(
        #[strong]
        play_artist,
        #[strong]
        row_menu,
        move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                setup_row(item, &play_artist, &row_menu);
            }
        }
    ));
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                bind_row(item, &covers);
            }
        }
    });
    factory.connect_unbind({
        let covers = covers.clone();
        move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                unbind_row(item, &covers);
            }
        }
    });
    factory
}
