//! Garde RAII des threads de fond : l'événement de fin part toujours, même si le thread panique.
//!
//! Sans elle, une panique avant l'envoi de l'événement de fin (`DownloadDone`, `BatchDone`, `SyncDone`, `Playlists`,
//! `TagsDone`, `LocationsDone`) laisserait l'interface bloquée jusqu'au redémarrage : les verrous `Ui::downloading`,
//! `ListView::syncing` et `BgRead::busy` ne sont relâchés que par ces événements.
//!
//! Usage : on crée la garde **dans le thread**, avec l'état « pessimiste » (échec) ; le chemin normal le remplace
//! (`*garde = résultat`), et la garde envoie l'événement correspondant quand elle est détruite (fin normale, `return`
//! anticipé ou panique).

use crate::prelude::*;
use std::ops::{Deref, DerefMut};

/// Cause affichée à l'utilisateur quand un thread de fond a paniqué (le détail est dans le terminal).
pub(crate) const INTERNAL_ERROR: &str = "erreur interne, voir le terminal";

pub(crate) struct DoneGuard<S> {
    ev_tx: async_channel::Sender<Event>,
    /// `None` seulement pendant `drop`.
    state: Option<S>,
    end: Option<Box<dyn FnOnce(S) -> Option<Event>>>,
}

impl<S> DoneGuard<S> {
    /// `state` : valeur envoyée si le thread s'arrête avant de la remplacer (typiquement une erreur). `end` la transforme
    /// en événement de fin, toujours envoyé à la destruction de la garde.
    pub(crate) fn new(ev_tx: &async_channel::Sender<Event>, state: S, end: impl FnOnce(S) -> Event + 'static) -> Self {
        Self { ev_tx: ev_tx.clone(), state: Some(state), end: Some(Box::new(move |s| Some(end(s)))) }
    }
}

impl DoneGuard<()> {
    /// Variante sans état : `end` n'est envoyé que si le thread panique (le chemin normal envoie ses propres événements).
    pub(crate) fn on_panic(ev_tx: &async_channel::Sender<Event>, end: impl FnOnce() -> Event + 'static) -> Self {
        Self { ev_tx: ev_tx.clone(), state: Some(()), end: Some(Box::new(move |()| thread::panicking().then(end))) }
    }
}

// `state` n'est `None` que pendant `drop` : personne ne peut déréférencer la garde à ce moment-là, l'invariant ne peut pas être violé.
#[allow(clippy::expect_used)]
impl<S> Deref for DoneGuard<S> {
    type Target = S;
    fn deref(&self) -> &S {
        self.state.as_ref().expect("état présent hors `drop`")
    }
}

#[allow(clippy::expect_used)] // même invariant que `Deref`
impl<S> DerefMut for DoneGuard<S> {
    fn deref_mut(&mut self) -> &mut S {
        self.state.as_mut().expect("état présent hors `drop`")
    }
}

impl<S> Drop for DoneGuard<S> {
    fn drop(&mut self) {
        if let (Some(state), Some(end)) = (self.state.take(), self.end.take()) {
            if let Some(ev) = end(state) {
                let _ = self.ev_tx.send_blocking(ev); // canal non borné : ne bloque pas ; fermé = application en cours d'arrêt
            }
        }
    }
}
