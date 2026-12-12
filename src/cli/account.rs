//! The Bandcamp account: `bandoxyde login`, `account`, `playlists` and `offline` (`identity` cookie, collection, wishlist, playlists).

use anyhow::{anyhow, bail, Result};
use bandoxyde::account::{Account, ListKind};
use bandoxyde::{library, secrets};
use std::io::IsTerminal;

/// Saved account cookie, or an error that says how to log in.
pub(crate) fn require_identity() -> Result<String> {
    secrets::load().ok_or_else(|| anyhow!("no cookie saved: run `bandoxyde login` first"))
}

/// Pre-downloads covers + album info of the collection/wishlist (offline browsing).
pub(crate) fn offline_cmd(max: usize) -> Result<()> {
    let identity = require_identity()?;
    let acc = Account::new(&identity);
    let (fan, _) = acc.fan()?;
    println!("Offline pre-download for {} (max {max} items per list) …", fan.username);
    let n = library::prefetch_offline(Some(&identity), fan.id, max);
    match library::cache_dir() {
        Some(dir) => println!("{n} item(s) processed; caches in {} (albums/, covers/).", dir.display()),
        None => println!("{n} item(s) processed."),
    }
    println!("The Collection/Wishlist tabs stay browsable if the connection drops after the session has been checked.");
    Ok(())
}

/// Lists the playlists (private + public) of the connected account.
pub(crate) fn playlists_cmd(count: u32) -> Result<()> {
    let identity = require_identity()?;
    let acc = Account::new(&identity);
    let (fan, _) = acc.fan()?;
    println!("Playlists of {} (fan_id {}):", fan.username, fan.id);
    let (page, _raw) = acc.playlists(fan.id, None, count)?;
    if page.items.is_empty() {
        println!("(no playlist)");
    }
    for it in &page.items {
        println!("- {} [{}] {} track(s)\n    {}", it.title, if it.is_private { "private" } else { "public" }, it.num_tracks, it.url);
    }
    if page.next_cursor.is_some() {
        println!("(next page available)");
    }
    Ok(())
}

fn read_secret(prompt: &str) -> Result<String> {
    if std::io::stdin().is_terminal() {
        Ok(rpassword::prompt_password(prompt)?)
    } else {
        let mut s = String::new();
        std::io::stdin().read_line(&mut s)?;
        Ok(s)
    }
}

pub(crate) fn login(force: bool) -> Result<()> {
    // Only method: the `identity` cookie copied from the browser (Bandcamp blocks form
    // login outside a browser — reCAPTCHA Enterprise on /login_cb). Only the cookie is
    // saved, never a password.
    println!("In your browser logged in to Bandcamp: developer tools → Storage (Firefox)");
    println!("or Application (Chromium) → Cookies → https://bandcamp.com → copy the value of “identity”.");
    let identity = secrets::clean(&read_secret("Cookie value (hidden input): ")?)?;
    if identity.is_empty() {
        bail!("nothing pasted");
    }
    match Account::new(&identity).fan() {
        Ok((fan, _)) => {
            let where_ = secrets::save(&identity)?;
            println!("Logged in as “{}”.", fan.username);
            match where_ {
                secrets::Stored::Keyring => println!("Cookie saved in the system keyring."),
                secrets::Stored::File(p) => {
                    println!("Keyring unavailable: cookie saved in {} (readable only by your user).", p.display())
                }
            }
            Ok(())
        }
        Err(e) if force => {
            eprintln!("Check failed ({e:#}), saving anyway.");
            secrets::save(&identity)?;
            Ok(())
        }
        Err(e) => bail!("the cookie was not accepted: {e:#}\n(rerun with --force to save it anyway)"),
    }
}

pub(crate) fn account_cmd(debug: bool, count: u32) -> Result<()> {
    let identity = require_identity()?;
    let acc = Account::new(&identity);
    let (fan, raw) = acc.fan()?;
    println!("Account: {} (fan_id {})", fan.username, fan.id);
    if debug {
        println!("[debug] collection_summary (excerpt): {}", raw.chars().take(600).collect::<String>());
    }
    for (kind, label) in [(ListKind::Collection, "Collection"), (ListKind::Wishlist, "Wishlist")] {
        println!("\n== {label} ==");
        match acc.items(kind, fan.id, None, count) {
            Ok((page, raw)) => {
                if debug {
                    println!("[debug] response (excerpt): {}", raw.chars().take(900).collect::<String>());
                }
                for it in page.items.iter().take(count as usize) {
                    println!("- {} — {} [{}] {}", it.artist, it.title, it.kind.code(), it.url.as_deref().unwrap_or("(no link)"));
                }
                println!("({} item(s) received, more available: {})", page.items.len(), page.more_available);
            }
            Err(e) => println!("failed: {e:#}"),
        }
    }
    Ok(())
}
