//! Petits éléments partagés : constantes, formats, boutons, état de session.

use crate::prelude::*;

/// Identifiant technique (D-Bus, MPRIS, nom du .desktop) : ne change pas avec le nom affiché.
pub(crate) const APP_ID: &str = "io.github.bandoxyde";
/// Nom officiel de l'application, affiché à l'utilisateur (fenêtre, MPRIS, lanceur).
pub(crate) const APP_NAME: &str = "Bandoxyde";

pub(crate) fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

pub(crate) fn micros(secs: f64) -> Time {
    Time::from_micros((secs * 1_000_000.0) as i64)
}

pub(crate) fn icon_button(icon: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.add_css_class("circular");
    b
}

pub(crate) fn volume_icon(v: f64) -> &'static str {
    if v <= 0.001 {
        "audio-volume-muted-symbolic"
    } else if v < 0.34 {
        "audio-volume-low-symbolic"
    } else if v < 0.67 {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

pub(crate) fn time_label(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("dim-label");
    l.add_css_class("caption");
    l.add_css_class("numeric");
    l.set_width_chars(5);
    l
}

/// Session Bandcamp courante (côté interface).
#[derive(Default)]
pub(crate) struct State {
    pub(crate) identity: RefCell<Option<String>>,
    pub(crate) fan: RefCell<Option<Fan>>,
}

pub(crate) const PLACEHOLDER_ICON: &str = "audio-x-generic-symbolic";

pub(crate) fn kind_label(k: &str) -> &'static str {
    match k {
        "t" => "morceau",
        _ => "album",
    }
}

/// Notification en TEXTE BRUT. Par défaut libadwaita lit le titre comme du balisage Pango : un message
/// contenant `&` ou `<` (une adresse avec `?a=1&b=2`, une erreur réseau…) s'afficherait alors vide.
pub(crate) fn toast(msg: &str) -> adw::Toast {
    adw::Toast::builder().title(msg).use_markup(false).build()
}
