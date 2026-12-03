//! Traces de diagnostic sur stderr.
//!
//! Convention : chaque message commence par son domaine entre crochets (`[audio]`, `[gapless]`, `[http]`, `[données]`, `[verrou]`…).
//! `BANDOXYDE_DEBUG` (n'importe quelle valeur) active les traces verbeuses : on les garde derrière `debug_enabled`. Un message qui
//! signale un vrai problème (donnée illisible, verrou empoisonné, service indisponible) s'affiche toujours.

use std::sync::OnceLock;

/// Vrai si `BANDOXYDE_DEBUG` est définie. La variable n'est lue qu'une fois, au premier appel.
pub fn debug_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("BANDOXYDE_DEBUG").is_some())
}
