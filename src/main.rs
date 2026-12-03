//! Client terminal `bandoxyde` : lit un album ou une playlist dans le terminal (commandes au clavier) et propose des
//! sous-commandes (info, discover, compte, playlists du compte, playlists locales, téléchargement hors ligne).
//! La logique vit dans le noyau (`src/lib.rs`) ; ce fichier ne fait que l'interface en ligne de commande.

use anyhow::{anyhow, bail, Result};
use bandoxyde::{
    account::{Account, ListKind},
    bandcamp, config, discover, infocache, library, locations, offline, offline_playlists, player, playlists, secrets,
};
use player::{Playback, Player, Poll};
use std::io::{BufRead, IsTerminal};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const HELP: &str = "Commandes : [Entrée/p] pause  n suivant  b précédent  s aléatoire  r répéter  + / - volume  l liste  l <texte> chercher dans la liste  <numéro> aller à la piste  q quitter";

fn fmt_duration(secs: f64) -> String {
    let s = secs as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Cookie du compte enregistré, ou une erreur qui indique comment s'identifier.
fn require_identity() -> Result<String> {
    secrets::load().ok_or_else(|| anyhow!("aucun cookie enregistré : lance d'abord `bandoxyde login`"))
}

/// Direction d'un déplacement : `haut` | `up` ou `bas` | `down`.
fn parse_dir(s: &str) -> Result<offline_playlists::MoveDir> {
    match s {
        "haut" | "up" => Ok(offline_playlists::MoveDir::Up),
        "bas" | "down" => Ok(offline_playlists::MoveDir::Down),
        _ => bail!("direction attendue : haut|bas"),
    }
}

fn announce(p: &Player) {
    if let Some(t) = p.current_track() {
        println!("▶ [{}/{}] {} — {} ({})", p.current_index() + 1, p.queue().len(), t.artist, t.title, fmt_duration(t.duration_secs));
    }
}

fn play(url: String) -> Result<()> {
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

/// Télécharge un album en mp3 : `bandoxyde download <url> [dossier]`
/// (dossier par défaut : répertoire configuré, sinon ~/.local/share/bandoxyde/music).
fn download_cmd(url: &str, dest: Option<&str>) -> Result<()> {
    let identity = secrets::load();
    println!("Chargement de {url} …");
    let album = bandcamp::fetch_album_auth(url, identity.as_deref())?;
    let root = match dest {
        Some(d) => PathBuf::from(d),
        None => config::download_dir(),
    };
    println!("Téléchargement de « {} » ({} piste(s)) dans {} …", album.info.title, album.tracks.len(), root.display());
    let dl = offline::download_album(&album, &root)?;
    if dl.failed.is_empty() {
        println!("OK : {} ({} piste(s) mp3)", dl.dir.display(), dl.saved);
    } else {
        // Les causes ont déjà été affichées ci-dessus (`piste(s) en échec`).
        println!("Partiel : {} ({} piste(s) sur {}, {} en échec)", dl.dir.display(), dl.saved, album.tracks.len(), dl.failed.len());
    }
    println!("La prochaine lecture de cette URL se fera hors ligne depuis ce dossier.");
    Ok(())
}

/// Pré-télécharge pochettes + infos d'album de la collection/souhaits (consultation hors ligne).
fn offline_cmd(max: usize) -> Result<()> {
    let identity = require_identity()?;
    let acc = Account::new(&identity);
    let (fan, _) = acc.fan()?;
    println!("Pré-téléchargement hors ligne pour {} (max {max} éléments par liste) …", fan.username);
    let n = library::prefetch_offline(Some(&identity), fan.id, max)?;
    println!("{n} élément(s) parcourus ; caches dans ~/.cache/bandoxyde (albums/, covers/).");
    println!("Sans connexion, les onglets Collection/Souhaits restent consultables.");
    Ok(())
}

/// Lit une playlist (privée ou publique) du compte connecté.
fn play_playlist(url: String) -> Result<()> {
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

/// Liste les playlists (privées + publiques) du compte connecté.
fn playlists_cmd(count: u32) -> Result<()> {
    let identity = require_identity()?;
    let acc = Account::new(&identity);
    let (fan, _) = acc.fan()?;
    println!("Playlists de {} (fan_id {}) :", fan.username, fan.id);
    let (page, _raw) = acc.playlists(fan.id, None, count)?;
    if page.items.is_empty() {
        println!("(aucune playlist)");
    }
    for it in &page.items {
        println!("- {} [{}] {} piste(s)\n    {}", it.title, if it.is_private { "privée" } else { "publique" }, it.num_tracks, it.url);
    }
    if page.next_cursor.is_some() {
        println!("(page suivante disponible)");
    }
    Ok(())
}

/// Playlists locales : `bandoxyde local [list|new|add|rm|del|play] …`.
fn local_cmd(args: &[String]) -> Result<()> {
    let identity = secrets::load();
    let Some(action) = args.first().map(String::as_str) else {
        return local_list();
    };
    match action {
        "list" | "ls" => local_list(),
        "new" => {
            let Some(name) = args.get(1) else { bail!("usage : bandoxyde local new <nom>") };
            offline_playlists::create(name)?;
            println!("Playlist locale « {name} » créée.");
            Ok(())
        }
        "add" => {
            let (Some(name), Some(url)) = (args.get(1), args.get(2)) else {
                bail!("usage : bandoxyde local add <nom> <url d'album ou de morceau>")
            };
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
        "rename" | "mv" => {
            let (Some(old), Some(new)) = (args.get(1), args.get(2)) else { bail!("usage : bandoxyde local rename <ancien> <nouveau>") };
            offline_playlists::rename(old, new)?;
            println!("Playlist renommée en « {new} ».");
            Ok(())
        }
        "rm" => {
            let (Some(name), Some(sel)) = (args.get(1), args.get(2)) else { bail!("usage : bandoxyde local rm <nom> <url ou n°>") };
            if offline_playlists::remove_entry(name, sel)? {
                println!("Entrée retirée de « {name} ».");
            } else {
                println!("Aucune entrée correspondante dans « {name} ».");
            }
            Ok(())
        }
        "del" => {
            let Some(name) = args.get(1) else { bail!("usage : bandoxyde local del <nom>") };
            if offline_playlists::remove_playlist(name)? {
                println!("Playlist « {name} » supprimée.");
            } else {
                println!("Playlist « {name} » introuvable.");
            }
            Ok(())
        }
        "play" => {
            let Some(name) = args.get(1) else { bail!("usage : bandoxyde local play <nom>") };
            let album = offline_playlists::load_as_album(name, identity.as_deref())?;
            run_player(album)
        }
        "move" => {
            // Déplace une entrée : local move <nom> <url ou n°> <haut|bas>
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
        "move-pl" => {
            // Déplace une playlist dans la liste : local move-pl <nom> <haut|bas>
            let (Some(name), Some(dir)) = (args.get(1), args.get(2)) else { bail!("usage : bandoxyde local move-pl <nom> <haut|bas>") };
            let d = parse_dir(dir)?;
            match offline_playlists::move_playlist(name, d)? {
                Some(i) => println!("Playlist « {name} » déplacée en position {}.", i + 1),
                None => println!("Playlist « {name} » introuvable."),
            }
            Ok(())
        }
        other => bail!("action inconnue « {other} » : list | new | add | rm | del | play | rename | move | move-pl"),
    }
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

/// Recherche globale Bandcamp : `bandoxyde search <texte...> [a|t|b]`
/// (a = albums, t = morceaux, b = artistes ; rien = tout).
fn search_cmd(args: &[String]) -> Result<()> {
    let mut parts: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut filter = "";
    if let Some(last) = parts.last() {
        if matches!(*last, "a" | "t" | "b") {
            filter = last;
            parts.pop();
        }
    }
    let query = parts.join(" ");
    if query.trim().is_empty() {
        bail!("usage : bandoxyde search <texte> [a|t|b]");
    }
    let hits = discover::search(query.trim(), filter)?;
    if hits.is_empty() {
        println!("(aucun résultat pour « {query} »)");
        return Ok(());
    }
    println!("{} résultat(s) pour « {query} » :", hits.len());
    for h in &hits {
        let band = if h.band.is_empty() { String::new() } else { format!(" — {}", h.band) };
        println!("- [{}] {}{}\n    {}", h.kind.label(), h.name, band, h.url);
    }
    Ok(())
}

/// Albums et morceaux d'un artiste : `bandoxyde artist <url-artiste> [nom]` (grille #music-grid de sa page).
fn artist_cmd(args: &[String]) -> Result<()> {
    let Some(url) = args.first() else { bail!("usage : bandoxyde artist <url-artiste> [nom]") };
    let name = args.get(1).map(String::as_str).unwrap_or("artiste");
    let hits = discover::artist_albums(url, name)?;
    println!("{} sortie(s) de « {} » :", hits.len(), name);
    for h in &hits {
        println!("- [{}] {}\n    {}", h.kind.label(), h.name, h.url);
    }
    Ok(())
}

/// Discover Bandcamp : `bandoxyde discover [genre] [--sort new|top] [--tag x] [--loc texte] [--days N] [--page N] [--raw] [--legacy]`
/// (--raw : réponse brute de discover_web ; --legacy : ancienne API seulement)
/// Les filtres --loc et --days sont appliqués côté client (location_text / date de sortie).
fn discover_cmd(args: &[String]) -> Result<()> {
    let mut p = discover::DiscoverParams::default();
    let mut loc = String::new();
    let mut days: u32 = 0;
    let (mut raw, mut legacy) = (false, false);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--raw" => raw = true,
            "--legacy" => legacy = true,
            "--sort" => {
                i += 1;
                p.sort = args.get(i).cloned().unwrap_or_else(|| "top".into());
            }
            "--tag" => {
                i += 1;
                p.tag = args.get(i).cloned().unwrap_or_default();
            }
            "--page" => {
                i += 1;
                p.page = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "--days" => {
                i += 1;
                days = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "--loc" => {
                i += 1;
                let mut parts = vec![];
                while i < args.len() && !args[i].starts_with("--") {
                    parts.push(args[i].as_str());
                    i += 1;
                }
                loc = parts.join(" ");
                continue;
            }
            other if !other.starts_with("--") && p.genre == "all" => {
                p.genre = other.to_string();
            }
            _ => {}
        }
        i += 1;
    }
    if raw {
        // Réponse brute de discover_web : sert à vérifier le format réel de l'API.
        println!("{}", discover::discover_web_raw(&p, "*")?);
        return Ok(());
    }
    let page = if legacy { discover::discover(&p)? } else { discover::discover_auto(&p)? };
    let now = bandoxyde::now_secs() as i64;
    let shown = page.items.iter().filter(|it| discover::item_matches(it, &loc, days, now)).collect::<Vec<_>>();
    println!(
        "Discover — genre « {} », tri « {} »{} : {} affiché(s) sur {} (page {})",
        p.genre,
        p.sort,
        if loc.is_empty() { String::new() } else { format!(", lieu « {loc} »") },
        shown.len(),
        page.total,
        page.page
    );
    for it in shown {
        let mut extra = vec![];
        if let Some(l) = &it.location {
            extra.push(l.clone());
        }
        if let Some(r) = &it.released {
            extra.push(r.french());
        }
        let extra = if extra.is_empty() { String::new() } else { format!(" ({})", extra.join(", ")) };
        println!("- {} — {}{}\n    {}", it.title, it.artist, extra, it.url);
    }
    if p.page == 0 && page.total > page.items.len() as u64 {
        println!("(page suivante : --page 1)");
    }
    Ok(())
}

fn run_player(album: bandcamp::Album) -> Result<()> {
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

/// Éléments par liste affichés par `bandoxyde account` sans `--count`.
const DEFAULT_ACCOUNT_COUNT: u32 = 10;
/// Playlists listées par `bandoxyde playlists` sans `--count`.
const DEFAULT_PLAYLISTS_COUNT: u32 = 50;

const USAGE: &str = "usage :
  bandoxyde <url d'album ou de morceau>   lire un album
  bandoxyde login [--force]               enregistrer le cookie « identity » copié du navigateur (trousseau)
  bandoxyde account [--debug] [--count N] afficher le compte, la collection et les souhaits
  bandoxyde playlists [--count N]          lister les playlists (privées + publiques) du compte connecté
  bandoxyde playlist <url>                 lire une playlist
  bandoxyde local                          lister les playlists locales
  bandoxyde local new <nom>                créer une playlist locale
  bandoxyde local add <nom> <url>          ajouter un morceau (/track/…) ou un album (/album/…) — playlist créée si absente
  bandoxyde local rm <nom> <url|n°>       retirer une entrée d'une playlist locale
  bandoxyde local del <nom>                supprimer une playlist locale
  bandoxyde local play <nom>               lire une playlist locale
  bandoxyde local rename <old> <new>       renommer une playlist locale
  bandoxyde local move <nom> <url|n°> <haut|bas>   déplacer une entrée dans la playlist
  bandoxyde local move-pl <nom> <haut|bas>         déplacer une playlist dans la liste
  bandoxyde download <url> [dossier]       télécharger un album en mp3 (dossier par défaut : ~/.local/share/bandoxyde/music)
  bandoxyde download-dir [dossier]         voir / définir le dossier de téléchargement mp3 par défaut
  bandoxyde offline [--max N]              pré-télécharger pochettes + infos de la collection (hors ligne)
  bandoxyde search <texte> [a|t|b]         recherche globale Bandcamp (albums/morceaux/artistes)
  bandoxyde artist <url-artiste> [nom]     albums et morceaux d'un artiste (sa page Bandcamp)
  bandoxyde discover [genre] [--sort new|top] [--tag x] [--loc texte] [--days N] [--page N] [--raw|--legacy]
  bandoxyde logout                        supprimer le cookie enregistré
  bandoxyde info <url>                    infos détectées sur une page (diagnostic)
  bandoxyde location <url>                lieu lu sur la page de l'artiste + extraits du balisage (diagnostic du filtre « Lieu »)";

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
    // Seule méthode : le cookie `identity` copié du navigateur (Bandcamp bloque le login par
    // formulaire hors navigateur — reCAPTCHA Enterprise sur /login_cb). Seul le cookie est
    // enregistré, jamais de mot de passe.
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
                secrets::Stored::File(p) => {
                    println!("Trousseau indisponible : cookie enregistré dans {} (lecture réservée à ton utilisateur).", p.display())
                }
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
    let identity = require_identity()?;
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
                    println!("- {} — {} [{}] {}", it.artist, it.title, it.kind.code(), it.url.as_deref().unwrap_or("(pas de lien)"));
                }
                println!("({} élément(s) reçus, suite disponible : {})", page.items.len(), page.more_available);
            }
            Err(e) => println!("échec : {e:#}"),
        }
    }
    Ok(())
}

/// Diagnostic du filtre par lieu : lieu retenu pour la page de l'artiste + extraits bruts du balisage.
fn location_cmd(url: &str) -> Result<()> {
    let Some(origin) = locations::artist_key(url) else { bail!("adresse invalide : {url}") };
    let html = bandcamp::fetch_page(&origin, None)?;
    println!("Page lue    : {origin}");
    println!("Lieu retenu : {}", locations::parse_location(&html).unwrap_or_else(|| "(aucun)".into()));
    for needle in ["band-name-location", "class=\"location"] {
        for (n, (i, _)) in html.match_indices(needle).take(3).enumerate() {
            let start = html[..i].char_indices().rev().nth(80).map_or(0, |(b, _)| b);
            let end = html[i..].char_indices().nth(300).map_or(html.len(), |(b, _)| i + b);
            println!("\n[{needle} #{}] …{}…", n + 1, html[start..end].replace('\n', " "));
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
            let Some(url) = args.get(1) else { bail!("usage : bandoxyde info <url>") };
            let identity = secrets::load();
            let (album, keys) = bandcamp::inspect(url, identity.as_deref())?;
            let i = &album.info;
            println!("Titre    : {}\nArtiste  : {}", i.title, i.artist);
            println!("Sortie   : {}", i.release.map(|r| r.french()).unwrap_or_else(|| "(non trouvée)".into()));
            println!("Résumé   : {}", i.meta_line());
            println!("Tags     : {}", if i.tags.is_empty() { "(aucun)".to_string() } else { i.tags.join(", ") });
            println!("Pochette : {}", i.art_url.as_deref().unwrap_or("(non trouvée)"));
            println!(
                "À propos : {} caractères · Crédits : {} caractères",
                i.about.as_deref().map_or(0, |s| s.chars().count()),
                i.credits.as_deref().map_or(0, |s| s.chars().count())
            );
            println!("Flux     : {} piste(s) écoutable(s), qualité {}", album.tracks.len(), album.tracks[0].quality);
            println!("\nChamps détectés dans la page :\n{keys}");
            Ok(())
        }
        Some("location") => {
            let Some(url) = args.get(1) else { bail!("usage : bandoxyde location <url-artiste-ou-album>") };
            location_cmd(url)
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
                .unwrap_or(DEFAULT_ACCOUNT_COUNT);
            account(debug, count)
        }
        Some("playlists") => {
            let count = args
                .iter()
                .position(|a| a == "--count")
                .and_then(|i| args.get(i + 1))
                .and_then(|n| n.parse().ok())
                .unwrap_or(DEFAULT_PLAYLISTS_COUNT);
            playlists_cmd(count)
        }
        Some("playlist") => {
            let Some(url) = args.get(1) else { bail!("usage : bandoxyde playlist <url>") };
            play_playlist(url.to_string())
        }
        Some("local") => local_cmd(&args[1..]),
        Some("download") => {
            let Some(url) = args.get(1) else { bail!("usage : bandoxyde download <url> [dossier]") };
            download_cmd(url, args.get(2).map(String::as_str))
        }
        Some("download-dir") => {
            if let Some(d) = args.get(1) {
                let p = PathBuf::from(d);
                config::set_download_dir(&p)?;
                println!("Dossier de téléchargement par défaut enregistré : {}", p.display());
            } else {
                match config::load().download_dir {
                    Some(d) => println!("Dossier de téléchargement par défaut (surcharge enregistrée) : {}", d.display()),
                    None => println!("Dossier de téléchargement par défaut (valeur d'usine) : {}", config::download_dir().display()),
                }
            }
            Ok(())
        }
        Some("search") => search_cmd(&args[1..]),
        Some("discover") => discover_cmd(&args[1..]),
        Some("artist") => artist_cmd(&args[1..]),
        Some("offline") => {
            let max = args
                .iter()
                .position(|a| a == "--max" || a == "--count")
                .and_then(|i| args.get(i + 1))
                .and_then(|n| n.parse().ok())
                .unwrap_or(library::DEFAULT_PREFETCH_MAX);
            offline_cmd(max)
        }
        Some(url) => play(url.to_string()),
    }
}
