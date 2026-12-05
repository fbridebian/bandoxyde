//! Travail de fond : `spawn_event`, `spawn_then` et `spawn_save` lancent un thread (réseau, disque, trousseau : jamais dans le fil GTK).

use crate::prelude::*;

/// Exécute `work` dans un thread de fond (réseau, disque, trousseau : jamais dans le fil GTK) puis envoie à l'interface
/// l'événement qu'il renvoie. Pour une tâche qui doit relâcher un verrou même en cas de panique, voir `DoneGuard`.
pub(crate) fn spawn_event(ev_tx: &async_channel::Sender<Event>, work: impl FnOnce() -> Event + Send + 'static) {
    let ev_tx = ev_tx.clone();
    thread::spawn(move || {
        let _ = ev_tx.send_blocking(work());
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

/// Exécute `work` (écriture d'un réglage dans la config…) dans un thread de fond, sans rien rapporter : un échec est ignoré, le
/// réglage sera réécrit au prochain changement. Le fil GTK ne touche pas au disque lui-même.
pub(crate) fn spawn_save(work: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
    thread::spawn(move || {
        let _ = work();
    });
}
