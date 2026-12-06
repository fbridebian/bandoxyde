//! `bandoxyde local …` : lister, créer, remplir, renommer, déplacer, supprimer et lire les playlists locales.

use super::playback::run_player;
use anyhow::{bail, Result};
use bandoxyde::{bandcamp, offline_playlists, secrets};

/// Direction d'un déplacement : `haut` | `up` ou `bas` | `down`.
fn parse_dir(s: &str) -> Result<offline_playlists::MoveDir> {
    match s {
        "haut" | "up" => Ok(offline_playlists::MoveDir::Up),
        "bas" | "down" => Ok(offline_playlists::MoveDir::Down),
        _ => bail!("direction attendue : haut|bas"),
    }
}

/// Playlists locales : `bandoxyde local [list|new|add|rm|del|play|rename|move|move-pl] …`. Le cookie (trousseau, D-Bus) n'est lu que
/// par `add` et `play`, les deux actions qui ouvrent une page Bandcamp.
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
        other => bail!("action inconnue « {other} » : list | new | add | rm | del | play | rename | move | move-pl"),
    }
}

fn local_new(args: &[String]) -> Result<()> {
    let Some(name) = args.get(1) else { bail!("usage : bandoxyde local new <nom>") };
    offline_playlists::create(name)?;
    println!("Playlist locale « {name} » créée.");
    Ok(())
}

fn local_add(args: &[String]) -> Result<()> {
    let (Some(name), Some(url)) = (args.get(1), args.get(2)) else {
        bail!("usage : bandoxyde local add <nom> <url d'album ou de morceau>")
    };
    let identity = secrets::load();
    println!("Lecture de {url} …");
    let entry = offline_playlists::entry_from_url(url, identity.as_deref())?;
    // La playlist est créée si elle n'existe pas encore.
    let added = offline_playlists::add_entry(name, entry.clone(), true)?;
    println!(
        "{} « {} » — {} ({}) ajouté à « {name} »{}",
        if entry.kind == bandcamp::ItemKind::Track { "Morceau" } else { "Album" },
        entry.title,
        entry.artist,
        entry.url,
        if added { "" } else { " (déjà présent)" }
    );
    Ok(())
}

fn local_rename(args: &[String]) -> Result<()> {
    let (Some(old), Some(new)) = (args.get(1), args.get(2)) else { bail!("usage : bandoxyde local rename <ancien> <nouveau>") };
    offline_playlists::rename(old, new)?;
    println!("Playlist renommée en « {new} ».");
    Ok(())
}

fn local_rm(args: &[String]) -> Result<()> {
    let (Some(name), Some(sel)) = (args.get(1), args.get(2)) else { bail!("usage : bandoxyde local rm <nom> <url ou n°>") };
    if offline_playlists::remove_entry(name, sel)? {
        println!("Entrée retirée de « {name} ».");
    } else {
        println!("Aucune entrée correspondante dans « {name} ».");
    }
    Ok(())
}

fn local_del(args: &[String]) -> Result<()> {
    let Some(name) = args.get(1) else { bail!("usage : bandoxyde local del <nom>") };
    if offline_playlists::remove_playlist(name)? {
        println!("Playlist « {name} » supprimée.");
    } else {
        println!("Playlist « {name} » introuvable.");
    }
    Ok(())
}

fn local_play(args: &[String]) -> Result<()> {
    let Some(name) = args.get(1) else { bail!("usage : bandoxyde local play <nom>") };
    let identity = secrets::load();
    let album = offline_playlists::load_as_album(name, identity.as_deref())?;
    run_player(album)
}

/// Déplace une entrée : `local move <nom> <url ou n°> <haut|bas>`.
fn local_move(args: &[String]) -> Result<()> {
    let (Some(name), Some(sel), Some(dir)) = (args.get(1), args.get(2), args.get(3)) else {
        bail!("usage : bandoxyde local move <nom> <url ou n°> <haut|bas>")
    };
    let d = parse_dir(dir)?;
    match offline_playlists::move_entry(name, sel, d)? {
        Some(i) => println!("Entrée déplacée en position {}.", i + 1),
        None => println!("Aucune entrée correspondante dans « {name} »."),
    }
    Ok(())
}

/// Déplace une playlist dans la liste : `local move-pl <nom> <haut|bas>`.
fn local_move_playlist(args: &[String]) -> Result<()> {
    let (Some(name), Some(dir)) = (args.get(1), args.get(2)) else { bail!("usage : bandoxyde local move-pl <nom> <haut|bas>") };
    let d = parse_dir(dir)?;
    match offline_playlists::move_playlist(name, d)? {
        Some(i) => println!("Playlist « {name} » déplacée en position {}.", i + 1),
        None => println!("Playlist « {name} » introuvable."),
    }
    Ok(())
}

fn local_list() -> Result<()> {
    let db = offline_playlists::load()?;
    if db.playlists.is_empty() {
        println!("(aucune playlist locale — `bandoxyde local add <nom> <url>` pour en créer une)");
        return Ok(());
    }
    for pl in &db.playlists {
        println!("== {} == ({} entrée(s))", pl.name, pl.entries.len());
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
    fn directions_en_francais_ou_en_anglais() {
        assert_eq!(parse_dir("haut").unwrap(), offline_playlists::MoveDir::Up);
        assert_eq!(parse_dir("up").unwrap(), offline_playlists::MoveDir::Up);
        assert_eq!(parse_dir("bas").unwrap(), offline_playlists::MoveDir::Down);
        assert_eq!(parse_dir("down").unwrap(), offline_playlists::MoveDir::Down);
        assert!(parse_dir("gauche").is_err());
    }
}
