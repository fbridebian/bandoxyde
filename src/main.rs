use bcplayer::{account::{self, Account, ListKind}, bandcamp, library, playlists, player, secrets};
use bcplayer::bandcamp::Track;
use anyhow::{bail, Context, Result};
use player::Player;
use std::io::{BufRead, IsTerminal};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const HELP: &str = "Commandes : [Entrée/p] pause  n suivant  b précédent  + / - volume  l liste  <numéro> aller à la piste  q quitter";

fn fmt_duration(secs: f64) -> String {
    let s = secs as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn announce(p: &Player) {
    if let Some(t) = p.current_track() {
        println!(
            "▶ [{}/{}] {} — {} ({})",
            p.current_index() + 1,
            p.queue().len(),
            t.artist,
            t.title,
            fmt_duration(t.duration_secs)
        );
    }
}

fn play(url: String) -> Result<()> {

    println!("Chargement de {url} …");
    let identity = secrets::load();
    let album = bandcamp::fetch_album_auth(&url, identity.as_deref())?;
    let mut head = format!("« {} » — {}", album.info.title, album.info.artist);
    let meta = album.info.meta_line();
    if !meta.is_empty() {
        head.push_str(&format!("\n{meta}"));
    }
    run_queue(album.tracks, &head)
}

/// Joue une playlist (locale d'abord, sinon une playlist du compte Bandcamp).
fn play_playlist(name: &str) -> Result<()> {
    let pls = playlists::load_all();
    let pl = pls
        .iter()
        .find(|p| p.name == name)
        .or_else(|| pls.iter().find(|p| library::fold(&p.name) == library::fold(name)));
    if let Some(pl) = pl {
        if pl.entries.is_empty() {
            bail!("la playlist « {} » est vide", pl.name);
        }
        let identity = secrets::load();
        let (tracks, failed) = playlists::resolve_tracks(&pl.entries, identity.as_deref());
        for f in &failed {
            eprintln!("ignoré : {f}");
        }
        if tracks.is_empty() {
            bail!("aucune piste récupérable dans cette playlist");
        }
        return run_queue(
            tracks.into_iter().map(|(t, _, _)| t).collect(),
            &format!("Playlist « {} » ({} élément(s))", pl.name, pl.entries.len()),
        );
    }
    let bcs = bandcamp_playlists()?;
    let bc = bcs
        .iter()
        .find(|p| p.title == name)
        .or_else(|| bcs.iter().find(|p| library::fold(&p.title) == library::fold(name)))
        .with_context(|| format!("playlist « {name} » introuvable (essaie `bcplayer playlists`)"))?
        .clone();
    play_bandcamp_playlist(&bc)
}

/// Joue une playlist du compte Bandcamp : la page est retéléchargée (flux valides),
/// puis chaque piste est retrouvée sur sa page d'album.
fn play_bandcamp_playlist(pl: &account::FanPlaylist) -> Result<()> {
    if pl.num_tracks == 0 {
        bail!("la playlist « {} » est vide", pl.title);
    }
    let identity = secrets::load();
    println!("Chargement de « {} » …", pl.title);
    let page = bandcamp::fetch_fan_playlist(&pl.url, identity.as_deref())?;
    let (tracks, failed) = playlists::resolve_fan_tracks(&page.tracks, identity.as_deref());
    for f in &failed {
        eprintln!("ignoré : {f}");
    }
    if tracks.is_empty() {
        bail!("aucune piste récupérable dans cette playlist");
    }
    run_queue(
        tracks.into_iter().map(|(t, _, _)| t).collect(),
        &format!("Playlist « {} » ({} piste(s))", pl.title, pl.num_tracks),
    )
}

/// Playlists du compte Bandcamp (nécessite une connexion).
fn bandcamp_playlists() -> Result<Vec<account::FanPlaylist>> {
    let identity = secrets::load().context("aucun cookie enregistré : lance d'abord `bcplayer login`")?;
    let acc = Account::new(&identity);
    let (fan, _) = acc.fan()?;
    acc.playlists(fan.id)
}

fn run_queue(tracks: Vec<Track>, heading: &str) -> Result<()> {
    println!("{heading}");
    println!("{} piste(s) écoutable(s)", tracks.len());

    let mut player = Player::new(tracks)?;
    player.play_index(0)?;
    announce(&player);
    println!("{HELP}");

    // Lecture des commandes sur un thread dédié pour ne pas bloquer la lecture.
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line.trim().to_lowercase()).is_err() {
                break;
            }
        }
    });

    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(cmd) => match cmd.as_str() {
                "" | "p" => {
                    let paused = player.toggle_pause();
                    println!("{}", if paused { "⏸ pause" } else { "▶ lecture" });
                }
                "n" => {
                    if player.next()? {
                        announce(&player);
                    } else {
                        println!("Dernière piste.");
                    }
                }
                "b" => {
                    player.previous()?;
                    announce(&player);
                }
                "+" => println!("Volume : {:.0} %", player.change_volume(0.1) * 100.0),
                "-" => println!("Volume : {:.0} %", player.change_volume(-0.1) * 100.0),
                "l" => {
                    for (i, t) in player.queue().iter().enumerate() {
                        let mark = if i == player.current_index() { "▶" } else { " " };
                        println!("{mark} {:>2}. {} ({})", i + 1, t.title, fmt_duration(t.duration_secs));
                    }
                }
                "q" => break,
                other => match other.parse::<usize>() {
                    Ok(n) if n >= 1 && n <= player.queue().len() => {
                        player.play_index(n - 1)?;
                        announce(&player);
                    }
                    _ => println!("{HELP}"),
                },
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Passage automatique à la piste suivante.
                if player.finished() {
                    if player.next()? {
                        announce(&player);
                    } else {
                        println!("Fin de l'album.");
                        break;
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

const USAGE: &str = "usage :
  bcplayer <url d'album ou de morceau>   lire un album
  bcplayer playlists                     lister les playlists (locales et compte Bandcamp)
  bcplayer playlist <nom>                lire une playlist (locale ou compte Bandcamp)
  bcplayer login [--force]               enregistrer le cookie « identity » (trousseau du système)
  bcplayer account [--debug] [--count N] afficher le compte, la collection et les souhaits
  bcplayer logout                        supprimer le cookie enregistré
  bcplayer info <url>                    infos détectées sur une page (diagnostic)";

fn read_secret(prompt: &str) -> Result<String> {
    if std::io::stdin().is_terminal() {
        Ok(rpassword::prompt_password(prompt)?)
    } else {
        let mut s = String::new();
        std::io::stdin().read_line(&mut s)?;
        Ok(s)
    }
}

fn login(force: bool) -> Result<()> {
    println!("Dans ton navigateur connecté à Bandcamp : outils de développement → Stockage (Firefox)");
    println!("ou Application (Chromium) → Cookies → https://bandcamp.com → copie la valeur de « identity ».");
    let identity = secrets::clean(&read_secret("Valeur du cookie (saisie masquée) : ")?);
    if identity.is_empty() {
        bail!("rien de collé");
    }
    match Account::new(&identity).fan() {
        Ok((fan, _)) => {
            let where_ = secrets::save(&identity)?;
            println!("Connecté en tant que « {} ».", fan.username);
            match where_ {
                secrets::Stored::Keyring => println!("Cookie enregistré dans le trousseau du système."),
                secrets::Stored::File(p) => println!(
                    "Trousseau indisponible : cookie enregistré dans {} (lecture réservée à ton utilisateur).",
                    p.display()
                ),
            }
            Ok(())
        }
        Err(e) if force => {
            eprintln!("Vérification échouée ({e:#}), enregistrement forcé.");
            secrets::save(&identity)?;
            Ok(())
        }
        Err(e) => bail!("le cookie n'a pas été accepté : {e:#}\n(relance avec --force pour l'enregistrer quand même)"),
    }
}

fn account(debug: bool, count: u32) -> Result<()> {
    let identity = match secrets::load() {
        Some(i) => i,
        None => bail!("aucun cookie enregistré : lance d'abord `bcplayer login`"),
    };
    let acc = Account::new(&identity);
    let (fan, raw) = acc.fan()?;
    println!("Compte : {} (fan_id {})", fan.username, fan.id);
    if debug {
        println!("[debug] collection_summary (extrait) : {}", raw.chars().take(600).collect::<String>());
    }
    for (kind, label) in [(ListKind::Collection, "Collection"), (ListKind::Wishlist, "Liste de souhaits")] {
        println!("\n== {label} ==");
        match acc.items(kind, fan.id, None, count) {
            Ok((page, raw)) => {
                if debug {
                    println!("[debug] réponse (extrait) : {}", raw.chars().take(900).collect::<String>());
                }
                for it in page.items.iter().take(count as usize) {
                    println!(
                        "- {} — {} [{}] {}",
                        it.artist,
                        it.title,
                        it.kind,
                        it.url.as_deref().unwrap_or("(pas de lien)")
                    );
                }
                println!("({} élément(s) reçus, suite disponible : {})", page.items.len(), page.more_available);
            }
            Err(e) => println!("échec : {e:#}"),
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("-h") | Some("--help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("info") => {
            let Some(url) = args.get(1) else { bail!("usage : bcplayer info <url>") };
            let identity = secrets::load();
            let (album, keys) = bandcamp::inspect(url, identity.as_deref())?;
            let i = &album.info;
            println!("Titre    : {}\nArtiste  : {}", i.title, i.artist);
            println!("Sortie   : {}", i.release.map(|r| r.french()).unwrap_or_else(|| "(non trouvée)".into()));
            println!("Résumé   : {}", i.meta_line());
            println!("Tags     : {}", if i.tags.is_empty() { "(aucun)".to_string() } else { i.tags.join(", ") });
            println!("Pochette : {}", i.art_url.as_deref().unwrap_or("(non trouvée)"));
            println!("À propos : {} caractères · Crédits : {} caractères",
                i.about.as_deref().map_or(0, |s| s.chars().count()), i.credits.as_deref().map_or(0, |s| s.chars().count()));
            println!("Flux     : {} piste(s) écoutable(s), qualité {}", album.tracks.len(), album.tracks[0].quality);
            println!("\nChamps détectés dans la page :\n{keys}");
            Ok(())
        }
        Some("playlists") => {
            let pls = playlists::load_all();
            for p in &pls {
                println!("- {} ({} élément(s)) [locale]", p.name, p.entries.len());
            }
            let bcs = bandcamp_playlists()
                .map(Some)
                .unwrap_or_else(|e| {
                    eprintln!("playlists Bandcamp indisponibles : {e:#}");
                    None
                })
                .unwrap_or_default();
            for p in &bcs {
                println!(
                    "- {} ({} piste(s){}) [Bandcamp]",
                    p.title,
                    p.num_tracks,
                    if p.is_private { ", privée" } else { "" }
                );
            }
            if pls.is_empty() && bcs.is_empty() {
                println!("Aucune playlist (locale ou sur Bandcamp).");
            }
            Ok(())
        }
        Some("playlist") => {
            let Some(name) = args.get(1) else { bail!("usage : bcplayer playlist <nom>") };
            play_playlist(name)
        }
        Some("login") => login(args.iter().any(|a| a == "--force")),
        Some("logout") => {
            secrets::delete();
            println!("Cookie supprimé.");
            Ok(())
        }
        Some("account") => {
            let debug = args.iter().any(|a| a == "--debug");
            let count = args
                .iter()
                .position(|a| a == "--count")
                .and_then(|i| args.get(i + 1))
                .and_then(|n| n.parse().ok())
                .unwrap_or(10);
            account(debug, count)
        }
        Some(url) => play(url.to_string()),
    }
}
