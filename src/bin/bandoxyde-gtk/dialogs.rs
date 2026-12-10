//! Dialog boxes.

use crate::prelude::*;

/// Address opened by the “Open bandcamp.com” button of the login dialog.
const BANDCAMP_LOGIN_URL: &str = "https://bandcamp.com/login";

/// Widgets of the login dialog: built by `build_login_dialog`, wired by `make_login_*` and `wire_login_*`.
#[derive(Clone)]
struct LoginDialog {
    win: adw::Window,
    open_btn: gtk::Button,
    cookie_row: adw::PasswordEntryRow,
    ephemeral: adw::SwitchRow,
    /// Error message under the fields (hidden as long as there is nothing to say).
    error: gtk::Label,
    cancel_btn: gtk::Button,
    login_btn: gtk::Button,
    spinner: gtk::Spinner,
}

/// The three steps: open the site (button returned), copy the cookie, paste it (field returned).
fn build_login_steps() -> (gtk::ListBox, gtk::Button, adw::PasswordEntryRow) {
    let open_btn = gtk::Button::with_label("Open bandcamp.com");
    open_btn.set_valign(gtk::Align::Center);
    let step1 = adw::ActionRow::builder().title("1. Log in to Bandcamp").subtitle("In your usual browser.").build();
    step1.add_suffix(&open_btn);
    let step2 = adw::ActionRow::builder()
        .title("2. Copy the “identity” cookie")
        .subtitle("Developer tools (F12) → Storage (Firefox) or Application (Chromium) → Cookies → bandcamp.com.")
        .build();
    let cookie_row = adw::PasswordEntryRow::builder().title("3. Paste the value of “identity” here").build();
    let steps = gtk::ListBox::new();
    steps.add_css_class("boxed-list");
    steps.set_selection_mode(gtk::SelectionMode::None);
    steps.append(&step1);
    steps.append(&step2);
    steps.append(&cookie_row);
    (steps, open_btn, cookie_row)
}

/// “Ephemeral session” option (switch returned).
fn build_login_options() -> (gtk::ListBox, adw::SwitchRow) {
    let ephemeral = adw::SwitchRow::builder()
        .title("Ephemeral session")
        .subtitle("Save nothing on this computer: the cookie stays in memory and disappears when the app closes.")
        .build();
    let options = gtk::ListBox::new();
    options.add_css_class("boxed-list");
    options.set_selection_mode(gtk::SelectionMode::None);
    options.append(&ephemeral);
    (options, ephemeral)
}

/// Title bar: “Cancel”, “Log in” and the waiting indicator (hidden).
fn build_login_header() -> (adw::HeaderBar, gtk::Button, gtk::Button, gtk::Spinner) {
    let cancel_btn = gtk::Button::with_label("Cancel");
    let login_btn = gtk::Button::with_label("Log in");
    login_btn.add_css_class("suggested-action");
    let spinner = gtk::Spinner::new();
    spinner.set_visible(false);
    let header = adw::HeaderBar::new();
    header.set_show_start_title_buttons(false);
    header.set_show_end_title_buttons(false);
    header.pack_start(&cancel_btn);
    header.pack_end(&login_btn);
    header.pack_end(&spinner);
    (header, cancel_btn, login_btn, spinner)
}

/// Builds the login window (no wiring).
fn build_login_dialog(window: &adw::ApplicationWindow) -> LoginDialog {
    let win = adw::Window::builder().transient_for(window).modal(true).title("Bandcamp login").default_width(460).build();
    let (steps, open_btn, cookie_row) = build_login_steps();
    let (options, ephemeral) = build_login_options();
    let error = gtk::Label::builder().xalign(0.0).wrap(true).selectable(true).visible(false).build();
    error.add_css_class("error");
    let (header, cancel_btn, login_btn, spinner) = build_login_header();

    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_top(12);
    body.set_margin_bottom(18);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.append(&steps);
    body.append(&options);
    body.append(&error);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&body));
    win.set_content(Some(&toolbar));
    win.set_default_widget(Some(&login_btn));
    LoginDialog { win, open_btn, cookie_row, ephemeral, error, cancel_btn, login_btn, spinner }
}

/// Shows `msg` under the fields of the login dialog.
fn show_login_error(error: &gtk::Label, msg: &str) {
    error.set_label(msg);
    error.set_visible(true);
}

/// Check in progress (`true`): fields and buttons frozen, waiting indicator shown, the dialog does not close (`busy`).
fn make_login_busy(dlg: &LoginDialog, busy: &Rc<Cell<bool>>) -> Rc<dyn Fn(bool)> {
    let LoginDialog { spinner, login_btn, cancel_btn, cookie_row, ephemeral, .. } = dlg.clone();
    let busy = busy.clone();
    Rc::new(move |on: bool| {
        busy.set(on);
        spinner.set_visible(on);
        spinner.set_spinning(on);
        login_btn.set_sensitive(!on);
        cancel_btn.set_sensitive(!on);
        cookie_row.set_sensitive(!on);
        ephemeral.set_sensitive(!on);
    })
}

/// Checks the cookie with Bandcamp then, if `persist`, saves it (keyring, otherwise file: `stored_in_file` says which).
/// Blocking (network, D-Bus): to call in a background thread.
fn verify_cookie(id: String, persist: bool) -> Result<VerifiedAccount, String> {
    let (fan, _) = Account::new(&id).fan().map_err(|e| format!("Cookie rejected: {e:#}"))?;
    let stored_in_file = if persist {
        match secrets::save(&id).map_err(err_text)? {
            secrets::Stored::Keyring => None,
            secrets::Stored::File(path) => Some(path),
        }
    } else {
        None
    };
    Ok(VerifiedAccount { fan, id, stored_in_file })
}

/// “Log in” action: reads the field, checks the cookie in a thread and, on success, sends `Event::Account` and closes the dialog.
fn make_login_submit(
    dlg: &LoginDialog,
    busy: &Rc<Cell<bool>>,
    set_busy: &Rc<dyn Fn(bool)>,
    ev_tx: async_channel::Sender<Event>,
) -> Rc<dyn Fn()> {
    let LoginDialog { win, cookie_row, ephemeral, error, .. } = dlg.clone();
    // Parameters received by reference: we own them before the closure (`glib::clone!` would clone the reference, see `CLAUDE.md`).
    let (busy, set_busy) = (busy.clone(), set_busy.clone());
    Rc::new(move || {
        if busy.get() {
            return;
        }
        let id = match secrets::clean(&cookie_row.text()) {
            Ok(id) => id,
            Err(e) => {
                show_login_error(&error, &err_text(e));
                return;
            }
        };
        if id.is_empty() {
            show_login_error(&error, "First paste the value of the “identity” cookie.");
            return;
        }
        let persist = !ephemeral.is_active();
        error.set_visible(false);
        set_busy(true);
        // Network and keyring (D-Bus: may wait for an unlock): never on the interface thread.
        spawn_then(
            move || verify_cookie(id, persist),
            glib::clone!(
                #[strong]
                win,
                #[strong]
                error,
                #[strong]
                set_busy,
                #[strong]
                ev_tx,
                move |result: Option<Result<VerifiedAccount, String>>| match result {
                    Some(Ok(account)) => {
                        set_busy(false);
                        let _ = ev_tx.try_send(Event::Account(Ok(account)));
                        win.close();
                    }
                    Some(Err(msg)) => {
                        show_login_error(&error, &msg);
                        set_busy(false);
                    }
                    None => {
                        show_login_error(&error, "The check was interrupted.");
                        set_busy(false);
                    }
                }
            ),
        );
    })
}

/// Dialog buttons: “Log in” (and Enter in the field), “Cancel”, “Open bandcamp.com”.
fn wire_login_buttons(dlg: &LoginDialog, submit: &Rc<dyn Fn()>) {
    let LoginDialog { win, open_btn, cookie_row, error, cancel_btn, login_btn, .. } = dlg.clone();
    let submit = submit.clone();
    login_btn.connect_clicked(glib::clone!(
        #[strong]
        submit,
        move |_| submit()
    ));
    cookie_row.connect_entry_activated(move |_| submit());
    cancel_btn.connect_clicked(glib::clone!(
        #[strong]
        win,
        move |_| win.close()
    ));
    open_btn.connect_clicked(glib::clone!(
        #[strong]
        win,
        #[strong]
        error,
        move |_| {
            let on_launched = glib::clone!(
                #[strong]
                error,
                move |res: Result<(), glib::Error>| {
                    if res.is_err() {
                        show_login_error(&error, "Cannot open the browser: open bandcamp.com yourself.");
                    }
                }
            );
            gtk::UriLauncher::new(BANDCAMP_LOGIN_URL).launch(Some(&win), None::<&gtk::gio::Cancellable>, on_launched);
        }
    ));
}

/// No closing during the check; Esc closes otherwise.
fn wire_login_close(dlg: &LoginDialog, busy: &Rc<Cell<bool>>) {
    let win = dlg.win.clone();
    let busy = busy.clone();
    win.connect_close_request(move |_| if busy.get() { glib::Propagation::Stop } else { glib::Propagation::Proceed });
    let esc = gtk::EventControllerKey::new();
    esc.connect_key_pressed(glib::clone!(
        #[strong]
        win,
        move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                win.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    ));
    win.add_controller(esc);
}

/// Login dialog by `identity` cookie (masked input, ephemeral session option).
/// The cookie is checked IN the dialog (waiting indicator, error shown under the fields, input kept); it only
/// closes on success, and the account then comes back through an `Event::Account`.
/// Cookie identification only: Bandcamp blocks form login outside a browser (reCAPTCHA Enterprise on
/// /login_cb), so it is not offered.
pub(crate) fn show_login(window: &adw::ApplicationWindow, ev_tx: async_channel::Sender<Event>) {
    let dlg = build_login_dialog(window);
    let busy = Rc::new(Cell::new(false));
    let set_busy = make_login_busy(&dlg, &busy);
    let submit = make_login_submit(&dlg, &busy, &set_busy, ev_tx);
    wire_login_buttons(&dlg, &submit);
    wire_login_close(&dlg, &busy);
    dlg.win.present();
    dlg.cookie_row.grab_focus();
}

/// “About” window.
pub(crate) fn show_about(window: &adw::ApplicationWindow) {
    let about = adw::AboutWindow::builder()
        .transient_for(window)
        .modal(true)
        .application_name(APP_NAME)
        .application_icon(APP_ID)
        .version(env!("CARGO_PKG_VERSION"))
        .comments("Lightweight, native Bandcamp player for Linux: collection, wishlist, playlists, exploration, offline mode and MPRIS.")
        .license_type(gtk::License::Custom)
        .license("0BSD license (BSD Zero Clause): free use, copying, modification and redistribution, without condition.")
        .build();
    about.present();
}

/// Keyboard shortcuts of the main window, by group: (keys, action).
/// To keep in agreement with `wire_shortcuts` and `wire_playback` (`wiring/shortcuts.rs`, `wiring/controls.rs`).
const SHORTCUTS: [(&str, &[(&str, &str)]); 2] = [
    ("Playback", &[("Space", "Play / pause"), ("Ctrl+S", "Shuffle"), ("Ctrl+R", "Repeat: off / whole queue / track")]),
    (
        "Navigation",
        &[
            ("Ctrl+1 … Ctrl+7", "Player, Explorer, Feed, Collection, Wishlist, Playlists, Downloads"),
            ("Ctrl+F", "Search in the displayed tab"),
            ("Esc", "Clear the search and filters of the displayed tab"),
        ],
    ),
];

/// “Keyboard shortcuts” window: one group per theme, one row per shortcut (keys on the right, `keycap` style of `style.css`).
pub(crate) fn show_shortcuts(window: &adw::ApplicationWindow) {
    let page = adw::PreferencesPage::new();
    for (title, shortcuts) in SHORTCUTS {
        let group = adw::PreferencesGroup::builder().title(title).build();
        for (keys, action) in shortcuts {
            let row = adw::ActionRow::builder().title(*action).build();
            let keycap = gtk::Label::new(Some(*keys));
            keycap.add_css_class("keycap");
            keycap.set_valign(gtk::Align::Center);
            row.add_suffix(&keycap);
            group.add(&row);
        }
        page.add(&group);
    }
    let win = adw::PreferencesWindow::builder()
        .transient_for(window)
        .modal(true)
        .title("Keyboard shortcuts")
        .search_enabled(false)
        .default_width(520)
        .default_height(480)
        .build();
    win.add(&page);
    win.present();
}
