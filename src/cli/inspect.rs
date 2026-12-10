//! Diagnostics: `bandoxyde info <url>` (info detected on a page) and `bandoxyde location <url>` (location read from the artist's page).

use anyhow::{bail, Result};
use bandoxyde::{bandcamp, locations, secrets};

/// Diagnostic of a page: detected info, `bandoxyde info <url>`.
pub(crate) fn info_cmd(url: &str) -> Result<()> {
    let identity = secrets::load();
    let (album, keys) = bandcamp::inspect(url, identity.as_deref())?;
    let i = &album.info;
    println!("Title    : {}\nArtist   : {}", i.title, i.artist);
    println!("Release  : {}", i.release.map(|r| r.long_date()).unwrap_or_else(|| "(not found)".into()));
    println!("Summary  : {}", i.meta_line());
    println!("Tags     : {}", if i.tags.is_empty() { "(none)".to_string() } else { i.tags.join(", ") });
    println!("Cover    : {}", i.art_url.as_deref().unwrap_or("(not found)"));
    println!(
        "About: {} characters · Credits: {} characters",
        i.about.as_deref().map_or(0, |s| s.chars().count()),
        i.credits.as_deref().map_or(0, |s| s.chars().count())
    );
    println!("Stream   : {} playable track(s), quality {}", album.tracks.len(), album.tracks[0].quality);
    println!("\nFields detected in the page:\n{keys}");
    Ok(())
}

/// Diagnostic of the location filter: location kept for the artist's page + raw markup excerpts.
pub(crate) fn location_cmd(url: &str) -> Result<()> {
    let Some(origin) = locations::artist_key(url) else { bail!("invalid address: {url}") };
    let html = bandcamp::fetch_page(&origin, None)?;
    println!("Page read   : {origin}");
    println!("Location kept: {}", locations::parse_location(&html).unwrap_or_else(|| "(none)".into()));
    for needle in ["band-name-location", "class=\"location"] {
        for (n, (i, _)) in html.match_indices(needle).take(3).enumerate() {
            let start = html[..i].char_indices().rev().nth(80).map_or(0, |(b, _)| b);
            let end = html[i..].char_indices().nth(300).map_or(html.len(), |(b, _)| i + b);
            println!("\n[{needle} #{}] …{}…", n + 1, html[start..end].replace('\n', " "));
        }
    }
    Ok(())
}
