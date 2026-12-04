//! Diagnostics : `bandoxyde info <url>` (infos détectées sur une page) et `bandoxyde location <url>` (lieu lu sur la page de l'artiste).

use anyhow::{bail, Result};
use bandoxyde::{bandcamp, locations, secrets};

/// Diagnostic d'une page : infos détectées, `bandoxyde info <url>`.
pub(crate) fn info_cmd(url: &str) -> Result<()> {
    let identity = secrets::load();
    let (album, keys) = bandcamp::inspect(url, identity.as_deref())?;
    let i = &album.info;
    println!("Titre    : {}\nArtiste  : {}", i.title, i.artist);
    println!("Sortie   : {}", i.release.map(|r| r.french()).unwrap_or_else(|| "(non trouvée)".into()));
    println!("Résumé   : {}", i.meta_line());
    println!("Tags     : {}", if i.tags.is_empty() { "(aucun)".to_string() } else { i.tags.join(", ") });
    println!("Pochette : {}", i.art_url.as_deref().unwrap_or("(non trouvée)"));
    println!(
        "À propos : {} caractères · Crédits : {} caractères",
        i.about.as_deref().map_or(0, |s| s.chars().count()),
        i.credits.as_deref().map_or(0, |s| s.chars().count())
    );
    println!("Flux     : {} piste(s) écoutable(s), qualité {}", album.tracks.len(), album.tracks[0].quality);
    println!("\nChamps détectés dans la page :\n{keys}");
    Ok(())
}

/// Diagnostic du filtre par lieu : lieu retenu pour la page de l'artiste + extraits bruts du balisage.
pub(crate) fn location_cmd(url: &str) -> Result<()> {
    let Some(origin) = locations::artist_key(url) else { bail!("adresse invalide : {url}") };
    let html = bandcamp::fetch_page(&origin, None)?;
    println!("Page lue    : {origin}");
    println!("Lieu retenu : {}", locations::parse_location(&html).unwrap_or_else(|| "(aucun)".into()));
    for needle in ["band-name-location", "class=\"location"] {
        for (n, (i, _)) in html.match_indices(needle).take(3).enumerate() {
            let start = html[..i].char_indices().rev().nth(80).map_or(0, |(b, _)| b);
            let end = html[i..].char_indices().nth(300).map_or(html.len(), |(b, _)| i + b);
            println!("\n[{needle} #{}] …{}…", n + 1, html[start..end].replace('\n', " "));
        }
    }
    Ok(())
}
