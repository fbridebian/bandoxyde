//! Boîtes de dialogue.

use crate::prelude::*;

/// Adresse ouverte par le bouton « Ouvrir bandcamp.com » de la boîte de connexion.
const BANDCAMP_LOGIN_URL: &str = "https://bandcamp.com/login";

/// Widgets de la boîte de connexion : construits par `build_login_dialog`, câblés par `make_login_*` et `wire_login_*`.
#[derive(Clone)]
struct LoginDialog {
    win: adw::Window,
    open_btn: gtk::Button,
    cookie_row: adw::PasswordEntryRow,
    ephemeral: adw::SwitchRow,
    /// Message d'erreur sous les champs (masqué tant qu'il n'y a rien à dire).
    error: gtk::Label,
    cancel_btn: gtk::Button,
    login_btn: gtk::Button,
    spinner: gtk::Spinner,
}

/// Les trois étapes : ouvrir le site (bouton renvoyé), copier le cookie, le coller (champ renvoyé).
fn build_login_steps() -> (gtk::ListBox, gtk::Button, adw::PasswordEntryRow) {
    let open_btn = gtk::Button::with_label("Ouvrir bandcamp.com");
    open_btn.set_valign(gtk::Align::Center);
    let step1 = adw::ActionRow::builder().title("1. Connecte-toi à Bandcamp").subtitle("Dans ton navigateur habituel.").build();
    step1.add_suffix(&open_btn);
    let step2 = adw::ActionRow::builder()
        .title("2. Copie le cookie « identity »")
        .subtitle("Outils de développement (F12) → Stockage (Firefox) ou Application (Chromium) → Cookies → bandcamp.com.")
        .build();
    let cookie_row = adw::PasswordEntryRow::builder().title("3. Colle ici la valeur de « identity »").build();
    let steps = gtk::ListBox::new();
    steps.add_css_class("boxed-list");
    steps.set_selection_mode(gtk::SelectionMode::None);
    steps.append(&step1);
    steps.append(&step2);
    steps.append(&cookie_row);
    (steps, open_btn, cookie_row)
}

/// Option « Session éphémère » (interrupteur renvoyé).
fn build_login_options() -> (gtk::ListBox, adw::SwitchRow) {
    let ephemeral = adw::SwitchRow::builder()
        .title("Session éphémère")
        .subtitle("Ne rien enregistrer sur cet ordinateur : le cookie reste en mémoire et disparaît à la fermeture.")
        .build();
    let options = gtk::ListBox::new();
    options.add_css_class("boxed-list");
    options.set_selection_mode(gtk::SelectionMode::None);
    options.append(&ephemeral);
    (options, ephemeral)
}

/// Barre de titre : « Annuler », « Se connecter » et l'indicateur d'attente (masqué).
fn build_login_header() -> (adw::HeaderBar, gtk::Button, gtk::Button, gtk::Spinner) {
    let cancel_btn = gtk::Button::with_label("Annuler");
    let login_btn = gtk::Button::with_label("Se connecter");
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

/// Construit la fenêtre de connexion (aucun câblage).
fn build_login_dialog(window: &adw::ApplicationWindow) -> LoginDialog {
    let win = adw::Window::builder().transient_for(window).modal(true).title("Connexion à Bandcamp").default_width(460).build();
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

/// Affiche `msg` sous les champs de la boîte de connexion.
fn show_login_error(error: &gtk::Label, msg: &str) {
    error.set_label(msg);
    error.set_visible(true);
}

/// Vérification en cours (`true`) : champs et boutons figés, indicateur d'attente affiché, la boîte ne se ferme pas (`busy`).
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

/// Vérifie le cookie auprès de Bandcamp puis, si `persist`, l'enregistre (trousseau, sinon fichier : `stored_in_file` le dit).
/// Bloquant (réseau, D-Bus) : à appeler dans un thread de fond.
fn verify_cookie(id: String, persist: bool) -> Result<VerifiedAccount, String> {
    let (fan, _) = Account::new(&id).fan().map_err(|e| format!("Cookie refusé : {e:#}"))?;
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

/// Action « Se connecter » : lit le champ, vérifie le cookie dans un thread et, en cas de succès, envoie `Event::Account` et ferme la boîte.
fn make_login_submit(
    dlg: &LoginDialog,
    busy: &Rc<Cell<bool>>,
    set_busy: &Rc<dyn Fn(bool)>,
    ev_tx: async_channel::Sender<Event>,
) -> Rc<dyn Fn()> {
    let LoginDialog { win, cookie_row, ephemeral, error, .. } = dlg.clone();
    // Paramètres reçus par référence : on les possède avant la fermeture (`glib::clone!` clonerait la référence, voir `CLAUDE.md`).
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
            show_login_error(&error, "Colle d'abord la valeur du cookie « identity ».");
            return;
        }
        let persist = !ephemeral.is_active();
        error.set_visible(false);
        set_busy(true);
        // Réseau et trousseau (D-Bus : peut attendre un déverrouillage) : jamais dans le fil de l'interface.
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
                        show_login_error(&error, "La vérification a été interrompue.");
                        set_busy(false);
                    }
                }
            ),
        );
    })
}

/// Boutons de la boîte : « Se connecter » (et Entrée dans le champ), « Annuler », « Ouvrir bandcamp.com ».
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
                        show_login_error(&error, "Impossible d'ouvrir le navigateur : ouvre bandcamp.com toi-même.");
                    }
                }
            );
            gtk::UriLauncher::new(BANDCAMP_LOGIN_URL).launch(Some(&win), None::<&gtk::gio::Cancellable>, on_launched);
        }
    ));
}

/// Pas de fermeture pendant la vérification ; Échap ferme sinon.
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

/// Boîte de connexion par cookie `identity` (saisie masquée, option de session éphémère).
/// Le cookie est vérifié DANS la boîte (indicateur d'attente, erreur affichée sous les champs, saisie conservée) ; elle ne se
/// ferme qu'en cas de succès, et le compte revient alors par un `Event::Account`.
/// Identification par cookie uniquement : Bandcamp bloque le login par formulaire hors navigateur (reCAPTCHA Enterprise sur
/// /login_cb), donc on ne le propose pas.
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

/// Fenêtre « À propos ».
pub(crate) fn show_about(window: &adw::ApplicationWindow) {
    let about = adw::AboutWindow::builder()
        .transient_for(window)
        .modal(true)
        .application_name(APP_NAME)
        .application_icon(APP_ID)
        .version(env!("CARGO_PKG_VERSION"))
        .comments("Lecteur Bandcamp léger et natif pour Linux : collection, souhaits, playlists, exploration, mode hors ligne et MPRIS.")
        .license_type(gtk::License::Custom)
        .license("Licence 0BSD (BSD Zero Clause) : utilisation, copie, modification et redistribution libres, sans condition.")
        .build();
    about.present();
}

/// Raccourcis clavier de la fenêtre principale, par groupe : (touches, action).
/// À tenir d'accord avec `wire_shortcuts` et `wire_playback` (`wiring/shortcuts.rs`, `wiring/controls.rs`).
const SHORTCUTS: [(&str, &[(&str, &str)]); 2] = [
    (
        "Lecture",
        &[("Espace", "Lecture / pause"), ("Ctrl+S", "Lecture aléatoire"), ("Ctrl+R", "Répétition : désactivée / toute la file / morceau")],
    ),
    (
        "Navigation",
        &[
            ("Ctrl+1 … Ctrl+7", "Lecteur, Flux, Collection, Souhaits, Playlists, Téléchargés, Explorer"),
            ("Ctrl+F", "Rechercher dans l'onglet affiché"),
            ("Échap", "Vider la recherche et les filtres de l'onglet affiché"),
        ],
    ),
];

/// Fenêtre « Raccourcis clavier » : un groupe par thème, une ligne par raccourci (touches à droite, style `keycap` de `style.css`).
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
        .title("Raccourcis clavier")
        .search_enabled(false)
        .default_width(520)
        .default_height(480)
        .build();
    win.add(&page);
    win.present();
}
