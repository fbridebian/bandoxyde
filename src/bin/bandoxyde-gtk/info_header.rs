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
    /// ♥ : ajouter l'album affiché aux souhaits Bandcamp, ou l'en retirer s'il y est déjà (compte connecté).
    /// Premier de la rangée d'icônes, avant « + » et téléchargement.
    pub(crate) wish_btn: gtk::Button,
    /// Pastille « déjà possédé » (album présent dans la Collection) : prend la place du ♥, qui n'a plus de sens
    /// (les souhaits servent à lister des albums à acheter). Non cliquable ; masquée sinon.
    pub(crate) owned_icon: gtk::Image,
    /// Télécharger l'album affiché en mp3 (lecture hors ligne). Coche en couleur d'accent si l'album est déjà dans le
    /// dossier de téléchargement (voir `set_download_state`).
    pub(crate) dl_btn: gtk::Button,
}

/// Icône du cœur des souhaits (même famille partout : bouton de l'en-tête et onglet Souhaits).
/// Plein si l'album est dans les souhaits, sinon contour ; repli sur `emblem-favorite-symbolic` si le thème n'a pas les deux.
pub(crate) fn wish_icon(wished: bool) -> &'static str {
    if wished {
        first_available_icon(&["heart-filled-symbolic", "emblem-favorite-symbolic"], "emblem-favorite-symbolic")
    } else {
        first_available_icon(
            &["heart-outline-thick-symbolic", "heart-outline-symbolic", "emblem-favorite-symbolic"],
            "emblem-favorite-symbolic",
        )
    }
}

/// Icône « album déjà possédé » : celle de l'onglet Collection, pour que les deux se répondent ; distincte du ♥ (souhaits)
/// et de la coche du téléchargement.
pub(crate) fn owned_icon_name() -> &'static str {
    collection_tab_icon()
}

/// Info-bulles du ♥ : l'album n'est pas dans les souhaits (un clic l'y ajoute) / il y est (un clic l'en retire).
const WISH_ADD_TIP: &str = "Ajouter cet album aux souhaits Bandcamp";
const WISH_REMOVE_TIP: &str = "Retirer cet album des souhaits Bandcamp";

/// Aspect du ♥ : plein et en couleur d'accent si l'album est dans les souhaits (un clic l'en retire), sinon contour grisé.
pub(crate) fn set_wish_state(btn: &gtk::Button, wished: bool) {
    let name = wish_icon(wished);
    let tip = if wished { WISH_REMOVE_TIP } else { WISH_ADD_TIP };
    btn.set_icon_name(name);
    btn.set_tooltip_text(Some(tip));
    // Écart visible quel que soit le thème d'icônes : beaucoup de thèmes n'ont pas de cœur « contour », et le
    // repli `emblem-favorite-symbolic` serait alors le même dessin plein dans les deux états. Absent des
    // souhaits = grisé (atténué), présent = opaque et en couleur d'accent.
    btn.set_opacity(if wished { 1.0 } else { 0.45 });
    if wished {
        btn.add_css_class("accent");
    } else {
        btn.remove_css_class("accent");
    }
}

/// Info-bulle du bouton de téléchargement quand l'album n'est pas encore téléchargé.
const DOWNLOAD_TIP: &str = "Télécharger l'album en mp3 dans le dossier de téléchargement (lecture hors ligne)";

/// Aspect du bouton de téléchargement : flèche vers un dossier tant que l'album n'est pas téléchargé ; une fois
/// téléchargé (`downloaded_in` = son dossier), coche en couleur d'accent et info-bulle « Déjà téléchargé dans … ».
pub(crate) fn set_download_state(btn: &gtk::Button, downloaded_in: Option<&std::path::Path>) {
    match downloaded_in {
        Some(dir) => {
            btn.set_icon_name(first_available_icon(&["emblem-ok-symbolic", "object-select-symbolic"], "folder-download-symbolic"));
            btn.set_tooltip_text(Some(&format!("Déjà téléchargé dans {}", dir.display())));
            btn.add_css_class("accent");
        }
        None => {
            btn.set_icon_name("folder-download-symbolic");
            btn.set_tooltip_text(Some(DOWNLOAD_TIP));
            btn.remove_css_class("accent");
        }
    }
}

/// Remet le bouton de téléchargement de l'en-tête en phase avec les albums téléchargés (album affiché, dossier de téléchargement
/// actuel). Lit la copie en mémoire de l'onglet Téléchargés (`OfflineView::downloaded_dir`), pas le disque : cette fonction tourne sur
/// le fil GTK, à chaque `sync_header_buttons` (donc à chaque message de synchro).
fn refresh_download_btn(h: &AlbumHeader, current_page_url: &str, local: &OfflineView) {
    let dir = if current_page_url.is_empty() { None } else { local.downloaded_dir(current_page_url) };
    set_download_state(&h.dl_btn, dir.as_deref());
}

/// Remet le ♥ de l'en-tête en phase avec les souhaits et la collection (album affiché, listes chargées) :
/// - dans les souhaits : ♥ plein (un clic l'en retire) ;
/// - déjà dans la collection (et pas dans les souhaits) : plus de ♥, l'icône « possédé » à sa place ;
/// - sinon : ♥ contour grisé (un clic l'ajoute aux souhaits).
fn refresh_wish_btn(h: &AlbumHeader, current_page_url: &str, wish: &ListView, col: &ListView) {
    let known = !current_page_url.is_empty();
    let wished = known && wish.has_url(current_page_url);
    let owned = known && !wished && col.has_url(current_page_url);
    set_wish_state(&h.wish_btn, wished);
    h.wish_btn.set_visible(!owned);
    h.owned_icon.set_visible(owned);
}

/// **Point unique** pour l'état des boutons de l'en-tête (♥ / « possédé », « + », téléchargement) : sensibilité selon que
/// l'album affiché a une page Bandcamp (`ui.playback.current_page_url`), ♥ selon les souhaits et la collection, bouton de
/// téléchargement selon les albums téléchargés (copie en mémoire, voir `Event::OfflineAlbums`). À rappeler après tout changement d'album affiché, de liste (souhaits, collection) ou de
/// dossier de téléchargement ; ne règle jamais ces boutons à la main ailleurs.
pub(crate) fn sync_header_buttons(ui: &Ui) {
    let h = &ui.queue.album_header;
    let url = ui.playback.current_page_url.borrow();
    let has_page = !url.is_empty();
    h.add_btn.set_sensitive(has_page);
    h.dl_btn.set_sensitive(has_page);
    h.wish_btn.set_sensitive(has_page);
    refresh_wish_btn(h, &url, &ui.pages.wish_view, &ui.pages.col_view);
    refresh_download_btn(h, &url, &ui.pages.offline_view);
}

/// Étiquette de texte d'info (alignée à gauche, retour à la ligne) avec les classes CSS `classes`.
pub(crate) fn info_label(classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

/// Construit l'en-tête d'album : pochette, titre, artiste, date, tags, « À propos », crédits et boutons.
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
    // Le libellé d'un bouton ne passe pas à la ligne par défaut : sa largeur minimale est celle du nom entier,
    // et un nom d'artiste long (fenêtre de 620 px par défaut) élargit toute la page, d'où un défilement
    // horizontal. Le retour à la ligne rend le nom compressible. (`set_label` garde ce même libellé interne.)
    if let Some(label) = artist.child().and_downcast::<gtk::Label>() {
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_xalign(0.0);
    }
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

    let add_btn = flat_icon_button("list-add-symbolic", "Ajouter cet album à une playlist locale");
    add_btn.set_valign(gtk::Align::Start);
    add_btn.set_sensitive(false);
    let wish_btn = flat_icon_button(wish_icon(false), WISH_ADD_TIP);
    wish_btn.set_valign(gtk::Align::Start);
    wish_btn.set_sensitive(false);
    let owned_icon = gtk::Image::from_icon_name(owned_icon_name());
    owned_icon.set_size_request(34, 34); // même encombrement qu'un bouton plat : la rangée ne bouge pas
    owned_icon.set_valign(gtk::Align::Start);
    owned_icon.add_css_class("accent");
    owned_icon.set_tooltip_text(Some("Déjà dans ta collection"));
    owned_icon.set_visible(false);
    let dl_btn = flat_icon_button("folder-download-symbolic", DOWNLOAD_TIP);
    dl_btn.set_valign(gtk::Align::Start);
    dl_btn.set_sensitive(false);
    set_wish_state(&wish_btn, false);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    top.append(&frame);
    top.append(&texts);
    top.append(&wish_btn);
    top.append(&owned_icon);
    top.append(&add_btn);
    top.append(&dl_btn);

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
    AlbumHeader { root, cover, title, artist, meta, tags, link, about_list, about_row, about_text, add_btn, wish_btn, owned_icon, dl_btn }
}

/// Remplit l'en-tête avec `info` et l'affiche ; les champs absents sont masqués.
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
