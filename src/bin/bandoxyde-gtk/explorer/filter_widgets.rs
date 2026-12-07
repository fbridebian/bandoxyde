//! Widgets de l'onglet Explorer hors liste de résultats : zone de filtres du discover (`build_filter_widgets` : tri, période, tag, lieu et ses
//! suggestions, relance, ⤓), barre « Tout / Artistes / Albums / Morceaux » (`build_kind_bar`) et bouton ⤓ (`new_download_button`).

use crate::prelude::*;

/// Liste déroulante compacte (un `GtkDropDown`, pas un `AdwComboRow`) : plusieurs tiennent sur une seule ligne.
fn combo_of_labels(labels: &[&str]) -> gtk::DropDown {
    let model = gtk::StringList::new(labels);
    gtk::DropDown::builder().model(&model).hexpand(true).build()
}

/// Widgets de la zone de filtres du discover (tri / période, tag, lieu avec ses suggestions, relance).
pub(super) struct FilterWidgets {
    pub(super) filters: gtk::Box,
    pub(super) sort: gtk::DropDown,
    pub(super) time: gtk::DropDown,
    pub(super) tag: gtk::Entry,
    pub(super) loc: gtk::Entry,
    pub(super) loc_pop: gtk::Popover,
    pub(super) loc_list: gtk::ListBox,
    pub(super) refresh_btn: gtk::Button,
    /// ⤓ : télécharger les résultats affichés ; sur la ligne de ↻, tout à droite.
    pub(super) dl_btn: gtk::Button,
}

/// Bouton ⤓ des résultats de l'Explorer. Il prend l'espace libre de sa rangée et se cale à droite.
pub(super) fn new_download_button() -> gtk::Button {
    let btn = flat_icon_button(
        "folder-download-symbolic",
        "Télécharger en mp3 les albums et morceaux affichés (hors artistes), dans le dossier de téléchargement",
    );
    btn.set_hexpand(true);
    btn.set_halign(gtk::Align::End);
    btn
}

pub(super) fn build_filter_widgets() -> FilterWidgets {
    let sort = combo_of_labels(&SORTS.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    sort.set_tooltip_text(Some("Tri"));
    // Tri d'emblée : celui de `DEFAULT_SORT`, retrouvé par son slug (et non par son rang dans `SORTS`).
    sort.set_selected(SORTS.iter().position(|(slug, _)| *slug == DEFAULT_SORT).unwrap_or(0) as u32);
    let time = combo_of_labels(&TIME_WINDOWS.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    time.set_tooltip_text(Some("Période"));
    // Tri / période côte à côte sur une seule ligne, à largeur égale.
    let row1 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row1.set_homogeneous(true);
    row1.append(&sort);
    row1.append(&time);

    // Le texte d'exemple dit d'emblée que plusieurs tags sont possibles et comment les séparer.
    let tag = gtk::Entry::builder().placeholder_text("Tags : ambient, drone…").width_request(190).build();
    tag.set_tooltip_text(Some("Un ou plusieurs tags ou genres, séparés par des virgules (ex. dark ambient, drone)"));
    let loc = gtk::Entry::builder().placeholder_text("Lieu…").width_request(120).build();
    loc.set_tooltip_text(Some("Lieu : tape une ville et choisis une suggestion (Entrée = filtre sur le texte)"));
    let loc_list = gtk::ListBox::new();
    loc_list.set_selection_mode(gtk::SelectionMode::None);
    loc_list.set_activate_on_single_click(true);
    loc_list.set_width_request(240);
    // autohide désactivé : le champ garde le focus pendant la frappe.
    let loc_pop = gtk::Popover::builder().autohide(false).has_arrow(false).position(gtk::PositionType::Bottom).child(&loc_list).build();
    loc_pop.set_parent(&loc);
    loc.connect_destroy({
        let pop = loc_pop.clone();
        move |_| pop.unparent()
    });
    // Échap ferme les suggestions.
    let esc = gtk::EventControllerKey::new();
    esc.connect_key_pressed({
        let pop = loc_pop.clone();
        move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape && pop.is_visible() {
                pop.popdown();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    });
    loc.add_controller(esc);
    let refresh_btn = flat_icon_button("view-refresh-symbolic", "Relancer la recherche discover");
    let dl_btn = new_download_button();
    let row2 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row2.append(&tag);
    row2.append(&loc);
    row2.append(&refresh_btn);
    row2.append(&dl_btn);
    let filters = gtk::Box::new(gtk::Orientation::Vertical, 6);
    filters.append(&row1);
    filters.append(&row2);
    FilterWidgets { filters, sort, time, tag, loc, loc_pop, loc_list, refresh_btn, dl_btn }
}

/// Barre « Tout / Artistes / Albums / Morceaux » (liée, masquée par défaut) et ses boutons, avec leur genre.
pub(super) fn build_kind_bar() -> (gtk::Box, Vec<(Option<ItemKind>, gtk::ToggleButton)>) {
    let all_btn = gtk::ToggleButton::builder().label("Tout").active(true).build();
    let artists_btn = gtk::ToggleButton::with_label("Artistes");
    let albums_btn = gtk::ToggleButton::with_label("Albums");
    let tracks_btn = gtk::ToggleButton::with_label("Morceaux");
    artists_btn.set_group(Some(&all_btn));
    albums_btn.set_group(Some(&all_btn));
    tracks_btn.set_group(Some(&all_btn));
    let kind_bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    kind_bar.add_css_class("linked");
    kind_bar.set_halign(gtk::Align::Start);
    kind_bar.set_visible(false);
    kind_bar.append(&all_btn);
    kind_bar.append(&artists_btn);
    kind_bar.append(&albums_btn);
    kind_bar.append(&tracks_btn);
    let kind_btns = vec![
        (None, all_btn),
        (Some(ItemKind::Artist), artists_btn),
        (Some(ItemKind::Album), albums_btn),
        (Some(ItemKind::Track), tracks_btn),
    ];
    (kind_bar, kind_btns)
}
