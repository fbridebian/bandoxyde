//! Playback queue (Player tab): row of the current track, automatic scrolling to it,
//! “Save as local playlist” and “Clear the queue” buttons.

use crate::prelude::*;

/// Delay before measuring the row: the time for GTK to have allocated the list (new queue, tab change).
const SCROLL_DELAY: Duration = Duration::from_millis(60);
/// Margin left above or below the row once brought into view (pixels).
const SCROLL_MARGIN: f64 = 12.0;

/// Scrolls the Player tab to the current track if its row is not entirely visible.
/// No effect when the tab is not displayed or the row is hidden by the queue search.
pub(crate) fn scroll_to_current(ui: &Ui) {
    let Ui { queue: QueueView { rows, now_idx, list, .. }, .. } = ui.clone();
    glib::timeout_add_local_once(SCROLL_DELAY, move || {
        let Some(row) = rows.borrow().get(now_idx.get()).map(|(row, _)| row.clone()) else { return };
        if !row.is_mapped() {
            return;
        }
        let Some(scrolled) = list.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() else { return };
        // The scrolling content: child of the `Viewport` that `ScrolledWindow` adds around the page. Measuring relative to it
        // gives a position independent of the current scroll.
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

/// Back to the Player tab: the current track may have changed while it was hidden, we come back to it.
pub(crate) fn wire_queue_scroll(ui: &Ui) {
    let ui = ui.clone(); // owned value: `glib::clone!` does not apply to a reference
    ui.pages.view_stack.connect_visible_child_name_notify(glib::clone!(
        #[strong]
        ui,
        move |stack| {
            if stack.visible_child_name().as_deref() == Some(TAB_PLAYER) {
                scroll_to_current(&ui);
            }
        }
    ));
}

/// Greys out “Save” and “Clear” as long as the queue is empty. To call again after any change of the queue.
pub(crate) fn sync_queue_buttons(ui: &Ui) {
    let has_tracks = !ui.queue.tracks.borrow().is_empty();
    ui.queue.save_btn.set_sensitive(has_tracks);
    ui.queue.clear_btn.set_sensitive(has_tracks);
}

/// Bandcamp pages of the queue (albums, otherwise track pages), without duplicates and in order: what gets saved
/// in a local playlist.
/// An album loaded alone has no per-track `album_url`: it is then the displayed page (`current_page_url`) that designates it.
fn queue_page_urls(ui: &Ui) -> Vec<String> {
    let shown = ui.playback.current_page_url.borrow().clone();
    let mut seen: HashSet<String> = HashSet::new();
    let tracks = ui.queue.tracks.borrow();
    tracks
        .iter()
        .filter_map(|t| {
            t.album_url
                .clone()
                .filter(|u| bandcamp::is_https(u))
                .or_else(|| (!shown.is_empty()).then(|| shown.clone()))
                .or_else(|| t.url.clone().filter(|u| bandcamp::is_https(u)))
        })
        .filter(|u| bandcamp::page_kind(u).is_some() && seen.insert(u.clone()))
        .collect()
}

/// Clears the queue: stops playback (audio thread), removes the rows and resets the bottom bar.
fn clear_queue(ui: &Ui) {
    let Ui {
        covers,
        toasts,
        tx,
        queue: QueueView { list, rows, tracks, now_idx, search: queue_search, .. },
        playback: PlaybackState { cur_pos, playing, album_art, .. },
        ..
    } = ui;
    let PlayerBar { play_btn, now_title, now_sub, now_cover, progress, elapsed, total, .. } = ui.bar.as_ref();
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
    now_title.set_label("Nothing playing");
    now_sub.set_label("");
    covers.show(now_cover, None);
    progress.set_range(0.0, 1.0);
    progress.set_value(0.0);
    elapsed.set_label(&fmt_duration(0.0));
    total.set_label(&fmt_duration(0.0));
    queue_search.set_text("");
    sync_queue_buttons(ui);
    toasts.add_toast(toast("Queue cleared"));
}

/// “Save as local playlist” buttons (same popover as the header's “+”, for all the pages of the queue)
/// and “Clear the queue”.
pub(crate) fn wire_queue_tools(ui: &Ui) {
    let ui = ui.clone(); // owned value: `glib::clone!` does not apply to a reference
    ui.queue.save_btn.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |btn| {
            let urls = queue_page_urls(&ui);
            if urls.is_empty() {
                ui.toasts.add_toast(toast("No Bandcamp page to save from this queue."));
                return;
            }
            let label = format!("Queue · {} page(s)", urls.len());
            add_local_popover_multi(btn, urls, &label, ui.ev_tx.clone(), ui.state.clone()).popup();
        }
    ));
    ui.queue.clear_btn.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |_| clear_queue(&ui)
    ));
}
