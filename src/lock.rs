//! Verrous `Mutex` : un seul comportement face à un verrou empoisonné (un thread a paniqué en le tenant).

use std::sync::{Mutex, MutexGuard};

/// Prend le verrou, même s'il est empoisonné.
///
/// Un thread qui panique ne doit désactiver ni la limitation de cadence, ni les caches, ni le lecteur : les données protégées par
/// ces verrous sont des caches ou des compteurs, que chaque opération laisse valides, ou des fichiers écrits de façon atomique.
/// On reprend donc les données telles quelles, on lève l'empoisonnement (pour ne le signaler qu'une fois) et on le journalise
/// sur stderr avec l'endroit de l'appel. Pour changer de politique (ignorer en silence, ou renoncer), c'est ici et nulle part ailleurs.
#[track_caller]
pub fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    let at = std::panic::Location::caller(); // hors de la fermeture : `track_caller` ne s'y propage pas
    m.lock().unwrap_or_else(|poisoned| {
        crate::diag::report("verrou", format_args!("empoisonné ({at}) : un thread a paniqué en le tenant, reprise des données"));
        m.clear_poison();
        poisoned.into_inner()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn reprise_apres_empoisonnement_puis_ne_le_signale_plus() {
        let m = Arc::new(Mutex::new(1));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let mut g = m2.lock().unwrap();
            *g = 2;
            panic!("empoisonnement volontaire");
        })
        .join();
        assert!(m.is_poisoned());
        assert_eq!(*lock_or_recover(&m), 2);
        assert!(!m.is_poisoned());
        assert_eq!(*m.lock().unwrap(), 2);
    }
}
