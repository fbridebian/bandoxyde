//! Onglets Collection et Souhaits : liste virtualisée avec filtre, synchronisation et pochettes.

use crate::prelude::*;

/// Une liste distante (collection ou souhaits) : modèle complet en mémoire, mais seules
/// les lignes visibles sont construites (`ListView`), même avec des milliers d'éléments.
pub(crate) struct ListView {
    pub(crate) kind: ListKind,
    pub(crate) root: gtk::Stack, // "login" | "content"
    pub(crate) store: gtk::gio::ListStore,
    pub(crate) filter: gtk::CustomFilter,
    pub(crate) filtered: gtk::FilterListModel,
    pub(crate) view: gtk::ListView,
    pub(crate) search: gtk::SearchEntry,
    pub(crate) refresh_btn: gtk::Button,
    pub(crate) status: gtk::Label,
    pub(crate) query: Rc<RefCell<String>>,
    pub(crate) syncing: Cell<bool>,
}

pub(crate) fn update_status(lv: &ListView) {
    let total = lv.store.n_items();
    let shown = lv.filtered.n_items();
    let noun = |n: u32| if n == 1 { "élément" } else { "éléments" };
    let base =
        if lv.query.borrow().is_empty() { format!("{total} {}", noun(total)) } else { format!("{shown} sur {total} {}", noun(total)) };
    lv.status.set_label(&if lv.syncing.get() { format!("{base} · synchronisation…") } else { base });
}

pub(crate) fn build_list_page(kind: ListKind, covers: Rc<CoverCache>, on_login: impl Fn() + 'static) -> Rc<ListView> {
    // Page « connexion requise »
    let login_btn = gtk::Button::with_label("Se connecter");
    login_btn.add_css_class("suggested-action");
    login_btn.add_css_class("pill");
    login_btn.set_halign(gtk::Align::Center);
    login_btn.connect_clicked(move |_| on_login());
    let login_page = adw::StatusPage::builder()
        .icon_name("avatar-default-symbolic")
        .title("Connexion requise")
        .description("Connecte-toi à Bandcamp pour afficher ta collection et ta liste de souhaits.")
        .child(&login_btn)
        .build();

    // Modèle : store → filtre (recherche sur TOUS les éléments) → sélection → vue
    let query = Rc::new(RefCell::new(String::new()));
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter = gtk::CustomFilter::new({
        let query = query.clone();
        move |obj| {
            let q = query.borrow();
            if q.is_empty() {
                return true;
            }
            let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
            library::matches(&o.borrow::<Item>(), q.as_str())
        }
    });
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let selection = gtk::NoSelection::new(Some(filtered.clone()));

    // Lignes : pochette | titre + artiste | icône lecture
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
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
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        row.set_margin_start(10);
        row.set_margin_end(12);
        row.append(&img);
        row.append(&txt);
        row.append(&play);
        item.set_child(Some(&row));
    });
    factory.connect_bind({
        let covers = covers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let Some(row) = item.child().and_downcast::<gtk::Box>() else { return };
            let Some(img) = row.first_child().and_downcast::<gtk::Image>() else { return };
            let Some(txt) = img.next_sibling().and_downcast::<gtk::Box>() else { return };
            let Some(title) = txt.first_child().and_downcast::<gtk::Label>() else { return };
            let Some(sub) = title.next_sibling().and_downcast::<gtk::Label>() else { return };
            let it = obj.borrow::<Item>();
            title.set_label(&it.title);
            sub.set_label(&format!("{} · {}", it.artist, kind_label(&it.kind)));
            covers.show(&img, it.art_url.as_deref()); // téléchargée seulement pour les lignes visibles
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

    // Page : filtre + actualiser, état, liste
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher dans toute la liste…").hexpand(true).build();
    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("flat");
    refresh_btn.set_tooltip_text(Some("Resynchroniser toute la liste avec Bandcamp"));
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&search);
    top.append(&refresh_btn);
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();
    scrolled.add_css_class("card");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&status);
    col.append(&scrolled);
    let clamp =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();

    let root = gtk::Stack::new();
    root.add_named(&login_page, Some("login"));
    root.add_named(&clamp, Some("content"));
    root.set_visible_child_name("login");

    let lv = Rc::new(ListView { kind, root, store, filter, filtered, view, search, refresh_btn, status, query, syncing: Cell::new(false) });
    lv.search.connect_search_changed({
        let lv = lv.clone();
        move |s| {
            *lv.query.borrow_mut() = library::fold(s.text().trim());
            lv.filter.changed(gtk::FilterChange::Different);
            if lv.filtered.n_items() > 0 {
                lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // résultats depuis le haut
            }
            update_status(&lv);
        }
    });
    lv
}
