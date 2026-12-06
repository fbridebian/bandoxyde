//! Petits widgets et icônes partagés : boutons à icône (ronds ou plats), cadre de liste, conteneur de page, icônes du thème (avec repli),
//! étiquette de temps, notification, feuille de style.

use crate::prelude::*;

/// Bouton rond, sans cadre, portant l'icône `icon`.
pub(crate) fn icon_button(icon: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.add_css_class("circular");
    b
}

/// Bouton plat (sans cadre, pas rond) portant l'icône `icon`, avec l'info-bulle `tip` : les boutons d'action des barres de page et des
/// lignes. Pour un bouton rond (barre de lecture), voir `icon_button`.
pub(crate) fn flat_icon_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.set_tooltip_text(Some(tip));
    b
}

/// Bouton plat (sans cadre) portant le libellé `label` : « Charger plus », « Changer… », « Se connecter ». Le centrage, la visibilité de départ et
/// l'info-bulle restent à l'appelant. Pour un bouton à icône, voir `flat_icon_button`.
pub(crate) fn flat_label_button(label: &str) -> gtk::Button {
    let b = gtk::Button::with_label(label);
    b.add_css_class("flat");
    b
}

/// Cadre d'une liste de page (Collection, Souhaits, Flux, Playlists) : fenêtre défilante qui prend la hauteur libre, avec le style `card`.
pub(crate) fn list_frame(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(child).build();
    scrolled.add_css_class("card");
    scrolled
}

/// Largeur maximale du contenu d'une page (voir `page_clamp`).
const PAGE_MAX_WIDTH: i32 = 720;

/// Conteneur du contenu d'un onglet : `child` centré, de largeur limitée à `PAGE_MAX_WIDTH`, avec des marges de 12 px. Commun à tous
/// les onglets, pour que leurs listes aient la même largeur de lecture.
pub(crate) fn page_clamp(child: &impl IsA<gtk::Widget>) -> adw::Clamp {
    adw::Clamp::builder().maximum_size(PAGE_MAX_WIDTH).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(child).build()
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

/// Icône de l'onglet « Flux » (voir `first_available_icon`).
pub(crate) fn feed_tab_icon() -> &'static str {
    first_available_icon(&["application-rss+xml-symbolic", "rss-symbolic", "view-list-bullet-symbolic"], "view-list-symbolic")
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

/// Pochette et textes d'une ligne de liste, vides : la pochette (48 px, icône d'attente) et `txt`, la boîte verticale qui contient le titre
/// et le sous-titre (petit et grisé). Base commune des lignes de Collection, d'Explorer et de Playlists : l'appelant les place dans sa ligne,
/// puis les remplit en parcourant `txt`.
pub(crate) fn row_text() -> (gtk::Image, gtk::Box) {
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
    (img, txt)
}

pub(crate) const PLACEHOLDER_ICON: &str = "audio-x-generic-symbolic";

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
