//! Onglet Explorer : recherche globale, découverte par genre/lieu/période, albums d'un artiste.

use crate::prelude::*;

/// Ligne affichée dans l'onglet Explorer (résultat de recherche ou item discover).
#[derive(Clone)]
pub(crate) struct XRow {
    pub(crate) title: String,
    pub(crate) sub: String,
    pub(crate) url: String,
    pub(crate) art: Option<String>,
    /// 'a' album, 't' morceau, 'b' artiste (un clic sur un artiste relance une recherche).
    pub(crate) kind: char,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum XMode {
    Search,
    Discover,
}

/// Quand des filtres lieu/période sont actifs (côté client, le serveur ignore `l=`),
/// on balaie jusqu'à ce nombre de pages pour obtenir des résultats significatifs.
pub(crate) const MAX_AUTO_PAGES: u32 = 5;

/// Ligne Explorer à partir d'un item discover.
pub(crate) fn xrow_from_discover(it: &discover::DiscoverItem) -> XRow {
    let mut sub = it.artist.clone();
    for e in [&it.genre, &it.location].into_iter().flatten() {
        if !sub.is_empty() {
            sub.push_str(" · ");
        }
        sub.push_str(e);
    }
    if let Some(r) = &it.released {
        if !sub.is_empty() {
            sub.push_str(" · ");
        }
        sub.push_str(&r.french());
    }
    XRow {
        title: it.title.clone(),
        sub,
        url: it.url.clone(),
        art: it.art_url.clone(),
        kind: if it.url.contains("/track/") { 't' } else { 'a' },
    }
}

/// Onglet « Explorer » : recherche globale Bandcamp + discover (genre/tri/tag/lieu/période).
pub(crate) struct ExplorerView {
    pub(crate) page: gtk::ScrolledWindow,
    pub(crate) search: gtk::SearchEntry,
    pub(crate) filters: gtk::Box,
    pub(crate) genre: adw::ComboRow,
    pub(crate) sort: adw::ComboRow,
    pub(crate) time: adw::ComboRow,
    pub(crate) tag: gtk::Entry,
    pub(crate) loc: gtk::Entry,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) more_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    pub(crate) store: gtk::gio::ListStore,
    pub(crate) view: gtk::ListView,
    /// Menu contextuel des lignes (clic droit ou bouton ⋮), le même que celui de Collection / Souhaits.
    /// Posé après coup par `wire_explorer`.
    pub(crate) row_menu: RowMenu,
}

/// Cible du menu contextuel pour la ligne `item` : un album ou un morceau. `None` pour un artiste
/// (un clic sur sa ligne ouvre déjà la liste de ses albums) ou sans adresse Bandcamp exploitable.
fn xtarget_of(item: &gtk::ListItem) -> Option<RowTarget> {
    let obj = item.item().and_downcast::<glib::BoxedAnyObject>()?;
    let r = obj.borrow::<XRow>();
    (r.kind != 'b' && r.url.starts_with("https://")).then(|| RowTarget::Album { url: r.url.clone(), title: r.title.clone() })
}

pub(crate) fn combo_of_labels(labels: &[&str]) -> adw::ComboRow {
    let model = gtk::StringList::new(labels);
    adw::ComboRow::builder().model(&model).build()
}

pub(crate) fn build_explorer_page(covers: Rc<CoverCache>) -> Rc<ExplorerView> {
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher sur Bandcamp…").hexpand(true).build();

    let genre = combo_of_labels(&GENRES.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    genre.set_tooltip_text(Some("Genre"));
    let sort = combo_of_labels(&SORTS.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    sort.set_tooltip_text(Some("Tri"));
    sort.set_selected(2); // best-sellers
    let time = combo_of_labels(&TIME_WINDOWS.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    time.set_tooltip_text(Some("Période"));
    // Un AdwComboRow est un GtkListBoxRow : il lui faut un ListBox (dans un Box,
    // le popup ne s'ouvre pas et libadwaita émet un warning).
    let row1 = gtk::ListBox::new();
    row1.add_css_class("boxed-list");
    row1.set_selection_mode(gtk::SelectionMode::None);
    row1.append(&genre);
    row1.append(&sort);
    row1.append(&time);

    let tag = gtk::Entry::builder().placeholder_text("Tag…").width_request(110).build();
    let loc = gtk::Entry::builder().placeholder_text("Lieu…").width_request(120).build();
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Relancer la recherche discover"));
    let row2 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row2.append(&tag);
    row2.append(&loc);
    row2.append(&refresh_btn);
    let filters = gtk::Box::new(gtk::Orientation::Vertical, 6);
    filters.append(&row1);
    filters.append(&row2);

    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let more_btn = gtk::Button::with_label("Charger plus");
    more_btn.add_css_class("flat");
    more_btn.set_halign(gtk::Align::Center);
    more_btn.set_visible(false);

    let row_menu: RowMenu = Rc::new(RefCell::new(None));
    // Liste de résultats (search ou discover, même modèle de lignes).
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let selection = gtk::NoSelection::new(Some(store.clone()));
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup({
        let row_menu = row_menu.clone();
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
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.set_margin_top(6);
            row.set_margin_bottom(6);
            row.set_margin_start(10);
            row.set_margin_end(12);
            row.append(&img);
            row.append(&txt);
            // ⋮ : menu contextuel (lire, ajouter à la file, playlist locale, télécharger, ouvrir sur Bandcamp).
            let more_btn = gtk::Button::from_icon_name("view-more-symbolic");
            more_btn.add_css_class("flat");
            more_btn.set_valign(gtk::Align::Center);
            more_btn.set_tooltip_text(Some("Actions (ou clic droit sur la ligne)"));
            more_btn.connect_clicked({
                let (weak, row_menu) = (item.downgrade(), row_menu.clone());
                move |b| {
                    let Some(item) = weak.upgrade() else { return };
                    let Some(target) = xtarget_of(&item) else { return };
                    let menu = row_menu.borrow().clone();
                    if let Some(f) = menu {
                        f(b.upcast_ref::<gtk::Widget>(), None, b, target);
                    }
                }
            });
            row.append(&more_btn);
            // Clic droit n'importe où sur la ligne : même menu, ouvert au point cliqué.
            let right_click = gtk::GestureClick::builder().button(3).build();
            right_click.connect_pressed({
                let (weak, row_menu, more_btn) = (item.downgrade(), row_menu.clone(), more_btn.clone());
                move |g, _, x, y| {
                    let Some(item) = weak.upgrade() else { return };
                    let Some(target) = xtarget_of(&item) else { return };
                    let widget = g.widget();
                    let menu = row_menu.borrow().clone();
                    if let Some(f) = menu {
                        g.set_state(gtk::EventSequenceState::Claimed);
                        f(&widget, Some((x as i32, y as i32)), &more_btn, target);
                    }
                }
            });
            row.add_controller(right_click);
            item.set_child(Some(&row));
        }
    });
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(row_box) = item.child().and_downcast::<gtk::Box>() else { return };
            let Some(img) = row_box.first_child().and_downcast::<gtk::Image>() else { return };
            let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
            let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
            let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
            let r = obj.borrow::<XRow>();
            if let Some(more) = txt.next_sibling() {
                more.set_visible(r.kind != 'b'); // pas de menu sur les lignes d'artiste
            }
            title.set_label(&r.title);
            sub.set_label(&r.sub);
            covers.show(&img, r.art.as_deref());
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
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();

    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&search);
    col.append(&filters);
    col.append(&status);
    col.append(&more_btn);
    col.append(&scrolled);
    let clamp =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();
    let page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();
    Rc::new(ExplorerView { page, search, filters, genre, sort, time, tag, loc, refresh_btn, more_btn, status, store, view, row_menu })
}
