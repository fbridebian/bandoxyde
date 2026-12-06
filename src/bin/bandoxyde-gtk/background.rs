//! Travail de fond : `spawn_event`, `spawn_events`, `spawn_guarded`, `spawn_then` et `spawn_save` lancent un thread (réseau, disque, trousseau : jamais
//! dans le fil GTK).

use crate::prelude::*;

/// Exécute `work` dans un thread de fond (réseau, disque, trousseau : jamais dans le fil GTK) puis envoie à l'interface
/// l'événement qu'il renvoie. Pour une tâche qui doit relâcher un verrou même en cas de panique, voir `DoneGuard`.
pub(crate) fn spawn_event(ev_tx: &async_channel::Sender<Event>, work: impl FnOnce() -> Event + Send + 'static) {
    let ev_tx = ev_tx.clone();
    thread::spawn(move || {
        let _ = ev_tx.send_blocking(work());
    });
}

/// Comme `spawn_event`, pour un travail qui envoie plusieurs événements (progression, puis résultat) : `work` reçoit l'émetteur et envoie
/// lui-même ce qu'il veut, par `send_blocking`. Il ne relâche aucun verrou logique : sinon, `spawn_guarded` ou `DoneGuard`.
pub(crate) fn spawn_events(ev_tx: &async_channel::Sender<Event>, work: impl FnOnce(&async_channel::Sender<Event>) + Send + 'static) {
    let ev_tx = ev_tx.clone();
    thread::spawn(move || work(&ev_tx));
}

/// Comme `spawn_event`, pour un thread qui relâche un verrou logique de l'interface (`syncing`, `loading`…) à la réception de l'événement
/// de fin : celui-ci part toujours, même si `work` panique (`DoneGuard`, avec `INTERNAL_ERROR` comme cause). `end` transforme le résultat
/// de `work` (ou cette erreur) en événement de fin. Les événements intermédiaires (progression) passent par un clone de `ev_tx` capturé
/// par `work`.
pub(crate) fn spawn_guarded<T: Send + 'static>(
    ev_tx: &async_channel::Sender<Event>,
    end: impl FnOnce(Result<T, String>) -> Event + Send + 'static,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) {
    let ev_tx = ev_tx.clone();
    thread::spawn(move || {
        let mut done = DoneGuard::new(&ev_tx, Err(INTERNAL_ERROR.to_string()), end);
        *done = work();
    });
}

/// Exécute `work` dans un thread de fond puis rend son résultat à `then`, sur le fil GTK : pour un résultat qui ne peut pas
/// voyager dans un `Event` parce que `then` capture des widgets ou une fermeture non `Send` (remplir un menu, fermer une boîte).
/// `then` reçoit `None` si le thread s'est arrêté sans résultat (panique). Quand un `Event` suffit, préfère `spawn_event`.
pub(crate) fn spawn_then<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(Option<T>) + 'static) {
    let (tx, rx) = async_channel::bounded(1);
    thread::spawn(move || {
        let _ = tx.send_blocking(work());
    });
    glib::spawn_future_local(async move {
        then(rx.recv().await.ok());
    });
}

/// Exécute `work` (écriture d'un réglage dans la config, pré-téléchargement facultatif…) dans un thread de fond, sans rien rapporter : un
/// échec est ignoré (un réglage sera réécrit au prochain changement ; un pré-téléchargement sera refait). Le fil GTK ne touche pas au disque lui-même.
pub(crate) fn spawn_save(work: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
    thread::spawn(move || {
        let _ = work();
    });
}
