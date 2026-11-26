//! En-tête de l'onglet Lecteur : pochette, titre, artiste, date, tags, « À propos », actions.

use crate::prelude::*;

pub(crate) const COVER_SIZE: i32 = 200;

/// Bloc d'infos de l'onglet Lecteur : pochette, titre, artiste, date, tags, lien, « À propos ».
pub(crate) struct AlbumHeader {
    pub(crate) root: gtk::Box, // masqué tant qu'aucun album n'est chargé
    pub(crate) cover: gtk::Image,
    pub(crate) title: gtk::Label,
    /// Nom de l'artiste : cliquable -> onglet Explorer avec ses albums.
    pub(crate) artist: gtk::Button,
    pub(crate) meta: gtk::Label,
    pub(crate) tags: gtk::Label,
    pub(crate) link: gtk::Label,
    pub(crate) about_list: gtk::ListBox,
    pub(crate) about_row: adw::ExpanderRow,
    pub(crate) about_text: gtk::Label,
    /// « + » : ajouter l'album affiché à une playlist locale.
    pub(crate) add_btn: gtk::Button,
    /// ♥ : ajouter l'album affiché aux souhaits Bandcamp (compte connecté).
    pub(crate) wish_btn: gtk::Button,
    /// Télécharger l'album affiché en mp3 (lecture hors ligne).
    pub(crate) dl_btn: gtk::Button,
    /// Choisir le dossier de téléchargement mp3 par défaut (surcharge persistée).
    pub(crate) dir_btn: gtk::Button,
}

pub(crate) fn info_label(classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

pub(crate) fn build_album_header() -> AlbumHeader {
    let cover = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    cover.set_pixel_size(COVER_SIZE);
    let frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    frame.add_css_class("card");
    frame.set_overflow(gtk::Overflow::Hidden); // coins arrondis
    frame.set_valign(gtk::Align::Start);
    frame.append(&cover);

    let title = info_label(&["title-2"]);
    let artist = gtk::Button::with_label("");
    artist.add_css_class("title-4");
    artist.add_css_class("flat");
    artist.set_halign(gtk::Align::Start);
    artist.set_tooltip_text(Some("Voir les albums de cet artiste (onglet Explorer)"));
    let meta = info_label(&["dim-label"]);
    let tags = info_label(&["dim-label", "caption"]);
    let link = info_label(&[]); // lien texte : s'aligne avec les autres lignes
    link.set_margin_top(4);
    link.set_visible(false);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    texts.append(&title);
    texts.append(&artist);
    texts.append(&meta);
    texts.append(&tags);
    texts.append(&link);

    let add_btn = gtk::Button::from_icon_name("list-add-symbolic");
    add_btn.add_css_class("flat");
    add_btn.set_tooltip_text(Some("Ajouter cet album à une playlist locale"));
    add_btn.set_valign(gtk::Align::Start);
    add_btn.set_sensitive(false);
    let wish_btn = gtk::Button::from_icon_name(first_available_icon(&["emblem-favorite-symbolic", "starred-symbolic"], "starred-symbolic"));
    wish_btn.add_css_class("flat");
    wish_btn.set_tooltip_text(Some("Ajouter cet album aux souhaits Bandcamp"));
    wish_btn.set_valign(gtk::Align::Start);
    wish_btn.set_sensitive(false);
    let dl_btn = gtk::Button::from_icon_name("folder-download-symbolic");
    dl_btn.add_css_class("flat");
    dl_btn.set_tooltip_text(Some("Télécharger l'album en mp3 (lecture hors ligne)"));
    dl_btn.set_valign(gtk::Align::Start);
    dl_btn.set_sensitive(false);
    let dir_btn = gtk::Button::from_icon_name("folder-open-symbolic");
    dir_btn.add_css_class("flat");
    dir_btn.set_tooltip_text(Some("Choisir le dossier de téléchargement mp3 par défaut"));
    dir_btn.set_valign(gtk::Align::Start);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    top.append(&frame);
    top.append(&texts);
    top.append(&add_btn);
    top.append(&wish_btn);
    top.append(&dl_btn);
    top.append(&dir_btn);

    let about_text = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .margin_top(8)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let about_row = adw::ExpanderRow::builder().title("À propos").build();
    about_row.add_row(&about_text);
    let about_list = gtk::ListBox::new();
    about_list.add_css_class("boxed-list");
    about_list.set_selection_mode(gtk::SelectionMode::None);
    about_list.append(&about_row);
    about_list.set_visible(false);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 16);
    root.append(&top);
    root.append(&about_list);
    root.set_visible(false);
    AlbumHeader { root, cover, title, artist, meta, tags, link, about_list, about_row, about_text, add_btn, wish_btn, dl_btn, dir_btn }
}

pub(crate) fn set_album(h: &AlbumHeader, info: &AlbumInfo, covers: &CoverCache) {
    h.root.set_visible(true);
    let show = |l: &gtk::Label, text: &str| {
        l.set_label(text);
        l.set_visible(!text.is_empty());
    };
    show(&h.title, if info.title.is_empty() { "(sans titre)" } else { &info.title });
    h.artist.set_label(&info.artist);
    h.artist.set_visible(!info.artist.is_empty());
    show(&h.meta, &info.meta_line());
    show(&h.tags, &info.tags.join(" · "));
    covers.show(&h.cover, info.art_url.as_deref());
    if info.url.starts_with("https://") {
        let url = glib::markup_escape_text(&info.url);
        h.link.set_markup(&format!("<a href=\"{url}\">Ouvrir sur Bandcamp</a>"));
        h.link.set_visible(true);
    } else {
        h.link.set_visible(false);
    }
    let mut about = info.about.clone().unwrap_or_default();
    if let Some(c) = &info.credits {
        if !about.is_empty() {
            about.push_str("\n\n");
        }
        about.push_str("Crédits\n");
        about.push_str(c);
    }
    h.about_text.set_label(&about);
    h.about_list.set_visible(!about.is_empty());
    h.about_row.set_expanded(false);
}
