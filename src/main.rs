//! Client terminal `bandoxyde` : lit un album ou une playlist dans le terminal (commandes au clavier) et propose des
//! sous-commandes (info, discover, compte, playlists du compte, playlists locales, téléchargement hors ligne).
//! La logique vit dans le noyau (`src/lib.rs`) ; les sous-commandes sont dans `src/cli/`. Ce fichier ne garde que l'aide (`USAGE`) et
//! l'aiguillage vers la bonne sous-commande.

mod cli;

use anyhow::{bail, Result};
use bandoxyde::{library, secrets};
use cli::{
    account_cmd, artist_cmd, discover_cmd, download_cmd, download_dir_cmd, feed_cmd, flag_number, has_flag, info_cmd, local_cmd,
    location_cmd, login, offline_cmd, play, play_playlist, playlists_cmd, search_cmd,
};

/// Éléments par liste affichés par `bandoxyde account` sans `--count`.
const DEFAULT_ACCOUNT_COUNT: u32 = 10;

/// Playlists listées par `bandoxyde playlists` sans `--count`.
const DEFAULT_PLAYLISTS_COUNT: u32 = 50;

/// Pages du flux lues par `bandoxyde feed` sans `--pages`.
const DEFAULT_FEED_PAGES: u32 = 1;

const USAGE: &str = "usage :
  bandoxyde <url d'album ou de morceau>   lire un album
  bandoxyde login [--force]               enregistrer le cookie « identity » copié du navigateur (trousseau)
  bandoxyde account [--debug] [--count N] afficher le compte, la collection et les souhaits
  bandoxyde playlists [--count N]          lister les playlists (privées + publiques) du compte connecté
  bandoxyde feed [--pages N] [--raw]       afficher le flux du compte (sorties des artistes suivis, suggestions) ; --raw : réponse brute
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
  bandoxyde download <url> [dossier]       télécharger un album en mp3 (dossier par défaut : voir `bandoxyde download-dir`)
  bandoxyde download-dir [dossier]         voir / définir le dossier de téléchargement mp3 par défaut
  bandoxyde offline [--max N]              pré-télécharger pochettes + infos de la collection (hors ligne)
  bandoxyde search <texte> [a|t|b]         recherche globale Bandcamp (albums/morceaux/artistes)
  bandoxyde artist <url-artiste> [nom]     albums et morceaux d'un artiste (sa page Bandcamp)
  bandoxyde discover [genre] [--sort new|top] [--tag x] [--loc texte] [--days N] [--page N] [--raw|--legacy]
  bandoxyde logout                        supprimer le cookie enregistré et les caches du compte
  bandoxyde info <url>                    infos détectées sur une page (diagnostic)
  bandoxyde location <url>                lieu lu sur la page de l'artiste + extraits du balisage (diagnostic du filtre « Lieu »)";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("-h") | Some("--help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("info") => {
            let Some(url) = args.get(1) else { bail!("usage : bandoxyde info <url>") };
            info_cmd(url)
        }
        Some("location") => {
            let Some(url) = args.get(1) else { bail!("usage : bandoxyde location <url-artiste-ou-album>") };
            location_cmd(url)
        }
        Some("login") => login(has_flag(&args, &["--force"])),
        Some("logout") => {
            let cookie = secrets::delete();
            library::clear(); // même nettoyage que l'interface : listes, tags, lieux, infos d'album et pochettes du compte
            if let Err(e) = cookie {
                println!("Caches du compte effacés.");
                return Err(e); // le cookie, lui, est peut-être resté : ne pas annoncer une déconnexion réussie
            }
            println!("Cookie supprimé ; caches du compte effacés.");
            Ok(())
        }
        Some("account") => account_cmd(has_flag(&args, &["--debug"]), flag_number(&args, &["--count"]).unwrap_or(DEFAULT_ACCOUNT_COUNT)),
        Some("playlists") => playlists_cmd(flag_number(&args, &["--count"]).unwrap_or(DEFAULT_PLAYLISTS_COUNT)),
        Some("feed") => feed_cmd(flag_number(&args, &["--pages"]).unwrap_or(DEFAULT_FEED_PAGES), has_flag(&args, &["--raw"])),
        Some("playlist") => {
            let Some(url) = args.get(1) else { bail!("usage : bandoxyde playlist <url>") };
            play_playlist(url.to_string())
        }
        Some("local") => local_cmd(&args[1..]),
        Some("download") => {
            let Some(url) = args.get(1) else { bail!("usage : bandoxyde download <url> [dossier]") };
            download_cmd(url, args.get(2).map(String::as_str))
        }
        Some("download-dir") => download_dir_cmd(args.get(1).map(String::as_str)),
        Some("search") => search_cmd(&args[1..]),
        Some("discover") => discover_cmd(&args[1..]),
        Some("artist") => artist_cmd(&args[1..]),
        Some("offline") => offline_cmd(flag_number(&args, &["--max", "--count"]).unwrap_or(library::DEFAULT_PREFETCH_MAX)),
        // Une adresse (http ou https) se lit comme un album ; tout autre mot est une commande inconnue (faute de frappe).
        Some(url) if url.starts_with("https://") || url.starts_with("http://") => play(url.to_string()),
        Some(other) => bail!("commande inconnue : « {other} »\n\n{USAGE}"),
    }
}
