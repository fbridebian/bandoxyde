//! `bandoxyde feed`: the account feed (new releases from followed artists, suggestions), read-only.

use super::account::require_identity;
use anyhow::Result;
use bandoxyde::account::Account;
use bandoxyde::bandcamp;
use bandoxyde::feed::{describe_feed, StoryKind};

/// Text that says why a story is in the feed.
fn why(kind: StoryKind, category: Option<&str>, story_type: &str) -> String {
    match (kind, category) {
        (StoryKind::Release, _) => "new release".to_string(),
        (StoryKind::Suggestion, Some(c)) => format!("suggested in “{c}”"),
        (StoryKind::Suggestion, None) => "suggestion".to_string(),
        (StoryKind::Other, _) if story_type.is_empty() => "other".to_string(),
        (StoryKind::Other, _) => format!("other: {story_type}"),
    }
}

/// Shows `pages` pages of the feed (`raw`: the raw response of the first page, to diagnose a format change).
pub(crate) fn feed_cmd(pages: u32, raw: bool) -> Result<()> {
    let identity = require_identity()?;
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
            println!("Feed of {}:", fan.username);
        }
        for s in &page.stories {
            let artist = if s.artist.is_empty() { String::new() } else { format!(" — {}", s.artist) };
            println!("- [{}] {}{}\n    {}", why(s.kind, s.category.as_deref(), &s.story_type), s.title, artist, s.url);
        }
        if page.skipped > 0 {
            eprintln!("({} unrecognized entries: `bandoxyde feed --raw` shows the raw response)", page.skipped);
        }
        if page.stories.is_empty() && n == 0 {
            println!("(no recognized story)");
        }
        older_than = page.older_than.filter(|_| page.more_available);
        if older_than.is_none() {
            break;
        }
    }
    Ok(())
}
