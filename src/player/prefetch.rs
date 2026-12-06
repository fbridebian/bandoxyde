//! Octets audio et pré-téléchargement : `AudioBytes` (octets partagés sans copie), `Prefetch` (tampon de la piste suivante, repéré
//! par la clé de la piste) et `track_bytes` (lecture d'une piste, fichier local ou flux, avec renouvellement d'une adresse expirée).

use crate::bandcamp::{self, Track};
use crate::fsutil::read_file_in;
use crate::lock::lock_or_recover;
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Nombre maximal de tentatives de pré-téléchargement par piste : évite de marteler
/// une URL morte (souvent expirée) à chaque tick de la boucle d'interface.
const MAX_PREFETCH_TRIES: u32 = 3;
/// Attente maximale d'un pré-téléchargement en cours que l'on veut jouer (`Prefetch::take_or_wait`) : passé ce délai, on
/// télécharge la piste soi-même plutôt que d'attendre un fil qui se serait perdu.
const PREFETCH_WAIT: Duration = Duration::from_secs(90);
/// Intervalle de vérification pendant cette attente.
const PREFETCH_POLL: Duration = Duration::from_millis(50);

/// La boucle d'interface relance `prefetch_next` tant que la piste n'est pas prête :
/// au-delà de MAX_PREFETCH_TRIES échecs, on abandonne (la piste sera sautée à l'avance auto).
pub(super) fn retry_prefetch(tries: u32) -> bool {
    tries < MAX_PREFETCH_TRIES
}

/// Identité d'une piste pour le pré-téléchargement : son fichier local, sinon son adresse de flux.
/// Deux pistes différentes n'ont jamais la même clé ; le numéro dans la file n'est PAS une identité
/// (il change dès que la file est remplacée).
pub(super) fn track_key(t: &Track) -> String {
    match &t.local_file {
        Some(p) => format!("file:{}", p.display()),
        None => format!("url:{}", t.stream_url),
    }
}

/// Octets d'une piste, partagés entre le lecteur, le tampon de pré-téléchargement et le décodeur sans jamais être recopiés :
/// le `Vec<u8>` lu ou téléchargé est simplement placé dans un `Arc` (alors que `Arc<[u8]>::from(Vec<u8>)` recopie tout le tampon).
#[derive(Clone)]
pub(crate) struct AudioBytes(Arc<Vec<u8>>);

impl From<Vec<u8>> for AudioBytes {
    fn from(v: Vec<u8>) -> Self {
        Self(Arc::new(v))
    }
}

impl AsRef<[u8]> for AudioBytes {
    /// Permet `Cursor::new(bytes)`, donc `Decoder::new` sans copie.
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Pré-téléchargement de la piste suivante. Tout est repéré par la CLÉ de la piste, jamais par son
/// index : des octets téléchargés pour l'ancienne file ne peuvent donc pas être joués à la place d'une
/// piste de la nouvelle (ni fausser ses compteurs d'échecs).
#[derive(Default)]
pub(super) struct Prefetch {
    slot: Mutex<Option<(String, AudioBytes)>>,
    fails: Mutex<HashMap<String, u32>>,
    inflight: Mutex<HashSet<String>>,
}

impl Prefetch {
    pub(super) fn put(&self, key: String, bytes: AudioBytes) {
        *lock_or_recover(&self.slot) = Some((key, bytes));
    }
    /// Prend les octets si, et seulement si, ils sont ceux de `key` (sinon le tampon reste intact).
    pub(super) fn take_for(&self, key: &str) -> Option<AudioBytes> {
        let mut g = lock_or_recover(&self.slot);
        if g.as_ref().is_some_and(|(k, _)| k == key) {
            g.take().map(|(_, b)| b)
        } else {
            None
        }
    }
    /// Prend les octets de `key`. Si leur pré-téléchargement est en cours, attend qu'il se termine (au plus `PREFETCH_WAIT`)
    /// plutôt que de télécharger deux fois la même piste. `None` : rien de prêt (pas de pré-téléchargement, ou échec).
    /// Ne tient aucun verrou pendant l'attente.
    pub(super) fn take_or_wait(&self, key: &str) -> Option<AudioBytes> {
        let deadline = std::time::Instant::now() + PREFETCH_WAIT;
        loop {
            if let Some(b) = self.take_for(key) {
                return Some(b);
            }
            if !self.is_inflight(key) {
                // Le fil dépose les octets (`put`) AVANT de se retirer (`end`) : un dernier essai évite de manquer une arrivée
                // survenue entre les deux vérifications.
                return self.take_for(key);
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(PREFETCH_POLL);
        }
    }
    fn is_inflight(&self, key: &str) -> bool {
        lock_or_recover(&self.inflight).contains(key)
    }
    pub(super) fn peek_for(&self, key: &str) -> Option<AudioBytes> {
        let g = lock_or_recover(&self.slot);
        g.as_ref().filter(|(k, _)| k == key).map(|(_, b)| b.clone())
    }
    pub(super) fn has(&self, key: &str) -> bool {
        lock_or_recover(&self.slot).as_ref().is_some_and(|(k, _)| k == key)
    }
    pub(super) fn clear_slot(&self) {
        *lock_or_recover(&self.slot) = None;
    }
    pub(super) fn tries(&self, key: &str) -> u32 {
        lock_or_recover(&self.fails).get(key).copied().unwrap_or(0)
    }
    pub(super) fn bump(&self, key: &str) {
        *lock_or_recover(&self.fails).entry(key.to_string()).or_insert(0) += 1;
    }
    pub(super) fn clear_fails(&self) {
        lock_or_recover(&self.fails).clear();
    }
    /// Réserve le téléchargement de `key` ; `false` s'il est déjà en cours (pas de doublon).
    pub(super) fn begin(&self, key: &str) -> bool {
        lock_or_recover(&self.inflight).insert(key.to_string())
    }
    pub(super) fn end(&self, key: &str) {
        lock_or_recover(&self.inflight).remove(key);
    }
}

/// Retrouve `wanted` parmi les pistes (fraîches) d'une page : par titre d'abord, puis par numéro ;
/// une page qui ne contient qu'un morceau ne peut désigner que celui-là.
fn pick_fresh<'a>(list: &'a [Track], wanted: &Track) -> Option<&'a Track> {
    let norm = |s: &str| s.trim().to_lowercase();
    list.iter()
        .find(|x| norm(&x.title) == norm(&wanted.title))
        .or_else(|| list.iter().find(|x| x.number == wanted.number))
        .or_else(|| (list.len() == 1).then(|| &list[0]))
}

/// Lit le mp3 local `path` : un fichier ordinaire (ni tube ni périphérique) d'au plus `MAX_DOWNLOAD_BYTES` (le plafond d'un mp3 téléchargé : il reste
/// lisible), dans l'un des dossiers `roots` (liens symboliques résolus). Le chemin vient d'un `album.json` que l'on ne peut pas croire sur parole
/// quand le dossier est partagé (NAS) : mêmes gardes que les pochettes locales (`covers.rs`), par `fsutil::read_file_in`.
fn read_local_track(path: &Path, roots: &[PathBuf]) -> Result<AudioBytes> {
    read_file_in(path, roots, bandcamp::MAX_DOWNLOAD_BYTES, "piste locale").map(AudioBytes::from)
}

/// Octets d'une piste lisibles sans réseau : fichier mp3 local (`local_file`, ou album téléchargé retrouvé par l'index
/// hors ligne), lu par `read_local_track`. `None` : la piste doit être téléchargée (y compris quand le fichier retrouvé par l'index est refusé).
fn local_bytes(t: &Track) -> Option<Result<AudioBytes>> {
    let roots = crate::offline::offline_roots();
    if let Some(p) = &t.local_file {
        return Some(read_local_track(p, &roots));
    }
    // Album téléchargé et retrouvé sur disque (file chargée depuis le réseau, donc sans `local_file`) :
    // on lit toujours le fichier local, jamais le réseau.
    let bytes = crate::offline::find_local_track(t, &roots).and_then(|p| read_local_track(&p, &roots).ok())?;
    Some(Ok(bytes))
}

/// Octets d'une piste : fichier mp3 local (voir `local_bytes`) s'il existe, sinon flux téléchargé. Bloque le temps du réseau :
/// le lecteur l'appelle donc toujours depuis un fil de chargement (`Deck::spawn_load`), jamais depuis le thread audio.
///
/// Les adresses de flux sont signées et finissent par expirer. Si le téléchargement échoue, on relit
/// la page d'origine (une seule fois) pour obtenir une adresse fraîche. Renvoie aussi cette nouvelle
/// adresse quand elle a dû être renouvelée, pour que l'appelant la garde.
pub(super) fn track_bytes(t: &Track, identity: Option<&str>) -> Result<(AudioBytes, Option<String>)> {
    if let Some(local) = local_bytes(t) {
        return local.map(|bytes| (bytes, None));
    }
    let first = match bandcamp::download(&t.stream_url) {
        Ok(b) => return Ok((b.into(), None)),
        Err(e) => e,
    };
    // Pas de page connue, page illisible ou même adresse : on renvoie l'erreur d'origine.
    let Some(page) = t.url.as_deref().or(t.album_url.as_deref()) else { return Err(first) };
    let fresh = bandcamp::fetch_album_auth(page, identity)
        .ok()
        .and_then(|a| pick_fresh(&a.tracks, t).map(|x| x.stream_url.clone()))
        .filter(|u| u != &t.stream_url);
    let Some(url) = fresh else { return Err(first) };
    let bytes = bandcamp::download(&url)?;
    Ok((bytes.into(), Some(url)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(n: u32, title: &str, url: &str) -> Track {
        Track {
            number: n,
            title: title.into(),
            artist: "A".into(),
            album: "B".into(),
            duration_secs: 1.0,
            stream_url: url.into(),
            quality: "mp3-128".into(),
            url: None,
            art_url: None,
            album_url: None,
            local_file: None,
        }
    }

    fn bytes(tag: u8) -> AudioBytes {
        vec![tag; 4].into()
    }

    #[test]
    fn octets_partages_sans_copie() {
        let v = vec![7_u8; 1024];
        let ptr = v.as_ptr();
        let b = AudioBytes::from(v);
        assert_eq!(b.as_ref().as_ptr(), ptr, "la conversion ne doit pas recopier le tampon");
        assert_eq!(b.clone().as_ref().as_ptr(), ptr, "le clone partage le même tampon");
    }

    #[test]
    fn reessais_de_prechargement_plafonnes() {
        assert!(retry_prefetch(0));
        assert!(retry_prefetch(MAX_PREFETCH_TRIES - 1));
        assert!(!retry_prefetch(MAX_PREFETCH_TRIES));
    }

    #[test]
    fn prechargement_associe_par_identite_de_piste_pas_par_indice() {
        let p = Prefetch::default();
        p.put(track_key(&track(2, "A2", "https://a/2")), bytes(1));
        // Une autre file, une autre piste : même position, mais pas les mêmes octets.
        let other = track_key(&track(2, "B2", "https://b/2"));
        assert!(p.take_for(&other).is_none(), "ne doit jamais rendre les octets d'une autre piste");
        assert!(p.peek_for(&other).is_none());
        assert!(!p.has(&other));
        // Le tampon est resté intact pour la bonne piste.
        let mine = track_key(&track(2, "A2", "https://a/2"));
        assert!(p.has(&mine));
        assert_eq!(p.peek_for(&mine).unwrap().as_ref(), &[1, 1, 1, 1]);
        assert_eq!(p.take_for(&mine).unwrap().as_ref(), &[1, 1, 1, 1]);
        assert!(p.take_for(&mine).is_none(), "les octets ne se prennent qu'une fois");
    }

    #[test]
    fn prechargement_effacement_et_ecrasement() {
        let p = Prefetch::default();
        p.put("k1".into(), bytes(1));
        p.put("k2".into(), bytes(2)); // un seul tampon : le plus récent gagne
        assert!(!p.has("k1") && p.has("k2"));
        p.clear_slot();
        assert!(!p.has("k2"));
    }

    #[test]
    fn take_or_wait_attend_un_prechargement_en_cours() {
        let p = Arc::new(Prefetch::default());
        assert!(p.take_or_wait("a").is_none(), "rien de prêt ni en cours : pas d'attente");
        p.put("a".into(), vec![1, 2, 3].into());
        assert!(p.take_or_wait("a").is_some());
        assert!(p.take_or_wait("a").is_none(), "les octets ne sont pris qu'une fois");
        // Téléchargement en cours dans un autre fil : on l'attend.
        assert!(p.begin("b"));
        let pf = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            pf.put("b".into(), vec![9].into());
            pf.end("b");
        });
        assert!(p.take_or_wait("b").is_some());
        t.join().unwrap();
        // Téléchargement en cours qui échoue : l'attente s'arrête, à l'appelant de télécharger lui-même.
        assert!(p.begin("c"));
        let pf = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            pf.bump("c");
            pf.end("c");
        });
        assert!(p.take_or_wait("c").is_none());
        t.join().unwrap();
    }

    #[test]
    fn echecs_de_prechargement_par_piste_et_sans_doublon_de_telechargement() {
        let p = Prefetch::default();
        assert_eq!(p.tries("a"), 0);
        p.bump("a");
        p.bump("a");
        p.bump("b");
        assert_eq!((p.tries("a"), p.tries("b")), (2, 1)); // compteurs indépendants par piste
        p.clear_fails();
        assert_eq!(p.tries("a"), 0);
        assert!(p.begin("a"), "premier téléchargement autorisé");
        assert!(!p.begin("a"), "pas de second téléchargement identique en parallèle");
        assert!(p.begin("b"));
        p.end("a");
        assert!(p.begin("a"), "de nouveau possible une fois le premier terminé");
    }

    #[test]
    fn piste_locale_lue_seulement_dans_les_dossiers_connus_et_si_c_est_un_fichier_ordinaire() {
        let base = std::env::temp_dir().join(format!("bandoxyde-test-prefetch-local-{}", std::process::id()));
        let (root, other) = (base.join("racine"), base.join("autre"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(root.join("01.mp3"), b"ID3").unwrap();
        std::fs::write(other.join("02.mp3"), b"ID3").unwrap();
        let roots = [root.clone()];
        assert_eq!(read_local_track(&root.join("01.mp3"), &roots).unwrap().as_ref(), b"ID3");
        assert!(read_local_track(&other.join("02.mp3"), &roots).is_err(), "fichier hors des dossiers de téléchargement");
        // Un `album.json` partagé peut nommer une piste qui est un lien vers un périphérique (lecture sans fin) ou vers l'extérieur.
        std::os::unix::fs::symlink("/dev/zero", root.join("03.mp3")).unwrap();
        assert!(read_local_track(&root.join("03.mp3"), &roots).is_err(), "lien vers /dev/zero");
        std::os::unix::fs::symlink(other.join("02.mp3"), root.join("04.mp3")).unwrap();
        assert!(read_local_track(&root.join("04.mp3"), &roots).is_err(), "lien vers l'extérieur");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn track_key_distingue_flux_et_fichiers_locaux() {
        let a = track(1, "x", "https://a/1");
        let mut b = track(1, "x", "https://b/1");
        assert_ne!(track_key(&a), track_key(&b));
        b.local_file = Some("/tmp/x.mp3".into());
        assert!(track_key(&b).starts_with("file:"));
        assert_ne!(track_key(&a), track_key(&b));
    }

    #[test]
    fn choix_du_frais_par_titre_puis_numero_puis_unique() {
        let page = vec![track(1, "Un", "u1"), track(2, "Deux", "u2"), track(3, "Trois", "u3")];
        // titre identique (casse et espaces ignorés), même si le numéro a changé
        assert_eq!(pick_fresh(&page, &track(9, "  deux ", "")).unwrap().stream_url, "u2");
        // titre modifié : repli sur le numéro
        assert_eq!(pick_fresh(&page, &track(3, "Trois (remaster)", "")).unwrap().stream_url, "u3");
        // ni titre ni numéro : introuvable
        assert!(pick_fresh(&page, &track(7, "Inconnu", "")).is_none());
        assert!(pick_fresh(&[], &track(1, "Un", "")).is_none());
        // page d'un seul morceau : c'est forcément lui
        let single = vec![track(1, "Titre actuel", "fresh")];
        assert_eq!(pick_fresh(&single, &track(5, "Ancien titre", "")).unwrap().stream_url, "fresh");
    }
}
