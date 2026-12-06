//! Lignes de résultats de l'Explorer : fabrique (`build_result_factory`), ligne vide (`build_result_row`) et liaison à un `ExplorerRow`
//! (`bind_result_row`). Partagées avec l'onglet Flux, dont les lignes sont aussi des `ExplorerRow`.

use crate::prelude::*;

/// Cible du menu contextuel pour la ligne `item` : un album, un morceau ou un artiste (dont les albums sont cherchés
/// à l'action choisie, voir `RowTarget::RemoteArtist`). `None` sans adresse Bandcamp exploitable.
fn xtarget_of(item: &gtk::ListItem) -> Option<RowTarget> {
    let obj = item.item().and_downcast::<glib::BoxedAnyObject>()?;
    let r = obj.borrow::<ExplorerRow>();
    if !r.url.starts_with("https://") {
        return None;
    }
    Some(if r.kind == ItemKind::Artist {
        RowTarget::RemoteArtist { name: r.title.clone(), url: r.url.clone() }
    } else {
        RowTarget::Album { url: r.url.clone(), title: r.title.clone() }
    })
}

/// Fabrique des lignes de résultats : pochette | titre + sous-titre | ▶ | ⋮, clic droit sur la ligne. Partagée avec l'onglet Flux
/// (`feed_page/`), dont les lignes sont des `ExplorerRow`.
pub(crate) fn build_result_factory(covers: &Rc<CoverCache>, row_menu: &RowMenu, play_row: &PlayRow) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(glib::clone!(
        #[strong]
        row_menu,
        #[strong]
        play_row,
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            item.set_child(Some(&build_result_row(item, &row_menu, &play_row)));
        }
    ));
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            bind_result_row(item, &covers);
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
    factory
}

/// Ligne vide d'un résultat : pochette, titre et sous-titre, ▶, ⋮ et clic droit. `item` sert à relire la ligne au clic
/// (la ligne GTK est recyclée) ; `bind_result_row` la remplit.
fn build_result_row(item: &gtk::ListItem, row_menu: &RowMenu, play_row: &PlayRow) -> gtk::Box {
    let (img, txt) = row_text();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(6);
    row.set_margin_bottom(6);
    row.set_margin_start(10);
    row.set_margin_end(12);
    row.append(&img);
    row.append(&txt);
    // ▶ : lit l'album / le morceau, ou tous les albums d'un artiste (comme dans Collection et Souhaits).
    // La ligne est relue au clic (la ligne GTK est recyclée).
    // L'info-bulle est reposée à chaque liaison (`bind_result_row`) ; celle-ci n'est que la valeur de départ.
    let play_btn = flat_icon_button("media-playback-start-symbolic", "Lire");
    play_btn.set_valign(gtk::Align::Center);
    let weak = item.downgrade();
    play_btn.connect_clicked(glib::clone!(
        #[strong]
        play_row,
        move |_| {
            let Some(item) = weak.upgrade() else { return };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let (kind, url, title) = {
                let r = obj.borrow::<ExplorerRow>();
                (r.kind, r.url.clone(), r.title.clone())
            };
            let action = play_row.borrow().clone();
            if let (Some(f), true) = (action, url.starts_with("https://")) {
                f(kind, url, title);
            }
        }
    ));
    row.append(&play_btn);
    // ⋮ : menu contextuel (lire, ajouter à la file, playlist locale, télécharger, ouvrir sur Bandcamp ;
    // pour un artiste, tous ses albums).
    let more_btn = flat_icon_button("view-more-symbolic", "Actions (ou clic droit sur la ligne)");
    more_btn.set_valign(gtk::Align::Center);
    let weak = item.downgrade();
    more_btn.connect_clicked(glib::clone!(
        #[strong]
        row_menu,
        move |b| {
            let Some(item) = weak.upgrade() else { return };
            let Some(target) = xtarget_of(&item) else { return };
            let menu = row_menu.borrow().clone();
            if let Some(f) = menu {
                f(b.upcast_ref::<gtk::Widget>(), None, b, target);
            }
        }
    ));
    row.append(&more_btn);
    // Clic droit n'importe où sur la ligne : même menu, ouvert au point cliqué.
    let right_click = gtk::GestureClick::builder().button(3).build();
    let weak = item.downgrade();
    right_click.connect_pressed(glib::clone!(
        #[strong]
        row_menu,
        #[strong]
        more_btn,
        move |g, _, x, y| {
            let Some(item) = weak.upgrade() else { return };
            let Some(target) = xtarget_of(&item) else { return };
            let Some(widget) = g.widget() else { return };
            let menu = row_menu.borrow().clone();
            if let Some(f) = menu {
                g.set_state(gtk::EventSequenceState::Claimed);
                f(&widget, Some((x as i32, y as i32)), &more_btn, target);
            }
        }
    ));
    row.add_controller(right_click);
    row
}

/// Remplit une ligne créée par `build_result_row` avec le résultat `item` (textes, ▶ / ⋮ selon que la page est lisible, pochette).
fn bind_result_row(item: &gtk::ListItem, covers: &CoverCache) {
    let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
    let Some(row_box) = item.child().and_downcast::<gtk::Box>() else { return };
    let Some(img) = row_box.first_child().and_downcast::<gtk::Image>() else { return };
    let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
    let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
    let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
    let r = obj.borrow::<ExplorerRow>();
    let Some(play_btn) = txt.next_sibling().and_downcast::<gtk::Button>() else { return };
    let playable = r.url.starts_with("https://");
    play_btn.set_visible(playable);
    play_btn.set_tooltip_text(Some(if r.kind == ItemKind::Artist { "Lire tous les albums de cet artiste" } else { "Lire" }));
    if let Some(more) = play_btn.next_sibling() {
        more.set_visible(playable); // menu pour les albums, morceaux et artistes
    }
    title.set_label(&r.title);
    sub.set_label(&r.sub);
    covers.show(&img, r.art.as_deref());
}
