//! Lecture des options des sous-commandes (`--force`, `--count N`…) : fonctions pures, testables sans réseau ni terminal.

use std::str::FromStr;

/// Vrai si l'une des options `names` figure dans les arguments : `has_flag(&args, &["--debug"])`.
pub(crate) fn has_flag(args: &[String], names: &[&str]) -> bool {
    args.iter().any(|a| names.contains(&a.as_str()))
}

/// Valeur qui suit la première des options `names` rencontrée (`--count 20`), lue comme un nombre. `None` si l'option manque, n'a pas de
/// valeur ou si la valeur n'est pas valide : l'appelant applique alors son défaut.
pub(crate) fn flag_number<T: FromStr>(args: &[String], names: &[&str]) -> Option<T> {
    let i = args.iter().position(|a| names.contains(&a.as_str()))?;
    args.get(i + 1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn flag_present_ou_absent() {
        let a = args(&["login", "--force"]);
        assert!(has_flag(&a, &["--force"]));
        assert!(has_flag(&a, &["--debug", "--force"]));
        assert!(!has_flag(&a, &["--debug"]));
        assert!(!has_flag(&[], &["--force"]));
    }

    #[test]
    fn nombre_apres_l_option() {
        let a = args(&["account", "--debug", "--count", "20"]);
        assert_eq!(flag_number::<u32>(&a, &["--count"]), Some(20));
        // Plusieurs noms possibles : le premier rencontré gagne.
        let b = args(&["offline", "--count", "7", "--max", "9"]);
        assert_eq!(flag_number::<usize>(&b, &["--max", "--count"]), Some(7));
        assert_eq!(flag_number::<usize>(&b, &["--max"]), Some(9));
    }

    #[test]
    fn nombre_absent_ou_invalide() {
        assert_eq!(flag_number::<u32>(&args(&["account"]), &["--count"]), None);
        // Option en dernière position : pas de valeur.
        assert_eq!(flag_number::<u32>(&args(&["account", "--count"]), &["--count"]), None);
        assert_eq!(flag_number::<u32>(&args(&["account", "--count", "beaucoup"]), &["--count"]), None);
        assert_eq!(flag_number::<u32>(&args(&["account", "--count", "-3"]), &["--count"]), None);
    }
}
