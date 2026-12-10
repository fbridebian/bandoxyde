//! `bandoxyde local …`: list, create, fill, rename, move, delete and play local playlists.

use super::playback::run_player;
use anyhow::{bail, Result};
use bandoxyde::{bandcamp, offline_playlists, secrets};

/// Direction of a move: `up` or `down`.
fn parse_dir(s: &str) -> Result<offline_playlists::MoveDir> {
    match s {
        "up" => Ok(offline_playlists::MoveDir::Up),
        "down" => Ok(offline_playlists::MoveDir::Down),
        _ => bail!("expected direction: up|down"),
    }
}

/// Local playlists: `bandoxyde local [list|new|add|rm|del|play|rename|move|move-pl] …`. The cookie (keyring, D-Bus) is only read
/// by `add` and `play`, the two actions that open a Bandcamp page.
pub(crate) fn local_cmd(args: &[String]) -> Result<()> {
    let Some(action) = args.first().map(String::as_str) else {
        return local_list();
    };
    match action {
        "list" | "ls" => local_list(),
        "new" => local_new(args),
        "add" => local_add(args),
        "rename" | "mv" => local_rename(args),
        "rm" => local_rm(args),
        "del" => local_del(args),
        "play" => local_play(args),
        "move" => local_move(args),
        "move-pl" => local_move_playlist(args),
        other => bail!("unknown action “{other}”: list | new | add | rm | del | play | rename | move | move-pl"),
    }
}

fn local_new(args: &[String]) -> Result<()> {
    let Some(name) = args.get(1) else { bail!("usage: bandoxyde local new <name>") };
    offline_playlists::create(name)?;
    println!("Local playlist “{name}” created.");
    Ok(())
}

fn local_add(args: &[String]) -> Result<()> {
    let (Some(name), Some(url)) = (args.get(1), args.get(2)) else { bail!("usage: bandoxyde local add <name> <album or track url>") };
    let identity = secrets::load();
    println!("Reading {url} …");
    let entry = offline_playlists::entry_from_url(url, identity.as_deref())?;
    // The playlist is created if it does not exist yet.
    let added = offline_playlists::add_entry(name, entry.clone(), true)?;
    println!(
        "{} “{}” — {} ({}) added to “{name}”{}",
        if entry.kind == bandcamp::ItemKind::Track { "Track" } else { "Album" },
        entry.title,
        entry.artist,
        entry.url,
        if added { "" } else { " (already present)" }
    );
    Ok(())
}

fn local_rename(args: &[String]) -> Result<()> {
    let (Some(old), Some(new)) = (args.get(1), args.get(2)) else { bail!("usage: bandoxyde local rename <old> <new>") };
    offline_playlists::rename(old, new)?;
    println!("Playlist renamed to “{new}”.");
    Ok(())
}

fn local_rm(args: &[String]) -> Result<()> {
    let (Some(name), Some(sel)) = (args.get(1), args.get(2)) else { bail!("usage: bandoxyde local rm <name> <url or number>") };
    if offline_playlists::remove_entry(name, sel)? {
        println!("Entry removed from “{name}”.");
    } else {
        println!("No matching entry in “{name}”.");
    }
    Ok(())
}

fn local_del(args: &[String]) -> Result<()> {
    let Some(name) = args.get(1) else { bail!("usage: bandoxyde local del <name>") };
    if offline_playlists::remove_playlist(name)? {
        println!("Playlist “{name}” deleted.");
    } else {
        println!("Playlist “{name}” not found.");
    }
    Ok(())
}

fn local_play(args: &[String]) -> Result<()> {
    let Some(name) = args.get(1) else { bail!("usage: bandoxyde local play <name>") };
    let identity = secrets::load();
    let album = offline_playlists::load_as_album(name, identity.as_deref())?;
    run_player(album)
}

/// Moves an entry: `local move <name> <url or number> <up|down>`.
fn local_move(args: &[String]) -> Result<()> {
    let (Some(name), Some(sel), Some(dir)) = (args.get(1), args.get(2), args.get(3)) else {
        bail!("usage: bandoxyde local move <name> <url or number> <up|down>")
    };
    let d = parse_dir(dir)?;
    match offline_playlists::move_entry(name, sel, d)? {
        Some(i) => println!("Entry moved to position {}.", i + 1),
        None => println!("No matching entry in “{name}”."),
    }
    Ok(())
}

/// Moves a playlist in the list: `local move-pl <name> <up|down>`.
fn local_move_playlist(args: &[String]) -> Result<()> {
    let (Some(name), Some(dir)) = (args.get(1), args.get(2)) else { bail!("usage: bandoxyde local move-pl <name> <up|down>") };
    let d = parse_dir(dir)?;
    match offline_playlists::move_playlist(name, d)? {
        Some(i) => println!("Playlist “{name}” moved to position {}.", i + 1),
        None => println!("Playlist “{name}” not found."),
    }
    Ok(())
}

fn local_list() -> Result<()> {
    let db = offline_playlists::load()?;
    if db.playlists.is_empty() {
        println!("(no local playlist — `bandoxyde local add <name> <url>` to create one)");
        return Ok(());
    }
    for pl in &db.playlists {
        println!("== {} == ({} item(s))", pl.name, pl.entries.len());
        for (i, e) in pl.entries.iter().enumerate() {
            println!("  {:>2}. [{}] {} — {}\n       {}", i + 1, e.kind.label(), e.title, e.artist, e.url);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_up_and_down() {
        assert_eq!(parse_dir("up").unwrap(), offline_playlists::MoveDir::Up);
        assert_eq!(parse_dir("down").unwrap(), offline_playlists::MoveDir::Down);
        assert!(parse_dir("left").is_err());
    }
}
