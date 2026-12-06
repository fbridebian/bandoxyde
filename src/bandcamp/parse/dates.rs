//! Date de sortie d'un album : type `Release`, affichage en français et lecture des formats de Bandcamp (RFC 2822 abrégée, ISO).

use serde::{Deserialize, Serialize};

/// Date de sortie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub day: u32,
    pub month: u32,
    pub year: i32,
}

const MOIS: [&str; 12] =
    ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];

impl Release {
    /// « 8 mars 2024 »
    pub fn french(&self) -> String {
        let day = if self.day == 1 { "1er".to_string() } else { self.day.to_string() };
        // `month` peut venir d'un fichier de cache relu tel quel : jamais d'index direct.
        let month = MOIS.get(self.month.wrapping_sub(1) as usize).copied().unwrap_or("?");
        format!("{day} {month} {}", self.year)
    }
}

/// Lit « 08 Mar 2024 00:00:00 GMT » (format de Bandcamp) ou « 2024-03-08… » (ISO).
pub fn parse_release(s: &str) -> Option<Release> {
    let s = s.trim();
    let parts: Vec<&str> = s.split_whitespace().collect();
    let (day, month, year) = if parts.len() >= 3 && parts[0].chars().all(|c| c.is_ascii_digit()) {
        let month = match parts[1].get(..3)?.to_ascii_lowercase().as_str() {
            "jan" => 1,
            "feb" => 2,
            "mar" => 3,
            "apr" => 4,
            "may" => 5,
            "jun" => 6,
            "jul" => 7,
            "aug" => 8,
            "sep" => 9,
            "oct" => 10,
            "nov" => 11,
            "dec" => 12,
            _ => return None,
        };
        (parts[0].parse::<u32>().ok()?, month, parts[2].parse::<i32>().ok()?)
    } else if s.get(4..5) == Some("-") && s.get(7..8) == Some("-") {
        (s.get(8..10)?.parse().ok()?, s.get(5..7)?.parse().ok()?, s.get(..4)?.parse().ok()?)
    } else {
        return None;
    };
    ((1..=31).contains(&day) && (1..=12).contains(&month) && (1900..=2100).contains(&year)).then_some(Release { day, month, year })
}
