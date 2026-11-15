//! Interface GTK4 / libadwaita + MPRIS.
//!
//! Le `Player` (rodio) n'est pas `Send` : il vit dans un thread audio dédié.
//! L'UI lui envoie des `Cmd` et reçoit des `Event` via des canaux, ce qui
//! garde la fenêtre fluide pendant les téléchargements.
//! MPRIS (touches multimédia, applet du bureau) passe par la même boucle d'événements.

mod actions;
mod audio;
mod collection;
mod common;
mod cover_cache;
mod dialogs;
mod events;
mod explorer;
mod handlers;
mod info_header;
mod local_page;
mod mpris;
mod playlists_page;
mod prelude;
mod ui;
mod wiring;

use crate::prelude::*;

fn build_ui(app: &adw::Application) {
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (ev_tx, ev_rx) = async_channel::unbounded::<Event>();
    {
        let ev_tx = ev_tx.clone();
        thread::spawn(move || audio_thread(cmd_rx, ev_tx));
    }

    let covers = cover_cache::start_workers(&ev_tx);
    let ui = Ui::build(app, &cmd_tx, &ev_tx, covers);
    let act = Actions::new(&ui);

    // Câblage : chaque fonction relie un groupe de widgets à ses actions.
    (act.rebuild_local)(); // onglet Local rempli depuis le disque dès le départ
    wiring::wire_header(&ui, &act);
    wiring::wire_local(&ui);
    wiring::wire_lists(&ui, &act);
    wiring::wire_playlists(&ui, &act);
    wiring::wire_account(&ui);
    wiring::wire_playback(&ui);
    wiring::wire_volume(&ui);
    wiring::wire_progress(&ui);
    wiring::wire_add_buttons(&ui);
    wiring::wire_queue_search(&ui);
    wiring::wire_explorer(&ui, &act);
    (act.request_discover)(0, false);
    wiring::wire_downloads(&ui);

    // Boucle d'événements : MPRIS (facultatif) puis tout ce que renvoient le thread audio et les tâches de fond.
    glib::spawn_future_local({
        let (ui, act) = (ui.clone(), act.clone());
        async move {
            let mpris = mpris::setup(&ui).await;
            while let Ok(ev) = ev_rx.recv().await {
                handlers::handle_event(&ui, &act, &mpris, ev).await;
            }
        }
    });

    ui.window.present();
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run()
}
