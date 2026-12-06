//! Barre du bas de la fenêtre : progression, morceau en cours (un clic ouvre l'onglet « Lecteur »), contrôles de lecture et volume.
//! `PlayerBar` est le seul champ de la barre dans `Ui` (`ui.bar`).

use crate::prelude::*;

/// Widgets de la barre du bas : progression, morceau en cours (un clic ouvre l'onglet « Lecteur »), contrôles de lecture et volume.
/// Un seul champ dans `Ui` (`ui.bar`).
#[derive(Clone)]
pub(crate) struct PlayerBar {
    pub(crate) elapsed: gtk::Label,
    pub(crate) total: gtk::Label,
    pub(crate) progress: gtk::Scale,
    pub(crate) now_title: gtk::Label,
    pub(crate) now_sub: gtk::Label,
    pub(crate) now_cover: gtk::Image,
    pub(crate) prev_btn: gtk::Button,
    pub(crate) play_btn: gtk::Button,
    pub(crate) next_btn: gtk::Button,
    pub(crate) shuffle_btn: gtk::ToggleButton,
    pub(crate) repeat_btn: gtk::ToggleButton,
    pub(crate) add_now_btn: gtk::Button,
    pub(crate) mute_btn: gtk::Button,
    pub(crate) volume: gtk::Scale,
}

/// Barre du bas telle que la construit `build_player_bar` : son conteneur et ses widgets.
pub(super) struct PlayerBarParts {
    pub(super) root: gtk::Box,
    pub(super) bar: PlayerBar,
}

pub(super) fn build_player_bar(view_stack: &adw::ViewStack) -> PlayerBarParts {
    let elapsed = time_label("0:00");
    let total = time_label("0:00");
    let progress = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 1.0);
    progress.set_draw_value(false);
    progress.set_hexpand(true);
    let progress_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    progress_row.append(&elapsed);
    progress_row.append(&progress);
    progress_row.append(&total);

    let now_title = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    now_title.add_css_class("heading");
    now_title.set_label("Aucune lecture");
    let now_sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    now_sub.add_css_class("dim-label");
    now_sub.add_css_class("caption");
    let now_cover = gtk::Image::from_icon_name(PLACEHOLDER_ICON);
    now_cover.set_pixel_size(40);
    let now_cover_frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    now_cover_frame.add_css_class("card");
    now_cover_frame.set_overflow(gtk::Overflow::Hidden);
    now_cover_frame.set_valign(gtk::Align::Center);
    now_cover_frame.append(&now_cover);
    let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
    labels.set_hexpand(true);
    labels.set_valign(gtk::Align::Center);
    labels.append(&now_title);
    labels.append(&now_sub);

    // Pochette + titre du morceau en cours : un clic ouvre l'onglet « Lecteur » (lecture en cours).
    let now_inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    now_inner.append(&now_cover_frame);
    now_inner.append(&labels);
    let now_btn = gtk::Button::new();
    now_btn.add_css_class("flat");
    now_btn.set_hexpand(true);
    now_btn.set_child(Some(&now_inner));
    now_btn.set_tooltip_text(Some("Afficher la lecture en cours"));
    now_btn.connect_clicked({
        let view_stack = view_stack.clone();
        move |_| view_stack.set_visible_child_name(TAB_PLAYER)
    });

    let prev_btn = icon_button("media-skip-backward-symbolic");
    let play_btn = icon_button("media-playback-start-symbolic");
    let next_btn = icon_button("media-skip-forward-symbolic");
    let shuffle_btn = gtk::ToggleButton::new();
    shuffle_btn.set_icon_name("media-playlist-shuffle-symbolic");
    shuffle_btn.add_css_class("flat");
    shuffle_btn.set_tooltip_text(Some("Lecture aléatoire (Ctrl+S)"));
    let repeat_btn = gtk::ToggleButton::new();
    repeat_btn.set_icon_name("media-playlist-repeat-symbolic");
    repeat_btn.add_css_class("flat");
    repeat_btn.set_tooltip_text(Some("Répéter : désactivé (Ctrl+R)"));
    let add_now_btn = icon_button("list-add-symbolic");
    add_now_btn.set_tooltip_text(Some("Ajouter le morceau en cours à une playlist locale"));
    let mute_btn = icon_button("audio-volume-high-symbolic");
    let volume = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.05);
    volume.set_value(1.0);
    volume.set_draw_value(false);
    volume.set_width_request(100);

    let controls_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    controls_row.append(&now_btn);
    controls_row.append(&prev_btn);
    controls_row.append(&play_btn);
    controls_row.append(&next_btn);
    controls_row.append(&shuffle_btn);
    controls_row.append(&repeat_btn);
    controls_row.append(&add_now_btn);
    controls_row.append(&mute_btn);
    controls_row.append(&volume);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
    root.set_margin_top(8);
    root.set_margin_bottom(8);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.append(&progress_row);
    root.append(&controls_row);
    PlayerBarParts {
        root,
        bar: PlayerBar {
            elapsed,
            total,
            progress,
            now_title,
            now_sub,
            now_cover,
            prev_btn,
            play_btn,
            next_btn,
            shuffle_btn,
            repeat_btn,
            add_now_btn,
            mute_btn,
            volume,
        },
    }
}
