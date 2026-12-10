//! Search text: `fold` (lowercase, accents removed) and `words_match` (every word of a query is present). Shared by the
//! account lists, search, tags, downloaded albums and the Explorer; depends on no other module of the app.
//! Also the duration format (`fmt_duration`), common to the terminal client and the interface.

/// "Search" text: lowercase and accent-free (“BÄRLIN” → “barlin”, “numéro” → “numero”).
pub fn fold(s: &str) -> String {
    use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
    if s.is_ascii() {
        return s.to_ascii_lowercase(); // common case: no accents to remove and no Unicode normalization needed
    }
    s.nfd().filter(|c| !is_combining_mark(*c)).collect::<String>().to_lowercase()
}

/// True if `folded_hay` contains every word of `folded_query` (both already passed through `fold`);
/// an empty query matches everything.
pub fn words_match(folded_hay: &str, folded_query: &str) -> bool {
    folded_query.split_whitespace().all(|w| folded_hay.contains(w))
}

/// Duration in seconds → “m:ss” (a negative value is clamped to 0).
pub fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_in_minutes_and_seconds() {
        assert_eq!(fmt_duration(0.0), "0:00");
        assert_eq!(fmt_duration(59.9), "0:59");
        assert_eq!(fmt_duration(61.0), "1:01");
        assert_eq!(fmt_duration(3725.0), "62:05");
        assert_eq!(fmt_duration(-4.0), "0:00");
    }

    #[test]
    fn fold_removes_accents_and_case() {
        assert_eq!(fold("BÄRLIN"), "barlin");
        assert_eq!(fold("Numéro 6 — Çà et là"), "numero 6 — ca et la");
        assert_eq!(fold("物の怪 (Mononoke)"), "物の怪 (mononoke)");
    }

    #[test]
    fn words_out_of_order_and_empty_query() {
        let hay = fold("Resurrection Song BÄRLIN");
        assert!(words_match(&hay, ""));
        assert!(words_match(&hay, "barlin resurrection"));
        assert!(words_match(&hay, "res song"));
        assert!(!words_match(&hay, "barlin xyz"));
    }
}
