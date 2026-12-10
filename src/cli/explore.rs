//! `bandoxyde search`, `bandoxyde artist` and `bandoxyde discover`: search and discovery on Bandcamp, and parsing of their arguments.

use anyhow::{bail, Result};
use bandoxyde::discover;

/// Splits the query from the optional genre filter (`a`, `t` or `b`) placed last:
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

/// Bandcamp global search: `bandoxyde search <text...> [a|t|b]`
/// (a = albums, t = tracks, b = artists; nothing = all).
pub(crate) fn search_cmd(args: &[String]) -> Result<()> {
    let (query, filter) = split_search_args(args);
    if query.trim().is_empty() {
        bail!("usage: bandoxyde search <text> [a|t|b]");
    }
    let hits = discover::search(query.trim(), filter)?;
    if hits.is_empty() {
        println!("(no results for “{query}”)");
        return Ok(());
    }
    println!("{} result(s) for “{query}”:", hits.len());
    for h in &hits {
        let band = if h.band.is_empty() { String::new() } else { format!(" — {}", h.band) };
        println!("- [{}] {}{}\n    {}", h.kind.label(), h.name, band, h.url);
    }
    Ok(())
}

/// An artist's albums and tracks: `bandoxyde artist <artist-url> [name]` (`#music-grid` of their page).
pub(crate) fn artist_cmd(args: &[String]) -> Result<()> {
    let Some(url) = args.first() else { bail!("usage: bandoxyde artist <artist-url> [name]") };
    let name = args.get(1).map(String::as_str).unwrap_or("");
    let hits = discover::artist_albums(url, name)?;
    if name.is_empty() {
        println!("{} release(s):", hits.len());
        if hits.is_empty() {
            println!("(nothing on the artist page: add the artist's name to also search by name)");
        }
    } else {
        println!("{} release(s) by “{}”:", hits.len(), name);
    }
    for h in &hits {
        println!("- [{}] {}\n    {}", h.kind.label(), h.name, h.url);
    }
    Ok(())
}

/// Options of `bandoxyde discover` after argument parsing.
struct DiscoverArgs {
    params: discover::DiscoverParams,
    loc: String,
    days: u32,
    raw: bool,
    legacy: bool,
}

/// Reads `[genre] [--sort new|top] [--tag x] [--loc text] [--days N] [--page N] [--raw] [--legacy]`.
/// A missing or invalid value gives the default value; an unknown argument is ignored; the first word without `--` is the
/// genre; `--loc` takes all the words up to the next `--`.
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
                // Only a slug of `SORTS` goes to the server; anything else keeps the default.
                if let Some((slug, _)) = args.get(i).and_then(|a| discover::SORTS.iter().find(|(slug, _)| slug == a)) {
                    p.sort = slug.to_string();
                }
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

/// Raw discover_web response of page `p.page`. The pages are reached by cursor: those before it are requested one by one.
fn raw_discover_page(p: &discover::DiscoverParams) -> Result<String> {
    let mut cursor = "*".to_string();
    for page in 0..p.page {
        let (_, next) = discover::discover_web(p, &cursor)?;
        let Some(next) = next else { bail!("no page {}: the last one is page {page}", p.page) };
        cursor = next;
    }
    discover::discover_web_raw(p, &cursor)
}

/// Bandcamp discover: `bandoxyde discover [genre] [--sort new|top] [--tag x] [--loc text] [--days N] [--page N] [--raw] [--legacy]`
/// (--raw: raw discover_web response; --legacy: old API only)
/// The --loc and --days filters are applied client-side (location_text / release date).
pub(crate) fn discover_cmd(args: &[String]) -> Result<()> {
    let DiscoverArgs { params: p, loc, days, raw, legacy } = parse_discover_args(args);
    if raw {
        // Raw discover_web response: used to check the real API format.
        println!("{}", raw_discover_page(&p)?);
        return Ok(());
    }
    let page = if legacy { discover::discover(&p)? } else { discover::discover_auto(&p)? };
    let now = bandoxyde::now_secs() as i64;
    let shown = page.items.iter().filter(|it| discover::item_matches(it, &loc, days, now)).collect::<Vec<_>>();
    println!(
        "Discover — genre “{}”, sort “{}”{}: {} shown of {} (page {})",
        p.genre,
        p.sort,
        if loc.is_empty() { String::new() } else { format!(", location “{loc}”") },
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
            extra.push(r.long_date());
        }
        let extra = if extra.is_empty() { String::new() } else { format!(" ({})", extra.join(", ")) };
        println!("- {} — {}{}\n    {}", it.title, it.artist, extra, it.url);
    }
    if p.page == 0 && page.total > page.items.len() as u64 {
        println!("(next page: --page 1)");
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
    fn search_with_genre_filter() {
        assert_eq!(split_search_args(&args(&["rock", "band", "a"])), ("rock band".to_string(), "a"));
        assert_eq!(split_search_args(&args(&["Noah", "b"])), ("Noah".to_string(), "b"));
        // Without a filter: everything is the query (an “a” in the middle is not one).
        assert_eq!(split_search_args(&args(&["a", "day", "in"])), ("a day in".to_string(), ""));
        // A single word that is a filter: empty query (the caller refuses).
        assert_eq!(split_search_args(&args(&["t"])), (String::new(), "t"));
    }

    #[test]
    fn discover_without_options() {
        let d = parse_discover_args(&[]);
        assert_eq!(d.params.genre, "all");
        assert!(d.loc.is_empty() && d.days == 0 && !d.raw && !d.legacy);
    }

    #[test]
    fn discover_all_options() {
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
    fn discover_unknown_sort_keeps_the_default() {
        let d = parse_discover_args(&args(&["--sort", "recent", "--legacy"]));
        assert_eq!(d.params.sort, discover::DEFAULT_SORT);
        // The refused value is consumed: it is not read as the genre.
        assert_eq!(d.params.genre, "all");
        assert!(d.legacy);
    }

    #[test]
    fn discover_missing_or_invalid_values() {
        // Missing value at the end of the line, invalid number: default values; an unknown argument is ignored;
        // only the first word is the genre.
        let d = parse_discover_args(&args(&["jazz", "blues", "--page", "x", "--unknown", "--legacy", "--sort"]));
        assert_eq!(d.params.genre, "jazz");
        assert_eq!(d.params.page, 0);
        assert_eq!(d.params.sort, "top");
        assert!(d.legacy && !d.raw);
    }
}
