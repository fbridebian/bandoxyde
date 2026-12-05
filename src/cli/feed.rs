//! `bandoxyde feed` : le flux du compte (nouvelles sorties des artistes suivis, suggestions), en lecture seule.

use anyhow::{anyhow, Result};
use bandoxyde::account::Account;
use bandoxyde::feed::{describe_feed, StoryKind};
use bandoxyde::{bandcamp, secrets};

/// Texte qui dit pourquoi une histoire est dans le flux.
fn why(kind: StoryKind, category: Option<&str>, story_type: &str) -> String {
    match (kind, category) {
        (StoryKind::Release, _) => "nouvelle sortie".to_string(),
        (StoryKind::Suggestion, Some(c)) => format!("suggéré dans « {c} »"),
        (StoryKind::Suggestion, None) => "suggestion".to_string(),
        (StoryKind::Other, _) if story_type.is_empty() => "autre".to_string(),
        (StoryKind::Other, _) => format!("autre : {story_type}"),
    }
}

/// Affiche `pages` pages du flux (`raw` : la réponse brute de la première page, pour diagnostiquer un changement de format).
pub(crate) fn feed_cmd(pages: u32, raw: bool) -> Result<()> {
    let identity = secrets::load().ok_or_else(|| anyhow!("aucun cookie enregistré : lance d'abord `bandoxyde login`"))?;
    let acc = Account::new(&identity);
    let (fan, _) = acc.fan()?;
    let mut older_than = None;
    for n in 0..pages.max(1) {
        if n > 0 {
            bandcamp::bulk_pause();
        }
        let (page, body) = acc.feed(fan.id, older_than)?;
        if raw {
            println!("{body}");
            eprintln!("{}", describe_feed(&body));
            return Ok(());
        }
        if n == 0 {
            println!("Flux de {} :", fan.username);
        }
        for s in &page.stories {
            let artist = if s.artist.is_empty() { String::new() } else { format!(" — {}", s.artist) };
            println!("- [{}] {}{}\n    {}", why(s.kind, s.category.as_deref(), &s.story_type), s.title, artist, s.url);
        }
        if page.skipped > 0 {
            eprintln!("({} entrée(s) non reconnue(s) : `bandoxyde feed --raw` montre la réponse brute)", page.skipped);
        }
        if page.stories.is_empty() && n == 0 {
            println!("(aucune histoire reconnue)");
        }
        older_than = page.older_than.filter(|_| page.more_available);
        if older_than.is_none() {
            break;
        }
    }
    Ok(())
}
