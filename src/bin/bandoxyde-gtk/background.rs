//! Background work: `spawn_event`, `spawn_events`, `spawn_guarded`, `spawn_then` and `spawn_save` start a thread (network, disk, keyring: never
//! in the GTK thread).

use crate::prelude::*;

/// Runs `work` in a background thread (network, disk, keyring: never in the GTK thread) then sends the event it returns
/// to the interface. For a task that must release a lock even on panic, see `DoneGuard`.
pub(crate) fn spawn_event(ev_tx: &async_channel::Sender<Event>, work: impl FnOnce() -> Event + Send + 'static) {
    let ev_tx = ev_tx.clone();
    thread::spawn(move || {
        let _ = ev_tx.send_blocking(work());
    });
}

/// Like `spawn_event`, for work that sends several events (progress, then result): `work` receives the sender and sends
/// what it wants itself, through `send_blocking`. It releases no logical lock: otherwise, `spawn_guarded` or `DoneGuard`.
pub(crate) fn spawn_events(ev_tx: &async_channel::Sender<Event>, work: impl FnOnce(&async_channel::Sender<Event>) + Send + 'static) {
    let ev_tx = ev_tx.clone();
    thread::spawn(move || work(&ev_tx));
}

/// Like `spawn_event`, for a thread that releases a logical lock of the interface (`syncing`, `loading`…) on receiving the end
/// event: it always goes out, even if `work` panics (`DoneGuard`, with `INTERNAL_ERROR` as the cause). `end` turns the result
/// of `work` (or this error) into the end event. Intermediate events (progress) go through a clone of `ev_tx` captured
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

/// Runs `work` in a background thread then hands its result to `then`, on the GTK thread: for a result that cannot
/// travel in an `Event` because `then` captures widgets or a non-`Send` closure (filling a menu, closing a dialog).
/// `then` receives `None` if the thread stopped with no result (panic). When an `Event` is enough, prefer `spawn_event`.
pub(crate) fn spawn_then<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(Option<T>) + 'static) {
    let (tx, rx) = async_channel::bounded(1);
    thread::spawn(move || {
        let _ = tx.send_blocking(work());
    });
    glib::spawn_future_local(async move {
        then(rx.recv().await.ok());
    });
}

/// Runs `work` (writing a setting to the config, optional pre-download…) in a background thread, reporting nothing: a
/// failure is ignored (a setting will be rewritten at the next change; a pre-download will be redone). The GTK thread never touches the disk itself.
pub(crate) fn spawn_save(work: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
    thread::spawn(move || {
        let _ = work();
    });
}
