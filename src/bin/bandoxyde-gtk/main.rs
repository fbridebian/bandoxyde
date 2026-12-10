//! Interface GTK4 / libadwaita + MPRIS.
//!
//! The `Player` (rodio) is not `Send`: it lives in a dedicated audio thread.
//! The UI sends it `Cmd`s and receives `Event`s through channels, which
//! keeps the window smooth during downloads.
//! MPRIS (media keys, desktop applet) goes through the same event loop.

mod actions;
mod audio;
mod background;
mod collection;
mod common;
mod cover_cache;
mod dialogs;
mod downloads;
mod events;
mod explorer;
mod feed_page;
mod guard;
mod handlers;
mod info_header;
mod list_menu;
mod local_playlists;
mod mpris;
mod offline_page;
mod playlists_page;
mod prelude;
mod queue;
mod tabs;
mod ui;
mod widgets;
mod wiring;

use crate::prelude::*;

fn build_ui(app: &adw::Application, cfg: &bandoxyde::config::Config) {
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (ev_tx, ev_rx) = async_channel::unbounded::<Event>();
    {
        let ev_tx = ev_tx.clone();
        thread::spawn(move || audio_thread(cmd_rx, ev_tx));
    }

    // Pause imposed by a 429: message in the interface (toast), from the thread that received the error.
    {
        let ev_tx = ev_tx.clone();
        bandcamp::set_rate_limit_hook(move |wait| {
            let msg = if wait.as_secs() <= 60 {
                "Bandcamp is limiting requests, retrying in 1 min".to_string()
            } else {
                format!("Bandcamp is limiting requests, retrying in {} min", wait.as_secs().div_ceil(60))
            };
            let _ = ev_tx.try_send(Event::Error(msg));
        });
    }

    let covers = cover_cache::start_workers(&ev_tx);
    let ui = Ui::build(app, &cmd_tx, &ev_tx, covers, cfg);
    let act = Actions::new(&ui);

    // Wiring: each function connects a group of widgets to its actions.
    (act.rebuild_playlists)(); // local playlists of the Playlists tab read from disk right at startup
    (act.rebuild_albums)();
    wiring::wire_lists(&ui, &act);
    wiring::wire_playlists(&ui, &act);
    wiring::wire_offline(&ui);
    wiring::wire_start_tab(&ui);
    wiring::wire_account(&ui);
    wiring::wire_menu(&ui);
    wiring::wire_playback(&ui);
    wiring::wire_shortcuts(&ui);
    wiring::wire_volume(&ui);
    wiring::wire_progress(&ui);
    wiring::wire_add_buttons(&ui);
    wiring::wire_queue_search(&ui);
    queue::wire_queue_scroll(&ui);
    queue::wire_queue_tools(&ui);
    wiring::wire_explorer(&ui, &act);
    wiring::wire_feed(&ui, &act);
    (act.request_discover)(0, false);
    wiring::wire_downloads(&ui);

    // Event loop: MPRIS (optional) then everything the audio thread and the background tasks send back.
    glib::spawn_future_local(glib::clone!(
        #[strong]
        ui,
        #[strong]
        act,
        async move {
            let mpris = mpris::setup(&ui).await;
            while let Ok(ev) = ev_rx.recv().await {
                handlers::handle_event(&ui, &act, &mpris, ev).await;
            }
        }
    ));

    ui.window.present();
}

fn main() -> glib::ExitCode {
    // The interface is English by design: adopt the C locale so that the strings provided by the
    // libraries (GTK, libadwaita: the About window's “Details”, “Legal”…) are not translated by the system.
    std::env::set_var("LC_ALL", "C");
    glib::set_application_name(APP_NAME); // name displayed by the desktop (window switcher, notifications…)
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| {
        gtk::Window::set_default_icon_name(APP_ID); // logo : data/io.github.bandoxyde.svg
        load_css(); // style.css
    });
    // Only read of the interface's `config.json`: here, before `app.run()` (no window or GTK loop exists yet). The pages
    // receive this copy as a parameter; no more config reads on the GTK thread afterwards (see `docs/INTERFACE-GTK.md`).
    let cfg = bandoxyde::config::load();
    app.connect_activate(move |app| build_ui(app, &cfg));
    app.run()
}
