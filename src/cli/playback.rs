//! Lecture dans le terminal : `bandoxyde <url>` et `bandoxyde playlist <url>` (album téléchargé relu depuis le disque, sinon chargé sur le
//! réseau), puis la boucle des commandes au clavier (pause, suivant, volume…).

use anyhow::Result;
use bandoxyde::account::Account;
use bandoxyde::player::{Playback, Player, Poll};
use bandoxyde::{bandcamp, infocache, library, offline, playlists, secrets};
use std::io::BufRead;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const HELP: &str = "Commandes : [Entrée/p] pause  n suivant  b précédent  s aléatoire  r répéter  + / - volume  l liste  l <texte> chercher dans la liste  <numéro> aller à la piste  q quitter";

fn fmt_duration(secs: f64) -> String {
    let s = secs as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn announce(p: &Player) {
    if let Some(t) = p.current_track() {
        println!("▶ [{}/{}] {} — {} ({})", p.current_index() + 1, p.queue().len(), t.artist, t.title, fmt_duration(t.duration_secs));
    }
}

pub(crate) fn play(url: String) -> Result<()> {
    // Album déjà téléchargé hors ligne ? -> lecture depuis le disque, sans réseau.
    for root in offline::offline_roots() {
        if let Some(album) = offline::try_load_album(&url, &root) {
            println!("Lecture hors ligne depuis {} ({} piste(s))", root.display(), album.tracks.len());
            return run_player(album);
        }
    }
    println!("Chargement de {url} …");
    let identity = secrets::load();
    let album = bandcamp::fetch_album_auth(&url, identity.as_deref())?;
    run_player(album)
}

/// Lit une playlist (privée ou publique) du compte connecté.
pub(crate) fn play_playlist(url: String) -> Result<()> {
    println!("Chargement de la playlist {url} …");
    let identity = secrets::load();
    let pl = match &identity {
        // Avec le cookie : playlists privées aussi. Sans cookie : playlists publiques seulement.
        Some(id) => Account::new(id).playlist(&url)?,
        None => playlists::parse_playlist_page(&bandcamp::fetch_page(&url, None)?, &url)?,
    };
    println!("« {} » — {} ({} piste(s) écoutable(s))", pl.title, pl.curator, pl.tracks.len());
    // Infos de l'album de la première piste (comme en lecture d'album direct).
    if let Some(au) = pl.tracks.first().and_then(|t| t.album_url.clone()) {
        if let Ok(i) = infocache::album_info(&au, identity.as_deref()) {
            let meta = i.meta_line();
            if !meta.is_empty() {
                println!("Album : {} — {} ({meta})", i.title, i.artist);
            }
            if !i.tags.is_empty() {
                println!("Tags : {}", i.tags.join(", "));
            }
        }
    }
    run_player(pl.into_album())
}

pub(crate) fn run_player(album: bandcamp::Album) -> Result<()> {
    let tracks = album.tracks;
    println!("« {} » — {}", album.info.title, album.info.artist);
    let meta = album.info.meta_line();
    if !meta.is_empty() {
        println!("{meta}");
    }
    println!("{} piste(s) écoutable(s)", tracks.len());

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

/// Lit les commandes sur un thread dédié pour ne pas bloquer la lecture ; elles arrivent en minuscules, sans espaces autour.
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

/// Exécute une commande tapée. `Ok(false)` : quitter.
fn run_command(player: &mut Player, cmd: &str) -> Result<bool> {
    match cmd {
        "" | "p" => {
            let paused = player.toggle_pause();
            println!("{}", if paused { "⏸ pause" } else { "▶ lecture" });
        }
        "n" => match player.next_skipping_errors() {
            Ok(true) => {
                announce_skipped(player);
                announce(player);
            }
            Ok(false) => println!("Dernière piste."),
            Err(e) => println!("{e:#}"),
        },
        "b" => {
            player.previous()?;
            announce(player);
        }
        "s" => {
            let on = player.toggle_shuffle();
            println!("Lecture aléatoire : {}", if on { "activée" } else { "désactivée" });
        }
        "r" => {
            let r = player.cycle_repeat();
            println!("Répétition : {}", r.label());
        }
        "+" => println!("Volume : {:.0} %", player.change_volume(0.1) * 100.0),
        "-" => println!("Volume : {:.0} %", player.change_volume(-0.1) * 100.0),
        "l" => list_queue(player, ""),
        other if other.starts_with("l ") => list_queue(player, other[2..].trim()),
        "q" => return Ok(false),
        other => match other.parse::<usize>() {
            Ok(n) if n >= 1 && n <= player.queue().len() => {
                player.play_index(n - 1)?;
                announce(player);
            }
            _ => println!("{HELP}"),
        },
    }
    Ok(true)
}

/// Entre deux commandes : suit la lecture (enchaînement, fin de piste). `false` : la lecture est terminée.
fn on_idle(player: &mut Player) -> bool {
    match player.poll() {
        // Piste suivante déjà enchaînée en gapless : elle vient de commencer.
        Poll::Advanced(_) => announce(player),
        // Passage automatique à la piste suivante (en sautant les flux illisibles).
        Poll::Ended => match player.next_auto_skipping_errors() {
            Ok(true) => {
                announce_skipped(player);
                announce(player);
            }
            Ok(false) => {
                println!("Fin de l'album.");
                return false;
            }
            Err(e) => {
                println!("{e:#}");
                return false;
            }
        },
        Poll::Playing => player.prefetch_next(), // relance si le pré-chargement a échoué
    }
    true
}

/// Signale les pistes que le lecteur vient de sauter (flux illisible).
fn announce_skipped(p: &mut Player) {
    for s in p.drain_skipped() {
        println!("Piste sautée (flux illisible) : {s}");
    }
}

fn list_queue(p: &Player, query: &str) {
    let q = library::fold(query);
    let mut shown = 0;
    for (i, t) in p.queue().iter().enumerate() {
        if !q.is_empty() && !library::words_match(&library::fold(&format!("{} {} {}", t.title, t.artist, t.album)), &q) {
            continue;
        }
        let mark = if i == p.current_index() { "▶" } else { " " };
        let local = if t.local_file.is_some() { " [hors ligne]" } else { "" };
        println!("{mark} {:>2}. {} ({}){local}", i + 1, t.title, fmt_duration(t.duration_secs));
        shown += 1;
    }
    if !q.is_empty() {
        println!("({shown} piste(s) sur {} pour « {query} »)", p.queue().len());
    }
}
