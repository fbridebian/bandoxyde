//! `Mutex` locks: a single behavior when facing a poisoned lock (a thread panicked while holding it).

use std::sync::{Mutex, MutexGuard};

/// Takes the lock, even if it is poisoned.
///
/// A panicking thread must not disable rate limiting, the caches or the player: the data protected by
/// these locks are caches or counters, which every operation leaves valid, or atomically written files.
/// So the data is taken back as is, the poisoning is cleared (to report it only once) and it is logged
/// on stderr with the call site. To change the policy (ignore silently, or give up), it is here and nowhere else.
#[track_caller]
pub fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    let at = std::panic::Location::caller(); // outside the closure: `track_caller` does not propagate into it
    m.lock().unwrap_or_else(|poisoned| {
        crate::diag::report("lock", format_args!("poisoned ({at}): a thread panicked while holding it, data recovered"));
        m.clear_poison();
        poisoned.into_inner()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn recovery_after_poisoning_then_no_longer_reported() {
        let m = Arc::new(Mutex::new(1));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let mut g = m2.lock().unwrap();
            *g = 2;
            panic!("deliberate poisoning");
        })
        .join();
        assert!(m.is_poisoned());
        assert_eq!(*lock_or_recover(&m), 2);
        assert!(!m.is_poisoned());
        assert_eq!(*m.lock().unwrap(), 2);
    }
}
