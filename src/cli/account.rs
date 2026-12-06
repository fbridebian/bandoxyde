//! Le compte Bandcamp : `bandoxyde login`, `account`, `playlists` et `offline` (cookie `identity`, collection, souhaits, playlists).

use anyhow::{anyhow, bail, Result};
use bandoxyde::account::{Account, ListKind};
use bandoxyde::{library, secrets};
use std::io::IsTerminal;

/// Cookie du compte enregistré, ou une erreur qui indique comment s'identifier.
pub(crate) fn require_identity() -> Result<String> {
    secrets::load().ok_or_else(|| anyhow!("aucun cookie enregistré : lance d'abord `bandoxyde login`"))
}

/// Pré-télécharge pochettes + infos d'album de la collection/souhaits (consultation hors ligne).
pub(crate) fn offline_cmd(max: usize) -> Result<()> {
    let identity = require_identity()?;
    let acc = Account::new(&identity);
    let (fan, _) = acc.fan()?;
    println!("Pré-téléchargement hors ligne pour {} (max {max} éléments par liste) …", fan.username);
    let n = library::prefetch_offline(Some(&identity), fan.id, max)?;
    match library::cache_dir() {
        Some(dir) => println!("{n} élément(s) parcourus ; caches dans {} (albums/, covers/).", dir.display()),
        None => println!("{n} élément(s) parcourus."),
    }
    println!("Sans connexion, les onglets Collection/Souhaits restent consultables.");
    Ok(())
}

/// Liste les playlists (privées + publiques) du compte connecté.
pub(crate) fn playlists_cmd(count: u32) -> Result<()> {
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

pub(crate) fn account_cmd(debug: bool, count: u32) -> Result<()> {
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
