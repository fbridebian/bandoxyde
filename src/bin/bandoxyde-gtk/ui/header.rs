//! Window header: Explorer search field and menu (account, download folder, shortcuts, about).
//! `HeaderMenu` is the only menu field in `Ui` (`ui.menu`).

use crate::prelude::*;

/// Header menu entries: the button at the top left opens a popover that contains them. A single field in `Ui` (`ui.menu`).
#[derive(Clone)]
pub(crate) struct HeaderMenu {
    /// Menu button at the top left: opens a popover with `account_item` and `dir_item`.
    pub(crate) account_btn: gtk::MenuButton,
    /// Menu entry: login / logout (same icon as the former account button).
    pub(crate) account_item: gtk::Button,
    /// Label of `account_item`: “Log in” or “Log out” depending on the session state.
    pub(crate) account_item_label: gtk::Label,
    /// Menu entry: choose the mp3 download folder.
    pub(crate) dir_item: gtk::Button,
    /// Status line at the top of the menu: “Logged in as …” (hidden when logged out).
    pub(crate) account_status: gtk::Label,
    /// Menu entries: keyboard shortcuts window, “About”.
    pub(crate) shortcuts_item: gtk::Button,
    pub(crate) about_item: gtk::Button,
}

/// Header menu entry: flat “icon + label” button. Also returns the label, which can be modified.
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

/// Window header: Explorer search field and menu (account, download folder, shortcuts, about).
pub(super) struct HeaderParts {
    pub(super) bar: adw::HeaderBar,
    /// Bandcamp global search: typing in it shows the Explorer tab (see `wire_explorer_search`).
    pub(super) search: gtk::SearchEntry,
    pub(super) menu: HeaderMenu,
}

pub(super) fn build_header() -> HeaderParts {
    let search = gtk::SearchEntry::builder().placeholder_text("Search Bandcamp…").hexpand(true).width_request(320).build();
    let bar = adw::HeaderBar::new();
    bar.set_title_widget(Some(&search));
    let (account_item, account_item_label) = menu_item("avatar-default-symbolic", "Log in");
    let (dir_item, _) = menu_item("folder-open-symbolic", "Download folder");
    let (shortcuts_item, _) = menu_item("input-keyboard-symbolic", "Keyboard shortcuts");
    let (about_item, _) = menu_item("help-about-symbolic", &format!("About {APP_NAME}"));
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
