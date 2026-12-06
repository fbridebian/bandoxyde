//! Petits éléments partagés : constantes, formats, état de session, texte d'erreur.

use crate::prelude::*;

/// Identifiant technique (D-Bus, MPRIS, nom du .desktop) : ne change pas avec le nom affiché.
pub(crate) const APP_ID: &str = "io.github.bandoxyde";

/// Nom officiel de l'application, affiché à l'utilisateur (fenêtre, MPRIS, lanceur).
pub(crate) const APP_NAME: &str = "Bandoxyde";

/// Taille en octets → texte lisible, en unités décimales avec virgule : « 800 o », « 54,3 Mo », « 3,2 Go ».
pub(crate) fn fmt_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["ko", "Mo", "Go", "To"];
    if bytes < 1000 {
        return format!("{bytes} o");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    let number = if value < 100.0 { format!("{value:.1}").replace('.', ",") } else { format!("{value:.0}") };
    format!("{number} {}", UNITS.get(unit).copied().unwrap_or("To"))
}

/// Secondes → `Time` MPRIS (microsecondes).
pub(crate) fn micros(secs: f64) -> Time {
    Time::from_micros((secs * 1_000_000.0) as i64)
}

/// Session Bandcamp courante (côté interface).
#[derive(Default)]
pub(crate) struct State {
    pub(crate) identity: RefCell<Option<String>>,
    pub(crate) fan: RefCell<Option<Fan>>,
}

/// Cookie d'identité du compte connecté (`None` hors connexion), copié pour être emporté dans un thread de fond.
pub(crate) fn identity(state: &State) -> Option<String> {
    state.identity.borrow().clone()
}

/// Cookie d'identité et fan du compte connecté (`None` hors connexion), copiés pour être emportés dans un thread de fond :
/// ce qu'il faut à toute requête authentifiée sur le compte.
pub(crate) fn session(state: &State) -> Option<(String, Fan)> {
    Some((identity(state)?, state.fan.borrow().clone()?))
}

/// Texte d'erreur affiché à l'utilisateur : le message et sa chaîne de causes (`{e:#}`). S'emploie tel quel : `.map_err(err_text)`.
pub(crate) fn err_text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_readable_with_a_decimal_comma() {
        assert_eq!(fmt_size(0), "0 o");
        assert_eq!(fmt_size(999), "999 o");
        assert_eq!(fmt_size(1_000), "1,0 ko");
        assert_eq!(fmt_size(812_345), "812 ko");
        assert_eq!(fmt_size(54_300_000), "54,3 Mo");
        assert_eq!(fmt_size(412_000_000), "412 Mo");
        assert_eq!(fmt_size(3_200_000_000), "3,2 Go");
        assert_eq!(fmt_size(999_990), "1,0 Mo"); // arrondi : pas de « 1000 ko »
        assert_eq!(fmt_size(u64::MAX), "18446744 To");
    }
}
