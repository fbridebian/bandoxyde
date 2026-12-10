//! `bandoxyde` terminal client: plays an album or a playlist in the terminal (keyboard commands) and offers
//! subcommands (info, discover, account, account playlists, local playlists, offline download).
//! The logic lives in the core (`src/lib.rs`); the subcommands are in `src/cli/`. This file only keeps the help (`USAGE`) and
//! the dispatch to the right subcommand.

mod cli;

use anyhow::{anyhow, bail, Result};
use bandoxyde::{library, secrets};
use cli::{
    account_cmd, artist_cmd, discover_cmd, download_cmd, download_dir_cmd, feed_cmd, flag_number, has_flag, info_cmd, local_cmd,
    location_cmd, login, offline_cmd, play, play_playlist, playlists_cmd, search_cmd,
};

/// Items per list shown by `bandoxyde account` without `--count`.
const DEFAULT_ACCOUNT_COUNT: u32 = 10;

/// Playlists listed by `bandoxyde playlists` without `--count`.
const DEFAULT_PLAYLISTS_COUNT: u32 = 50;

/// Feed pages read by `bandoxyde feed` without `--pages`.
const DEFAULT_FEED_PAGES: u32 = 1;

const USAGE: &str = "usage:
  bandoxyde <album or track url>                 play an album
  bandoxyde --version                            show the version
  bandoxyde login [--force]                      save the “identity” cookie copied from the browser (keyring)
  bandoxyde account [--debug] [--count N]        show the account, the collection and the wishlist
  bandoxyde playlists [--count N]                list the connected account's playlists (private + public)
  bandoxyde feed [--pages N] [--raw]             show the account feed (releases from followed artists, suggestions); --raw: raw response
  bandoxyde playlist <url>                       play a playlist
  bandoxyde local                                list the local playlists
  bandoxyde local new <name>                     create a local playlist
  bandoxyde local add <name> <url>               add a track (/track/…) or an album (/album/…) — playlist created if missing
  bandoxyde local rm <name> <url|n>              remove an entry from a local playlist
  bandoxyde local del <name>                     delete a local playlist
  bandoxyde local play <name>                    play a local playlist
  bandoxyde local rename <old> <new>             rename a local playlist
  bandoxyde local move <name> <url|n> <up|down>  move an entry within the playlist
  bandoxyde local move-pl <name> <up|down>       move a playlist within the list
  bandoxyde download <url> [dir]                 download an album as mp3 (default folder: see `bandoxyde download-dir`)
  bandoxyde download-dir [dir]                   show / set the default mp3 download folder
  bandoxyde offline [--max N]                    pre-download covers + info for the collection (offline)
  bandoxyde search <text> [a|t|b]                global Bandcamp search (albums/tracks/artists)
  bandoxyde artist <artist-url> [name]           albums and tracks of an artist (their Bandcamp page)
  bandoxyde discover [genre] [--sort new|top] [--tag x] [--loc text] [--days N] [--page N] [--raw|--legacy]
  bandoxyde logout                               delete the saved cookie and the account caches
  bandoxyde info <url>                           info detected on a page (diagnostic)
  bandoxyde location <url>                       location read from the artist page + markup excerpts (diagnostic for the “Location” filter)";

/// Syntax of subcommand `cmd`, read from its `USAGE` line (without the description, separated from the syntax by at least two spaces):
/// the syntax is written in one place only, so usage messages can no longer drift from it.
fn usage_syntax(cmd: &str) -> &'static str {
    let prefix = format!("bandoxyde {cmd} ");
    USAGE.lines().map(str::trim).find(|l| l.starts_with(&prefix)).map(|l| l.split("  ").next().unwrap_or(l)).unwrap_or("bandoxyde")
}

/// Required argument no. `i` of `args` (0: the subcommand name); if it is missing, the error is “usage:” followed by the `USAGE` line of
/// `cmd`.
fn required_arg<'a>(args: &'a [String], i: usize, cmd: &str) -> Result<&'a String> {
    args.get(i).ok_or_else(|| anyhow!("usage: {}", usage_syntax(cmd)))
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("-h") | Some("--help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("-V") | Some("--version") => {
            println!("bandoxyde {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("info") => info_cmd(required_arg(&args, 1, "info")?),
        Some("location") => location_cmd(required_arg(&args, 1, "location")?),
        Some("login") => login(has_flag(&args, &["--force"])),
        Some("logout") => {
            let cookie = secrets::delete();
            library::clear(); // same cleanup as the interface: lists, tags, locations, album infos and covers of the account
            if let Err(e) = cookie {
                println!("Account caches cleared.");
                return Err(e); // the cookie may still be there: do not announce a successful logout
            }
            println!("Cookie deleted; account caches cleared.");
            Ok(())
        }
        Some("account") => account_cmd(has_flag(&args, &["--debug"]), flag_number(&args, &["--count"]).unwrap_or(DEFAULT_ACCOUNT_COUNT)),
        Some("playlists") => playlists_cmd(flag_number(&args, &["--count"]).unwrap_or(DEFAULT_PLAYLISTS_COUNT)),
        Some("feed") => feed_cmd(flag_number(&args, &["--pages"]).unwrap_or(DEFAULT_FEED_PAGES), has_flag(&args, &["--raw"])),
        Some("playlist") => play_playlist(required_arg(&args, 1, "playlist")?.to_string()),
        Some("local") => local_cmd(&args[1..]),
        Some("download") => download_cmd(required_arg(&args, 1, "download")?, args.get(2).map(String::as_str)),
        Some("download-dir") => download_dir_cmd(args.get(1).map(String::as_str)),
        Some("search") => search_cmd(&args[1..]),
        Some("discover") => discover_cmd(&args[1..]),
        Some("artist") => artist_cmd(&args[1..]),
        Some("offline") => offline_cmd(flag_number(&args, &["--max", "--count"]).unwrap_or(library::DEFAULT_PREFETCH_MAX)),
        // A URL (http or https) is read as an album; any other word is an unknown command (typo).
        Some(url) if url.starts_with("https://") || url.starts_with("http://") => play(url.to_string()),
        Some(other) => bail!("unknown command: “{other}”\n\n{USAGE}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_read_from_the_usage_line() {
        assert_eq!(usage_syntax("info"), "bandoxyde info <url>");
        assert_eq!(usage_syntax("location"), "bandoxyde location <url>");
        assert_eq!(usage_syntax("playlist"), "bandoxyde playlist <url>");
        // `download` is not confused with `download-dir`.
        assert_eq!(usage_syntax("download"), "bandoxyde download <url> [dir]");
    }

    #[test]
    fn missing_required_argument_gives_the_usage() {
        let args = vec!["info".to_string()];
        let err = required_arg(&args, 1, "info").unwrap_err();
        assert_eq!(err.to_string(), "usage: bandoxyde info <url>");
        let args = vec!["info".to_string(), "https://x.bandcamp.com/album/y".to_string()];
        assert_eq!(required_arg(&args, 1, "info").unwrap(), "https://x.bandcamp.com/album/y");
    }
}
