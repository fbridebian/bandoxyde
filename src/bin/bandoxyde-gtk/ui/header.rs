//! En-tête de la fenêtre : champ de recherche de l'Explorer et menu (compte, dossier de téléchargement, raccourcis, à propos).
//! `HeaderMenu` est le seul champ du menu dans `Ui` (`ui.menu`).

use crate::prelude::*;

/// Entrées du menu de l'en-tête : le bouton en haut à gauche ouvre un popover qui les contient. Un seul champ dans `Ui` (`ui.menu`).
#[derive(Clone)]
pub(crate) struct HeaderMenu {
    /// Bouton de menu en haut à gauche : ouvre un popover avec `account_item` et `dir_item`.
    pub(crate) account_btn: gtk::MenuButton,
    /// Entrée du menu : connexion / déconnexion (même icône que l'ancien bouton de compte).
    pub(crate) account_item: gtk::Button,
    /// Libellé de `account_item` : « Se connecter » ou « Se déconnecter » selon l'état de la session.
    pub(crate) account_item_label: gtk::Label,
    /// Entrée du menu : choisir le dossier de téléchargement mp3.
    pub(crate) dir_item: gtk::Button,
    /// Ligne d'état en tête du menu : « Connecté en tant que … » (masquée hors connexion).
    pub(crate) account_status: gtk::Label,
    /// Entrées du menu : fenêtre des raccourcis clavier, « À propos ».
    pub(crate) shortcuts_item: gtk::Button,
    pub(crate) about_item: gtk::Button,
}

/// Entrée du menu de l'en-tête : bouton plat « icône + libellé ». Renvoie aussi le libellé, modifiable.
fn menu_item(icon: &str, text: &str) -> (gtk::Button, gtk::Label) {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.append(&gtk::Image::from_icon_name(icon));
    row.append(&label);
    let item = gtk::Button::new();
    item.add_css_class("flat");
    item.set_child(Some(&row));
    (item, label)
}

/// En-tête de la fenêtre : champ de recherche de l'Explorer et menu (compte, dossier de téléchargement, raccourcis, à propos).
pub(super) struct HeaderParts {
    pub(super) bar: adw::HeaderBar,
    /// Recherche globale Bandcamp : sa saisie affiche l'onglet Explorer (voir `wire_explorer_search`).
    pub(super) search: gtk::SearchEntry,
    pub(super) menu: HeaderMenu,
}

pub(super) fn build_header() -> HeaderParts {
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher sur Bandcamp…").hexpand(true).width_request(320).build();
    let bar = adw::HeaderBar::new();
    bar.set_title_widget(Some(&search));
    let (account_item, account_item_label) = menu_item("avatar-default-symbolic", "Se connecter");
    let (dir_item, _) = menu_item("folder-open-symbolic", "Dossier de téléchargement");
    let (shortcuts_item, _) = menu_item("input-keyboard-symbolic", "Raccourcis clavier");
    let (about_item, _) = menu_item("help-about-symbolic", &format!("À propos de {APP_NAME}"));
    let account_status = gtk::Label::builder()
        .xalign(0.0)
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .margin_bottom(6)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .visible(false)
        .build();
    account_status.add_css_class("dim-label");
    account_status.add_css_class("caption");
    let menu_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    menu_box.append(&account_status);
    menu_box.append(&account_item);
    menu_box.append(&dir_item);
    menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    menu_box.append(&shortcuts_item);
    menu_box.append(&about_item);
    let menu_popover = gtk::Popover::new();
    menu_popover.set_child(Some(&menu_box));
    let account_btn = gtk::MenuButton::new();
    account_btn.set_icon_name("open-menu-symbolic");
    account_btn.add_css_class("flat");
    account_btn.set_tooltip_text(Some("Menu"));
    account_btn.set_popover(Some(&menu_popover));
    bar.pack_start(&account_btn);
    HeaderParts {
        bar,
        search,
        menu: HeaderMenu { account_btn, account_item, account_item_label, dir_item, account_status, shortcuts_item, about_item },
    }
}
