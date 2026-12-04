//! Texte de recherche : `fold` (minuscules et sans accents) et `words_match` (tous les mots d'une requête sont présents). Partagé par les
//! listes du compte, la recherche, les tags, les téléchargés et l'Explorer ; ne dépend d'aucun autre module de l'appli.

/// Texte "de recherche" : minuscules et sans accents (« BÄRLIN » → « barlin », « numéro » → « numero »).
pub fn fold(s: &str) -> String {
    use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
    if s.is_ascii() {
        return s.to_ascii_lowercase(); // cas courant : ni accents à retirer ni normalisation Unicode
    }
    s.nfd().filter(|c| !is_combining_mark(*c)).collect::<String>().to_lowercase()
}

/// Vrai si `folded_hay` contient chacun des mots de `folded_query` (les deux déjà passés par `fold`) ;
/// une requête vide correspond à tout.
pub fn words_match(folded_hay: &str, folded_query: &str) -> bool {
    folded_query.split_whitespace().all(|w| folded_hay.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_retire_accents_et_casse() {
        assert_eq!(fold("BÄRLIN"), "barlin");
        assert_eq!(fold("Numéro 6 — Çà et là"), "numero 6 — ca et la");
        assert_eq!(fold("物の怪 (Mononoke)"), "物の怪 (mononoke)");
    }

    #[test]
    fn mots_dans_le_desordre_et_requete_vide() {
        let hay = fold("Resurrection Song BÄRLIN");
        assert!(words_match(&hay, ""));
        assert!(words_match(&hay, "barlin resurrection"));
        assert!(words_match(&hay, "res song"));
        assert!(!words_match(&hay, "barlin xyz"));
    }
}
