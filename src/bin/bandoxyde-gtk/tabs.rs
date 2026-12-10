//! Tab switcher: one button per page of the stack (icon + label). When the window is narrow, a breakpoint
//! (see `build_window`) hides the labels: only the icons remain, and the tab's name moves into the tooltip.

use crate::prelude::*;

/// Names of the pages of the tab stack (`Ui::build`, `ViewStack::add_titled_with_icon`), to use everywhere instead of a hand-written
/// string: a typo would cause neither an error nor a warning (the tab would simply not be found).
pub(crate) const TAB_PLAYER: &str = "player";
pub(crate) const TAB_EXPLORER: &str = "explorer";
pub(crate) const TAB_FEED: &str = "feed";
pub(crate) const TAB_COLLECTION: &str = "collection";
pub(crate) const TAB_WISHLIST: &str = "wishlist";
pub(crate) const TAB_PLAYLISTS: &str = "playlists";
pub(crate) const TAB_OFFLINE: &str = "offline";

/// Window width (in `sp`) below which the tab labels are hidden.
pub(crate) const ICONS_ONLY_BELOW: f64 = 780.0;

/// The switcher and the labels that the breakpoint must be able to hide.
pub(crate) struct TabSwitcher {
    pub(crate) root: gtk::Box,
    pub(crate) labels: Vec<gtk::Label>,
}

/// Builds the switcher from the pages of `stack` (title and icon of each page). The active button follows the displayed page,
/// however it changed (click, keyboard shortcut, code).
pub(crate) fn build_tab_switcher(stack: &adw::ViewStack) -> TabSwitcher {
    let stack = stack.clone(); // owned value: `glib::clone!` does not apply to a reference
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
        // A hidden page (`ViewStackPage::set_visible(false)`, e.g. tabs reserved for logged-in accounts) also hides its button.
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
