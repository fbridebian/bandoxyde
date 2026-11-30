//! File de lecture (onglet Lecteur) : ligne de la piste en cours, défilement automatique jusqu'à elle,
//! boutons « Enregistrer comme playlist locale » et « Vider la file ».

use crate::prelude::*;

/// Délai avant de mesurer la ligne : le temps que GTK ait alloué la liste (nouvelle file, changement d'onglet).
const SCROLL_DELAY: Duration = Duration::from_millis(60);
/// Marge laissée au-dessus ou au-dessous de la ligne une fois amenée dans la vue (pixels).
const SCROLL_MARGIN: f64 = 12.0;

/// Fait défiler l'onglet Lecteur jusqu'à la piste en cours si sa ligne n'est pas entièrement visible.
/// Sans effet quand l'onglet n'est pas affiché ou que la ligne est masquée par la recherche dans la file.
pub(crate) fn scroll_to_current(ui: &Ui) {
    let (rows, now_idx, list) = (ui.rows.clone(), ui.now_idx.clone(), ui.list.clone());
    glib::timeout_add_local_once(SCROLL_DELAY, move || {
        let Some(row) = rows.borrow().get(now_idx.get()).map(|(row, _)| row.clone()) else { return };
        if !row.is_mapped() {
            return;
        }
        let Some(scrolled) = list.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() else { return };
        // Le contenu défilant : enfant du `Viewport` que `ScrolledWindow` ajoute autour de la page. Mesurer par rapport à lui
        // donne une position indépendante du défilement actuel.
        let Some(content) = scrolled.child().and_downcast::<gtk::Viewport>().and_then(|v| v.child()) else { return };
        let Some(bounds) = row.compute_bounds(&content) else { return };
        let adj = scrolled.vadjustment();
        let (top, bottom) = (f64::from(bounds.y()), f64::from(bounds.y() + bounds.height()));
        if top < adj.value() {
            adj.set_value((top - SCROLL_MARGIN).max(0.0));
        } else if bottom > adj.value() + adj.page_size() {
            adj.set_value(bottom - adj.page_size() + SCROLL_MARGIN);
        }
    });
}

/// Retour sur l'onglet Lecteur : la piste en cours a pu changer pendant qu'il était caché, on y revient.
pub(crate) fn wire_queue_scroll(ui: &Ui) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    ui.view_stack.connect_visible_child_name_notify(glib::clone!(
        #[strong]
        ui,
        move |stack| {
            if stack.visible_child_name().as_deref() == Some("player") {
                scroll_to_current(&ui);
            }
        }
    ));
}

/// Grise « Enregistrer » et « Vider » tant que la file est vide. À rappeler après tout changement de la file.
pub(crate) fn sync_queue_buttons(ui: &Ui) {
    let has_tracks = !ui.tracks.borrow().is_empty();
    ui.queue_save_btn.set_sensitive(has_tracks);
    ui.queue_clear_btn.set_sensitive(has_tracks);
}

/// Pages Bandcamp de la file (albums, sinon pages de morceaux), sans doublon et dans l'ordre : ce qu'on enregistre
/// dans une playlist locale.
/// Un album chargé seul n'a pas d'`album_url` par piste : c'est alors la page affichée (`current_page_url`) qui le désigne.
fn queue_page_urls(ui: &Ui) -> Vec<String> {
    let shown = ui.current_page_url.borrow().clone();
    let mut seen: HashSet<String> = HashSet::new();
    let tracks = ui.tracks.borrow();
    tracks
        .iter()
        .filter_map(|t| {
            t.album_url
                .clone()
                .filter(|u| u.starts_with("https://"))
                .or_else(|| (!shown.is_empty()).then(|| shown.clone()))
                .or_else(|| t.url.clone().filter(|u| u.starts_with("https://")))
        })
        .filter(|u| local::page_kind(u).is_some() && seen.insert(u.clone()))
        .collect()
}

/// Vide la file : arrête la lecture (thread audio), retire les lignes et remet la barre du bas à zéro.
fn clear_queue(ui: &Ui) {
    let Ui {
        list,
        rows,
        tracks,
        now_idx,
        cur_pos,
        playing,
        play_btn,
        now_title,
        now_sub,
        now_cover,
        covers,
        progress,
        elapsed,
        total,
        album_art,
        queue_search,
        toasts,
        tx,
        ..
    } = ui;
    let _ = tx.send(Cmd::Clear);
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    rows.borrow_mut().clear();
    tracks.borrow_mut().clear();
    now_idx.set(0);
    cur_pos.set(0.0);
    playing.set(false);
    *album_art.borrow_mut() = None;
    play_btn.set_icon_name("media-playback-start-symbolic");
    now_title.set_label("Aucune lecture");
    now_sub.set_label("");
    covers.show(now_cover, None);
    progress.set_range(0.0, 1.0);
    progress.set_value(0.0);
    elapsed.set_label(&fmt_duration(0.0));
    total.set_label(&fmt_duration(0.0));
    queue_search.set_text("");
    sync_queue_buttons(ui);
    toasts.add_toast(toast("File vidée"));
}

/// Boutons « Enregistrer comme playlist locale » (même popover que le « + » de l'en-tête, pour toutes les pages de la file)
/// et « Vider la file ».
pub(crate) fn wire_queue_tools(ui: &Ui) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    ui.queue_save_btn.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |btn| {
            let urls = queue_page_urls(&ui);
            if urls.is_empty() {
                ui.toasts.add_toast(toast("Aucune page Bandcamp à enregistrer dans cette file."));
                return;
            }
            let label = format!("File de lecture · {} page(s)", urls.len());
            let pop = add_local_popover_multi(btn, urls, &label, ui.ev_tx.clone(), ui.state.clone());
            unparent_when_closed(&pop);
            pop.popup();
        }
    ));
    ui.queue_clear_btn.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |_| clear_queue(&ui)
    ));
}
