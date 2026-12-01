//! Petits éléments partagés : constantes, formats, boutons, état de session.

use crate::prelude::*;

/// Identifiant technique (D-Bus, MPRIS, nom du .desktop) : ne change pas avec le nom affiché.
pub(crate) const APP_ID: &str = "io.github.bandoxyde";
/// Nom officiel de l'application, affiché à l'utilisateur (fenêtre, MPRIS, lanceur).
pub(crate) const APP_NAME: &str = "Bandoxyde";

/// Durée en secondes → « m:ss » (une valeur négative est ramenée à 0).
pub(crate) fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Taille en octets → texte lisible, en unités décimales avec virgule : « 800 o », « 54,3 Mo », « 3,2 Go ».
pub(crate) fn fmt_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["ko", "Mo", "Go", "To"];
    if bytes < 1000 {
        return format!("{bytes} o");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    let number = if value < 100.0 { format!("{value:.1}").replace('.', ",") } else { format!("{value:.0}") };
    format!("{number} {}", UNITS.get(unit).copied().unwrap_or("To"))
}

/// Secondes → `Time` MPRIS (microsecondes).
pub(crate) fn micros(secs: f64) -> Time {
    Time::from_micros((secs * 1_000_000.0) as i64)
}

/// Bouton rond, sans cadre, portant l'icône `icon`.
pub(crate) fn icon_button(icon: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.add_css_class("circular");
    b
}

/// Premier nom d'icône de `candidates` présent dans le thème courant, sinon `fallback`.
/// Les noms d'icônes standards varient d'un thème à l'autre (ex. `media-playlist-symbolic` n'existe pas dans
/// Adwaita, d'où une icône « image manquante » dans l'onglet) : on essaie plusieurs noms au lieu d'en supposer un.
pub(crate) fn first_available_icon(candidates: &[&'static str], fallback: &'static str) -> &'static str {
    let Some(theme) = gtk::gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d)) else {
        return fallback;
    };
    candidates.iter().copied().find(|name| theme.has_icon(name)).unwrap_or(fallback)
}

/// Icône de l'onglet « Playlists » (voir `first_available_icon`).
pub(crate) fn playlists_tab_icon() -> &'static str {
    first_available_icon(
        &[
            "media-playlist-symbolic",             // Papirus, certains thèmes GNOME/KDE
            "playlist-symbolic",                   // Adwaita récent
            "media-playlist-consecutive-symbolic", // Adwaita (lecture consécutive)
            "view-list-bullet-symbolic",
            "view-list-ordered-symbolic",
        ],
        "view-list-symbolic",
    )
}

/// Icône de l'onglet « Collection » : `folder-music-symbolic` est absent des thèmes plus anciens.
pub(crate) fn collection_tab_icon() -> &'static str {
    first_available_icon(&["folder-music-symbolic", "emblem-music-symbolic", "audio-x-generic-symbolic"], "folder-symbolic")
}

/// Nom de l'icône de volume (muet, bas, moyen, haut) pour un volume `v` compris entre 0 et 1.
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

/// Étiquette de temps (écoulé / total) : discrète, chiffres de largeur fixe, 5 caractères de large.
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

/// Cookie d'identité du compte connecté (`None` hors connexion), copié pour être emporté dans un thread de fond.
pub(crate) fn identity(state: &State) -> Option<String> {
    state.identity.borrow().clone()
}

pub(crate) const PLACEHOLDER_ICON: &str = "audio-x-generic-symbolic";

/// Texte d'erreur affiché à l'utilisateur : le message et sa chaîne de causes (`{e:#}`). S'emploie tel quel : `.map_err(err_text)`.
pub(crate) fn err_text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// Exécute `work` dans un thread de fond (réseau, disque, trousseau : jamais dans le fil GTK) puis envoie à l'interface
/// l'événement qu'il renvoie. Pour une tâche qui doit relâcher un verrou même en cas de panique, voir `DoneGuard`.
pub(crate) fn spawn_event(ev_tx: &async_channel::Sender<Event>, work: impl FnOnce() -> Event + Send + 'static) {
    let ev_tx = ev_tx.clone();
    thread::spawn(move || {
        let _ = ev_tx.send_blocking(work());
    });
}

/// Exécute `work` dans un thread de fond puis rend son résultat à `then`, sur le fil GTK : pour un résultat qui ne peut pas
/// voyager dans un `Event` parce que `then` capture des widgets ou une fermeture non `Send` (remplir un menu, fermer une boîte).
/// `then` reçoit `None` si le thread s'est arrêté sans résultat (panique). Quand un `Event` suffit, préfère `spawn_event`.
pub(crate) fn spawn_then<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(Option<T>) + 'static) {
    let (tx, rx) = async_channel::bounded(1);
    thread::spawn(move || {
        let _ = tx.send_blocking(work());
    });
    glib::spawn_future_local(async move {
        then(rx.recv().await.ok());
    });
}

/// Exécute `work` (écriture d'un réglage dans la config…) dans un thread de fond, sans rien rapporter : un échec est ignoré, le
/// réglage sera réécrit au prochain changement. Le fil GTK ne touche pas au disque lui-même.
pub(crate) fn spawn_save(work: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
    thread::spawn(move || {
        let _ = work();
    });
}

/// Libellé d'un type d'élément de liste (`"t"` → « morceau », sinon « album »).
pub(crate) fn kind_label(k: &str) -> &'static str {
    match k {
        "t" => "morceau",
        _ => "album",
    }
}

/// Charge la feuille de style de l'appli (`style.css`, compilée dans le binaire) pour toutes les fenêtres.
pub(crate) fn load_css() {
    let Some(display) = gtk::gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

/// Notification en TEXTE BRUT. Par défaut libadwaita lit le titre comme du balisage Pango : un message
/// contenant `&` ou `<` (une adresse avec `?a=1&b=2`, une erreur réseau…) s'afficherait alors vide.
pub(crate) fn toast(msg: &str) -> adw::Toast {
    adw::Toast::builder().title(msg).use_markup(false).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_readable_with_a_decimal_comma() {
        assert_eq!(fmt_size(0), "0 o");
        assert_eq!(fmt_size(999), "999 o");
        assert_eq!(fmt_size(1_000), "1,0 ko");
        assert_eq!(fmt_size(812_345), "812 ko");
        assert_eq!(fmt_size(54_300_000), "54,3 Mo");
        assert_eq!(fmt_size(412_000_000), "412 Mo");
        assert_eq!(fmt_size(3_200_000_000), "3,2 Go");
        assert_eq!(fmt_size(999_990), "1,0 Mo"); // arrondi : pas de « 1000 ko »
        assert_eq!(fmt_size(u64::MAX), "18446744 To");
    }
}
