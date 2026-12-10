//! Playback in the terminal: `bandoxyde <url>` and `bandoxyde playlist <url>` (downloaded album re-read from disk, otherwise loaded from the
//! network), then the keyboard command loop (pause, next, volume…).

use anyhow::Result;
use bandoxyde::account::Account;
use bandoxyde::player::{Playback, Player, Poll};
use bandoxyde::{bandcamp, infocache, offline, playlists, secrets, text};
use std::io::BufRead;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const HELP: &str = "Commands: [Enter/p] pause  n next  b previous  s shuffle  r repeat  + / - volume  l list  l <text> search the list  <number> go to track  q quit";

fn announce(p: &Player) {
    if let Some(t) = p.current_track() {
        println!("▶ [{}/{}] {} — {} ({})", p.current_index() + 1, p.queue().len(), t.artist, t.title, text::fmt_duration(t.duration_secs));
    }
}

pub(crate) fn play(url: String) -> Result<()> {
    // Album already downloaded for offline use? -> playback from disk, without network.
    let roots = offline::offline_roots();
    if let Some((album, root)) = offline::try_load_album_in_roots(&url, &roots) {
        println!("Playing offline from {} ({} track(s))", root.display(), album.tracks.len());
        return run_player(album);
    }
    println!("Loading {url} …");
    let identity = secrets::load();
    let album = bandcamp::fetch_album_auth(&url, identity.as_deref())?;
    run_player(album)
}

/// Plays a playlist (private or public) of the connected account.
pub(crate) fn play_playlist(url: String) -> Result<()> {
    println!("Loading playlist {url} …");
    let identity = secrets::load();
    let pl = match &identity {
        // With the cookie: private playlists too. Without a cookie: public playlists only.
        Some(id) => Account::new(id).playlist(&url)?,
        None => playlists::parse_playlist_page(&bandcamp::fetch_page(&url, None)?, &url)?,
    };
    println!("“{}” — {} ({} playable track(s))", pl.title, pl.curator, pl.tracks.len());
    // Info of the first track's album (as when playing an album directly).
    if let Some(au) = pl.tracks.first().and_then(|t| t.album_url.clone()) {
        if let Ok(i) = infocache::album_info(&au, identity.as_deref()) {
            let meta = i.meta_line();
            if !meta.is_empty() {
                println!("Album: {} — {} ({meta})", i.title, i.artist);
            }
            if !i.tags.is_empty() {
                println!("Tags: {}", i.tags.join(", "));
            }
        }
    }
    run_player(pl.into_album())
}

pub(crate) fn run_player(album: bandcamp::Album) -> Result<()> {
    let tracks = album.tracks;
    println!("“{}” — {}", album.info.title, album.info.artist);
    let meta = album.info.meta_line();
    if !meta.is_empty() {
        println!("{meta}");
    }
    println!("{} playable track(s)", tracks.len());

    let mut player = Player::new(tracks)?;
    player.play_index(0)?;
    announce(&player);
    println!("{HELP}");

    let rx = spawn_stdin_reader();
    loop {
        let keep_going = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(cmd) => run_command(&mut player, &cmd)?,
            Err(mpsc::RecvTimeoutError::Timeout) => on_idle(&mut player),
            Err(mpsc::RecvTimeoutError::Disconnected) => false,
        };
        if !keep_going {
            break;
        }
    }
    Ok(())
}

/// Reads the commands on a dedicated thread so as not to block playback; they arrive in lowercase, without surrounding spaces.
fn spawn_stdin_reader() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line.trim().to_lowercase()).is_err() {
                break;
            }
        }
    });
    rx
}

/// Runs a typed command. `Ok(false)`: quit.
fn run_command(player: &mut Player, cmd: &str) -> Result<bool> {
    match cmd {
        "" | "p" => {
            let paused = player.toggle_pause();
            println!("{}", if paused { "⏸ paused" } else { "▶ playing" });
        }
        "n" => match player.next_skipping_errors() {
            Ok(true) => {
                announce_skipped(player);
                announce(player);
            }
            Ok(false) => println!("Last track."),
            Err(e) => println!("{e:#}"),
        },
        // Like `n`: an unreadable stream prints its error and the player keeps running.
        "b" => match player.previous() {
            Ok(()) => announce(player),
            Err(e) => println!("{e:#}"),
        },
        "s" => {
            let on = player.toggle_shuffle();
            println!("Shuffle: {}", if on { "on" } else { "off" });
        }
        "r" => {
            let r = player.cycle_repeat();
            println!("Repeat: {}", r.label());
        }
        "+" => println!("Volume: {:.0}%", player.change_volume(0.1) * 100.0),
        "-" => println!("Volume: {:.0}%", player.change_volume(-0.1) * 100.0),
        "l" => list_queue(player, ""),
        other if other.starts_with("l ") => list_queue(player, other[2..].trim()),
        "q" => return Ok(false),
        other => match other.parse::<usize>() {
            Ok(n) if n >= 1 && n <= player.queue().len() => match player.play_index(n - 1) {
                Ok(()) => announce(player),
                Err(e) => println!("{e:#}"),
            },
            _ => println!("{HELP}"),
        },
    }
    Ok(true)
}

/// Between two commands: follows playback (chaining, end of track). `false`: playback is finished.
fn on_idle(player: &mut Player) -> bool {
    match player.poll() {
        // Next track already chained in gapless: it just started.
        Poll::Advanced(_) => announce(player),
        // Automatic move to the next track (skipping unreadable streams).
        Poll::Ended => match player.next_auto_skipping_errors() {
            Ok(true) => {
                announce_skipped(player);
                announce(player);
            }
            Ok(false) => {
                println!("End of the album.");
                return false;
            }
            Err(e) => {
                println!("{e:#}");
                return false;
            }
        },
        Poll::Playing => player.prefetch_next(), // restarts if the preloading failed
    }
    true
}

/// Reports the tracks the player just skipped (unreadable stream).
fn announce_skipped(p: &mut Player) {
    for s in p.drain_skipped() {
        println!("Track skipped (unreadable stream): {s}");
    }
}

fn list_queue(p: &Player, query: &str) {
    let q = text::fold(query);
    let mut shown = 0;
    for (i, t) in p.queue().iter().enumerate() {
        if !q.is_empty() && !text::words_match(&text::fold(&format!("{} {} {}", t.title, t.artist, t.album)), &q) {
            continue;
        }
        let mark = if i == p.current_index() { "▶" } else { " " };
        let local = if t.local_file.is_some() { " [offline]" } else { "" };
        println!("{mark} {:>2}. {} ({}){local}", i + 1, t.title, text::fmt_duration(t.duration_secs));
        shown += 1;
    }
    if !q.is_empty() {
        println!("({shown} track(s) of {} for “{query}”)", p.queue().len());
    }
}
