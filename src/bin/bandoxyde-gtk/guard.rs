//! RAII guard of the background threads: the end event is always sent, even if the thread panics.
//!
//! Without it, a panic before the end event is sent (`BatchDone`, `SyncDone`, `Playlists`,
//! `TagsDone`, `LocationsDone`) would leave the interface stuck until restart: the locks `ui.download.downloading`,
//! `ListView::syncing` and `BgRead::busy` are only released by these events.
//!
//! Usage: the guard is created **in the thread**, with the “pessimistic” (failure) state; the normal path replaces it
//! (`*guard = result`), and the guard sends the matching event when it is dropped (normal end, early `return`
//! or panic).

use crate::prelude::*;
use std::ops::{Deref, DerefMut};

/// Cause shown to the user when a background thread panicked (the detail is in the terminal).
pub(crate) const INTERNAL_ERROR: &str = "internal error, see the terminal";

pub(crate) struct DoneGuard<S> {
    ev_tx: async_channel::Sender<Event>,
    /// `None` only during `drop`.
    state: Option<S>,
    end: Option<Box<dyn FnOnce(S) -> Option<Event>>>,
}

impl<S> DoneGuard<S> {
    /// `state`: value sent if the thread stops before replacing it (typically an error). `end` turns it
    /// into the end event, always sent when the guard is dropped.
    pub(crate) fn new(ev_tx: &async_channel::Sender<Event>, state: S, end: impl FnOnce(S) -> Event + 'static) -> Self {
        Self { ev_tx: ev_tx.clone(), state: Some(state), end: Some(Box::new(move |s| Some(end(s)))) }
    }
}

impl DoneGuard<()> {
    /// Stateless variant: `end` is only sent if the thread panics (the normal path sends its own events).
    pub(crate) fn on_panic(ev_tx: &async_channel::Sender<Event>, end: impl FnOnce() -> Event + 'static) -> Self {
        Self { ev_tx: ev_tx.clone(), state: Some(()), end: Some(Box::new(move |()| thread::panicking().then(end))) }
    }
}

// `state` is only `None` during `drop`: nobody can dereference the guard at that moment, the invariant cannot be violated.
#[allow(clippy::expect_used)]
impl<S> Deref for DoneGuard<S> {
    type Target = S;
    fn deref(&self) -> &S {
        self.state.as_ref().expect("state present outside `drop`")
    }
}

#[allow(clippy::expect_used)] // same invariant as `Deref`
impl<S> DerefMut for DoneGuard<S> {
    fn deref_mut(&mut self) -> &mut S {
        self.state.as_mut().expect("state present outside `drop`")
    }
}

impl<S> Drop for DoneGuard<S> {
    fn drop(&mut self) {
        if let (Some(state), Some(end)) = (self.state.take(), self.end.take()) {
            if let Some(ev) = end(state) {
                let _ = self.ev_tx.send_blocking(ev); // unbounded channel: does not block; closed = application shutting down
            }
        }
    }
}
