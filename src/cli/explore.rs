//! `bandoxyde search`, `bandoxyde artist` et `bandoxyde discover` : recherche et découverte sur Bandcamp, et analyse de leurs arguments.

use anyhow::{bail, Result};
use bandoxyde::discover;

/// Sépare la requête du filtre de genre facultatif (`a`, `t` ou `b`) placé en dernier :
/// `["rock", "band", "a"]` donne (`"rock band"`, `"a"`).
fn split_search_args(args: &[String]) -> (String, &str) {
    let mut parts: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut filter = "";
    if let Some(last) = parts.last() {
        if matches!(*last, "a" | "t" | "b") {
            filter = last;
            parts.pop();
        }
    }
    (parts.join(" "), filter)
}

/// Recherche globale Bandcamp : `bandoxyde search <texte...> [a|t|b]`
/// (a = albums, t = morceaux, b = artistes ; rien = tout).
pub(crate) fn search_cmd(args: &[String]) -> Result<()> {
    let (query, filter) = split_search_args(args);
    if query.trim().is_empty() {
        bail!("usage : bandoxyde search <texte> [a|t|b]");
    }
    let hits = discover::search(query.trim(), filter)?;
    if hits.is_empty() {
        println!("(aucun résultat pour « {query} »)");
        return Ok(());
    }
    println!("{} résultat(s) pour « {query} » :", hits.len());
    for h in &hits {
        let band = if h.band.is_empty() { String::new() } else { format!(" — {}", h.band) };
        println!("- [{}] {}{}\n    {}", h.kind.label(), h.name, band, h.url);
    }
    Ok(())
}

/// Albums et morceaux d'un artiste : `bandoxyde artist <url-artiste> [nom]` (grille #music-grid de sa page).
pub(crate) fn artist_cmd(args: &[String]) -> Result<()> {
    let Some(url) = args.first() else { bail!("usage : bandoxyde artist <url-artiste> [nom]") };
    let name = args.get(1).map(String::as_str).unwrap_or("artiste");
    let hits = discover::artist_albums(url, name)?;
    println!("{} sortie(s) de « {} » :", hits.len(), name);
    for h in &hits {
        println!("- [{}] {}\n    {}", h.kind.label(), h.name, h.url);
    }
    Ok(())
}

/// Options de `bandoxyde discover` après analyse des arguments.
struct DiscoverArgs {
    params: discover::DiscoverParams,
    loc: String,
    days: u32,
    raw: bool,
    legacy: bool,
}

/// Lit `[genre] [--sort new|top] [--tag x] [--loc texte] [--days N] [--page N] [--raw] [--legacy]`.
/// Une valeur manquante ou invalide donne la valeur par défaut ; un argument inconnu est ignoré ; le premier mot sans `--` est le
/// genre ; `--loc` prend tous les mots jusqu'au prochain `--`.
fn parse_discover_args(args: &[String]) -> DiscoverArgs {
    let mut p = discover::DiscoverParams::default();
    let mut loc = String::new();
    let mut days: u32 = 0;
    let (mut raw, mut legacy) = (false, false);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--raw" => raw = true,
            "--legacy" => legacy = true,
            "--sort" => {
                i += 1;
                p.sort = args.get(i).cloned().unwrap_or_else(|| "top".into());
            }
            "--tag" => {
                i += 1;
                p.tag = args.get(i).cloned().unwrap_or_default();
            }
            "--page" => {
                i += 1;
                p.page = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "--days" => {
                i += 1;
                days = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "--loc" => {
                i += 1;
                let mut parts = vec![];
                while i < args.len() && !args[i].starts_with("--") {
                    parts.push(args[i].as_str());
                    i += 1;
                }
                loc = parts.join(" ");
                continue;
            }
            other if !other.starts_with("--") && p.genre == "all" => {
                p.genre = other.to_string();
            }
            _ => {}
        }
        i += 1;
    }
    DiscoverArgs { params: p, loc, days, raw, legacy }
}

/// Discover Bandcamp : `bandoxyde discover [genre] [--sort new|top] [--tag x] [--loc texte] [--days N] [--page N] [--raw] [--legacy]`
/// (--raw : réponse brute de discover_web ; --legacy : ancienne API seulement)
/// Les filtres --loc et --days sont appliqués côté client (location_text / date de sortie).
pub(crate) fn discover_cmd(args: &[String]) -> Result<()> {
    let DiscoverArgs { params: p, loc, days, raw, legacy } = parse_discover_args(args);
    if raw {
        // Réponse brute de discover_web : sert à vérifier le format réel de l'API.
        println!("{}", discover::discover_web_raw(&p, "*")?);
        return Ok(());
    }
    let page = if legacy { discover::discover(&p)? } else { discover::discover_auto(&p)? };
    let now = bandoxyde::now_secs() as i64;
    let shown = page.items.iter().filter(|it| discover::item_matches(it, &loc, days, now)).collect::<Vec<_>>();
    println!(
        "Discover — genre « {} », tri « {} »{} : {} affiché(s) sur {} (page {})",
        p.genre,
        p.sort,
        if loc.is_empty() { String::new() } else { format!(", lieu « {loc} »") },
        shown.len(),
        page.total,
        page.page
    );
    for it in shown {
        let mut extra = vec![];
        if let Some(l) = &it.location {
            extra.push(l.clone());
        }
        if let Some(r) = &it.released {
            extra.push(r.french());
        }
        let extra = if extra.is_empty() { String::new() } else { format!(" ({})", extra.join(", ")) };
        println!("- {} — {}{}\n    {}", it.title, it.artist, extra, it.url);
    }
    if p.page == 0 && page.total > page.items.len() as u64 {
        println!("(page suivante : --page 1)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn recherche_avec_filtre_de_genre() {
        assert_eq!(split_search_args(&args(&["rock", "band", "a"])), ("rock band".to_string(), "a"));
        assert_eq!(split_search_args(&args(&["Noah", "b"])), ("Noah".to_string(), "b"));
        // Sans filtre : tout est la requête (un « a » au milieu n'en est pas un).
        assert_eq!(split_search_args(&args(&["a", "day", "in"])), ("a day in".to_string(), ""));
        // Un seul mot qui est un filtre : requête vide (l'appelant refuse).
        assert_eq!(split_search_args(&args(&["t"])), (String::new(), "t"));
    }

    #[test]
    fn discover_sans_option() {
        let d = parse_discover_args(&[]);
        assert_eq!(d.params.genre, "all");
        assert!(d.loc.is_empty() && d.days == 0 && !d.raw && !d.legacy);
    }

    #[test]
    fn discover_toutes_les_options() {
        let list = ["rock", "--sort", "new", "--tag", "punk", "--loc", "Saint", "Étienne", "--days", "7", "--page", "2", "--raw"];
        let d = parse_discover_args(&args(&list));
        assert_eq!(d.params.genre, "rock");
        assert_eq!(d.params.sort, "new");
        assert_eq!(d.params.tag, "punk");
        assert_eq!(d.params.page, 2);
        assert_eq!(d.loc, "Saint Étienne");
        assert_eq!(d.days, 7);
        assert!(d.raw && !d.legacy);
    }

    #[test]
    fn discover_valeurs_manquantes_ou_invalides() {
        // Valeur absente en fin de ligne, nombre invalide : valeurs par défaut ; un argument inconnu est ignoré ;
        // seul le premier mot est le genre.
        let d = parse_discover_args(&args(&["jazz", "blues", "--page", "x", "--inconnu", "--legacy", "--sort"]));
        assert_eq!(d.params.genre, "jazz");
        assert_eq!(d.params.page, 0);
        assert_eq!(d.params.sort, "top");
        assert!(d.legacy && !d.raw);
    }
}
