//! `bandoxyde feed`: the account feed (new releases from followed artists, suggestions), read-only.

use super::account::require_identity;
use anyhow::Result;
use bandoxyde::account::Account;
use bandoxyde::bandcamp;
use bandoxyde::feed::{describe_feed, Story};

/// `Story::reason` in the middle of a line: only its first letter is lowered (“new release”, “suggested in “Ambient””).
fn reason_inline(s: &Story) -> String {
    let reason = s.reason();
    let mut chars = reason.chars();
    chars.next().map_or_else(String::new, |first| first.to_lowercase().chain(chars).collect())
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
            println!("- [{}] {}{}\n    {}", reason_inline(s), s.title, artist, s.url);
        }
        if page.skipped > 0 {
            eprintln!("({} unrecognized entries: `bandoxyde feed --raw` shows the raw response)", page.skipped);
        }
        if page.stories.is_empty() && n == 0 {
            println!("(no recognized story)");
        }
        older_than = page.next_older_than();
        if older_than.is_none() {
            break;
        }
    }
    Ok(())
}
