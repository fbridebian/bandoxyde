//! Interface GTK4 / libadwaita + MPRIS.
//!
//! Le `Player` (rodio) n'est pas `Send` : il vit dans un thread audio dédié.
//! L'UI lui envoie des `Cmd` et reçoit des `Event` via des canaux, ce qui
//! garde la fenêtre fluide pendant les téléchargements.
//! MPRIS (touches multimédia, applet du bureau) passe par la même boucle d'événements.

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

    // Pause imposée par un 429 : message dans l'interface (toast), depuis le thread qui a reçu l'erreur.
    {
        let ev_tx = ev_tx.clone();
        bandcamp::set_rate_limit_hook(move |wait| {
            let msg = if wait.as_secs() <= 60 {
                "Bandcamp limite les requêtes, nouvelle tentative dans 1 min".to_string()
            } else {
                format!("Bandcamp limite les requêtes, nouvelle tentative dans {} min", wait.as_secs().div_ceil(60))
            };
            let _ = ev_tx.try_send(Event::Error(msg));
        });
    }

    let covers = cover_cache::start_workers(&ev_tx);
    let ui = Ui::build(app, &cmd_tx, &ev_tx, covers, cfg);
    let act = Actions::new(&ui);

    // Câblage : chaque fonction relie un groupe de widgets à ses actions.
    (act.rebuild_playlists)(); // playlists locales de l'onglet Playlists lues depuis le disque dès le départ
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

    // Boucle d'événements : MPRIS (facultatif) puis tout ce que renvoient le thread audio et les tâches de fond.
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
    glib::set_application_name(APP_NAME); // nom affiché par le bureau (sélecteur de fenêtres, notifications…)
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| {
        gtk::Window::set_default_icon_name(APP_ID); // logo : data/io.github.bandoxyde.svg
        load_css(); // style.css
    });
    // Seule lecture de `config.json` de l'interface : ici, avant `app.run()` (aucune fenêtre ni boucle GTK n'existe encore). Les pages
    // reçoivent cette copie en paramètre ; plus aucune lecture de la config sur le fil GTK ensuite (voir `docs/INTERFACE-GTK.md`).
    let cfg = bandoxyde::config::load();
    app.connect_activate(move |app| build_ui(app, &cfg));
    app.run()
}
