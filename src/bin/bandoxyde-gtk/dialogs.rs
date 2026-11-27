//! Boîtes de dialogue.

use crate::prelude::*;

/// Boîte de connexion par cookie `identity` (saisie masquée, option de session éphémère) ; le résultat revient par un `Event`.
pub(crate) fn show_login(window: &adw::ApplicationWindow, ev_tx: async_channel::Sender<Event>) {
    // Identification par cookie uniquement : Bandcamp bloque le login par formulaire hors
    // navigateur (reCAPTCHA Enterprise sur /login_cb), donc on ne le propose pas.
    let cookie_entry = gtk::PasswordEntry::builder().show_peek_icon(true).placeholder_text("Valeur du cookie « identity »").build();
    let cookie_hint = gtk::Label::builder()
        .label("Dans ton navigateur connecté à Bandcamp : outils de développement → Stockage (Firefox) ou Application (Chromium) → Cookies → bandcamp.com → copie la valeur de « identity ».")
        .wrap(true)
        .xalign(0.0)
        .build();
    cookie_hint.add_css_class("dim-label");
    cookie_hint.add_css_class("caption");

    let ephemeral = gtk::CheckButton::with_label("Ne pas enregistrer sur cet ordinateur (session éphémère)");
    ephemeral.set_tooltip_text(Some("Le cookie reste en mémoire pour cette session uniquement : rien n'est écrit sur disque."));

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&cookie_hint);
    content.append(&cookie_entry);
    content.append(&ephemeral);

    let dialog = adw::MessageDialog::builder()
        .transient_for(window)
        .heading("Connexion à Bandcamp")
        .body("Colle le cookie « identity » de ta session navigateur (Bandcamp bloque le formulaire hors navigateur).")
        .extra_child(&content)
        .build();
    dialog.add_responses(&[("cancel", "Annuler"), ("ok", "Se connecter")]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");
    dialog.connect_response(None, move |_, resp| {
        if resp != "ok" {
            return;
        }
        let persist = !ephemeral.is_active();
        let id = secrets::clean(&cookie_entry.text());
        if id.is_empty() {
            return;
        }
        spawn_event(&ev_tx, move || {
            let r = Account::new(&id).fan().map_err(|e| format!("Cookie refusé : {e:#}")).and_then(|(fan, _)| {
                if persist {
                    secrets::save(&id).map(|_| fan).map_err(err_text)
                } else {
                    Ok(fan)
                }
            });
            Event::Account(r.map(|fan| (fan, id, persist)))
        });
    });
    dialog.present();
}
