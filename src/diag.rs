//! Traces de diagnostic sur stderr.
//!
//! Convention : chaque message commence par son domaine entre crochets (`[audio]`, `[gapless]`, `[http]`, `[données]`, `[verrou]`…).
//! `BANDOXYDE_DEBUG` (n'importe quelle valeur) active les traces verbeuses : on les garde derrière `debug_enabled`. Un message qui
//! signale un vrai problème (donnée illisible, verrou empoisonné, service indisponible) s'affiche toujours.
//!
//! Le noyau n'écrit sur stderr que par `report` : le format (`[domaine] message`) et la destination se changent ici seulement.

use std::fmt::Arguments;
use std::sync::OnceLock;

/// Vrai si `BANDOXYDE_DEBUG` est définie. La variable n'est lue qu'une fois, au premier appel.
pub fn debug_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("BANDOXYDE_DEBUG").is_some())
}

/// Écrit une ligne de diagnostic sur stderr : `[domaine] message`. Seul point d'émission du noyau ; pour une trace verbeuse,
/// l'appelant garde l'appel derrière `debug_enabled`. Le message se passe par `format_args!(…)`.
pub fn report(domain: &str, message: Arguments) {
    eprintln!("[{domain}] {message}");
}
