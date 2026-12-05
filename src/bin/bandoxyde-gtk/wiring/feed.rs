//! Câblage de l'onglet Flux : menu et ▶ des lignes, clic sur une ligne, filtre, actualisation, « Charger plus » et lecture à la première
//! ouverture de l'onglet.

use crate::prelude::*;

/// Onglet Flux : tout est en lecture seule (rien n'est écrit sur le compte par le flux lui-même ; le menu des lignes garde ses actions
/// habituelles : lire, ajouter à la file ou à une playlist locale, souhaits, télécharger).
pub(crate) fn wire_feed(ui: &Ui, act: &Actions) {
    let Ui { feed_view, view_stack, .. } = ui.clone();
    let Actions { load_url, request_feed, .. } = act.clone();
    *feed_view.row_menu.borrow_mut() = Some(make_row_menu(ui, act));
    // ▶ : les histoires sont des albums ou des morceaux, jamais des artistes.
    let play_row: Rc<dyn Fn(ItemKind, String, String)> = Rc::new(glib::clone!(
        #[strong]
        load_url,
        move |_: ItemKind, url: String, _: String| load_url(url)
    ));
    *feed_view.play_row.borrow_mut() = Some(play_row);
    // Clic sur une ligne : lecture.
    feed_view.view.connect_activate(glib::clone!(
        #[strong]
        feed_view,
        #[strong]
        load_url,
        move |_, pos| {
            if let Some(url) = feed_view.url_at(pos) {
                load_url(url);
            }
        }
    ));
    for (filter, btn) in &feed_view.filter_btns {
        let filter = *filter;
        btn.connect_toggled(glib::clone!(
            #[strong]
            feed_view,
            move |b| {
                if b.is_active() {
                    feed_view.set_filter(filter);
                }
            }
        ));
    }
    feed_view.refresh_btn.connect_clicked(glib::clone!(
        #[strong]
        request_feed,
        move |_| request_feed(false)
    ));
    feed_view.more_btn.connect_clicked(glib::clone!(
        #[strong]
        request_feed,
        move |_| request_feed(true)
    ));
    // Première ouverture de l'onglet : lecture du flux. Sans session, `request_feed` ne fait rien (la page de connexion est affichée) ;
    // après une erreur, rouvrir l'onglet réessaie.
    view_stack.connect_visible_child_name_notify(glib::clone!(
        #[strong]
        feed_view,
        move |stack| {
            if stack.visible_child_name().is_some_and(|n| n.as_str() == "feed") && !feed_view.loaded.get() {
                request_feed(false);
            }
        }
    ));
}
