//! Sélecteur d'onglets : un bouton par page de la pile (icône + libellé). Quand la fenêtre est étroite, un point de rupture
//! (voir `build_window`) masque les libellés : il ne reste que les icônes, et le nom de l'onglet passe en infobulle.

use crate::prelude::*;

/// Noms des pages de la pile d'onglets (`Ui::build`, `ViewStack::add_titled_with_icon`), à utiliser partout à la place d'une chaîne
/// écrite à la main : une faute de frappe ne ferait ni erreur ni avertissement (l'onglet ne serait simplement pas trouvé).
pub(crate) const TAB_PLAYER: &str = "player";
pub(crate) const TAB_FEED: &str = "feed";
pub(crate) const TAB_COLLECTION: &str = "collection";
pub(crate) const TAB_WISHLIST: &str = "wishlist";
pub(crate) const TAB_PLAYLISTS: &str = "playlists";
pub(crate) const TAB_OFFLINE: &str = "offline";
pub(crate) const TAB_EXPLORER: &str = "explorer";

/// Largeur de fenêtre (en `sp`) sous laquelle les libellés des onglets sont masqués.
pub(crate) const ICONS_ONLY_BELOW: f64 = 780.0;

/// Le sélecteur et les libellés que le point de rupture doit pouvoir masquer.
pub(crate) struct TabSwitcher {
    pub(crate) root: gtk::Box,
    pub(crate) labels: Vec<gtk::Label>,
}

/// Construit le sélecteur d'après les pages de `stack` (titre et icône de chaque page). Le bouton actif suit la page affichée,
/// quelle que soit la façon dont elle a changé (clic, raccourci clavier, code).
pub(crate) fn build_tab_switcher(stack: &adw::ViewStack) -> TabSwitcher {
    let stack = stack.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.add_css_class("linked");
    root.set_halign(gtk::Align::Center);
    let pages = stack.pages();
    let mut tabs: Vec<(gtk::ToggleButton, gtk::Widget)> = vec![];
    let mut labels: Vec<gtk::Label> = vec![];
    for i in 0..pages.n_items() {
        let Some(page) = pages.item(i).and_downcast::<adw::ViewStackPage>() else { continue };
        let title = page.title().unwrap_or_default();
        let icon = gtk::Image::new();
        icon.set_icon_name(page.icon_name().as_deref());
        let label = gtk::Label::new(Some(title.as_str()));
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.append(&icon);
        content.append(&label);
        let btn = gtk::ToggleButton::new();
        btn.set_child(Some(&content));
        btn.set_tooltip_text(Some(title.as_str()));
        if let Some((first, _)) = tabs.first() {
            btn.set_group(Some(first));
        }
        let child = page.child();
        btn.set_active(stack.visible_child().as_ref() == Some(&child));
        btn.connect_toggled(glib::clone!(
            #[strong]
            stack,
            #[strong]
            child,
            move |b| {
                if b.is_active() {
                    stack.set_visible_child(&child);
                }
            }
        ));
        // Une page masquée (`ViewStackPage::set_visible(false)`, ex. onglets réservés aux comptes connectés) masque aussi son bouton.
        page.bind_property("visible", &btn, "visible").sync_create().build();
        root.append(&btn);
        tabs.push((btn, child));
        labels.push(label);
    }
    stack.connect_visible_child_notify(move |stack| {
        let visible = stack.visible_child();
        for (btn, child) in &tabs {
            if Some(child) == visible.as_ref() {
                btn.set_active(true);
            }
        }
    });
    TabSwitcher { root, labels }
}
