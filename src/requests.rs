//! Moteur des demandes de lecture : indépendant de l'audio, donc testé sans carte son.
//!
//! Une demande liste des pistes à essayer dans l'ordre (la piste choisie, ou les candidates de « suivant »). Le moteur prend la
//! première, la fait démarrer si ses octets sont déjà en mémoire, sinon demande son chargement (lecture du fichier ou
//! téléchargement, dans un fil à part) et rend la main (`Progress::Loading`) : le résultat revient plus tard par `Requests::finish`.
//! Une piste illisible est sautée si la demande le permet, et la suivante essayée. Ce que le moteur ne sait pas faire (accès à la
//! file, aux octets, au sink) lui est fourni par le trait `Deck`, que `Player` implémente.
//!
//! Chaque demande a un numéro (`ticket`) : le résultat d'un chargement d'une demande abandonnée (nouvelle demande, annulation) est
//! ignoré à son arrivée.

use crate::bandcamp::Track;
use anyhow::{anyhow, Result};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Avancement d'une demande de lecture (`Player::request_play`, `request_next`, `request_previous`) ou de son chargement (`poll_load`).
#[derive(Debug)]
pub enum Progress {
    /// Rien de nouveau (aucun chargement terminé, ou résultat d'une demande abandonnée).
    Idle,
    /// La piste doit être chargée : la lecture en cours continue, `poll_load` rendra le résultat.
    Loading,
    /// Une piste a démarré (son indice dans la file). Les pistes sautées en chemin sont lisibles par `drain_skipped`.
    Started(usize),
    /// Plus de piste à jouer. `auto` : la demande venait de la fin d'une piste (enchaînement automatique).
    EndOfQueue { auto: bool },
    /// La lecture demandée a échoué (flux illisible, ou toutes les pistes essayées sont illisibles). `auto` : voir `EndOfQueue`.
    Failed { error: anyhow::Error, auto: bool },
}

/// Sens de la navigation qui démarre une piste (pour tenir l'historique du mode aléatoire à jour).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Nav {
    Forward,
    Back,
}

/// Ce dont le moteur a besoin : l'accès à la file, aux octets et au sink.
pub(crate) trait Deck {
    /// Octets d'une piste prête à jouer (partagés, jamais recopiés).
    type Bytes;
    /// La piste `index` de la file, si elle existe encore.
    fn track(&self, index: usize) -> Option<Track>;
    /// Octets de `track` déjà en mémoire (pré-téléchargés), sans entrée-sortie. `None` : il faut `spawn_load`.
    fn ready_bytes(&mut self, track: &Track) -> Option<Self::Bytes>;
    /// Lance le chargement de `track` (fichier ou réseau) dans un fil : le résultat revient par `Requests::finish(ticket, …)`.
    fn spawn_load(&mut self, ticket: u64, track: Track);
    /// Démarre la piste `index` : elle devient la piste en cours et remplace (et stoppe) l'ancienne.
    fn start(&mut self, index: usize, nav: Nav, bytes: Self::Bytes) -> Result<()>;
    /// Garde l'adresse de flux renouvelée de la piste `index`.
    fn renew_url(&mut self, index: usize, url: String);
}

/// Demande en cours : pistes à essayer, dans l'ordre. La première est celle qui se charge.
struct Pending {
    ticket: u64,
    todo: VecDeque<(usize, Nav)>,
    /// Vrai : une piste illisible est sautée et la suivante essayée ; faux : l'échec est rendu tel quel.
    skip_errors: bool,
    /// Vrai : la demande vient de la fin d'une piste (enchaînement automatique), non d'une commande de la personne.
    auto: bool,
}

/// État des demandes de lecture : la demande en attente, le numéro de la dernière, les pistes sautées.
#[derive(Default)]
pub(crate) struct Requests {
    pending: Option<Pending>,
    ticket: u64,
    /// Copie partagée du numéro de la demande vivante (voir `live_ticket`) : celui de la dernière demande, changé par une annulation.
    live: Arc<AtomicU64>,
    skipped: Vec<String>,
}

impl Requests {
    /// Une demande attend-elle un chargement ?
    pub(crate) fn is_loading(&self) -> bool {
        self.pending.is_some()
    }

    /// Numéro de la demande vivante, lisible depuis un fil de chargement : tant qu'il vaut le `ticket` du fil, la demande n'a été ni
    /// remplacée ni annulée. Un fil dont le numéro a changé n'a plus de raison de toucher au réseau ; son résultat serait ignoré.
    pub(crate) fn live_ticket(&self) -> Arc<AtomicU64> {
        self.live.clone()
    }

    /// Abandonne la demande en attente (la lecture en cours n'est pas touchée).
    pub(crate) fn cancel(&mut self) {
        self.pending = None;
        self.ticket += 1; // plus aucun fil en cours ne porte le numéro vivant
        self.live.store(self.ticket, Ordering::SeqCst);
    }

    /// Titres des pistes sautées par la dernière demande (flux illisible), vidés au passage.
    pub(crate) fn drain_skipped(&mut self) -> Vec<String> {
        std::mem::take(&mut self.skipped)
    }

    /// Ouvre une demande : `todo` = pistes à essayer dans l'ordre. Elle abandonne la précédente.
    pub(crate) fn begin<D: Deck>(&mut self, deck: &mut D, todo: Vec<(usize, Nav)>, skip_errors: bool, auto: bool) -> Progress {
        self.ticket += 1;
        self.live.store(self.ticket, Ordering::SeqCst);
        self.skipped.clear();
        self.pending = Some(Pending { ticket: self.ticket, todo: todo.into(), skip_errors, auto });
        self.advance(deck)
    }

    /// Traite le résultat d'un chargement (octets, adresse de flux renouvelée). `None` : il répondait à une demande abandonnée.
    pub(crate) fn finish<D: Deck>(&mut self, deck: &mut D, ticket: u64, result: Result<(D::Bytes, Option<String>)>) -> Option<Progress> {
        let (index, nav) = match &self.pending {
            Some(p) if p.ticket == ticket => p.todo.front().copied()?,
            _ => return None,
        };
        let started = match result {
            Ok((bytes, fresh)) => {
                if let Some(url) = fresh {
                    deck.renew_url(index, url);
                }
                deck.start(index, nav, bytes)
            }
            Err(e) => Err(e),
        };
        match started {
            Ok(()) => {
                self.pending = None;
                Some(Progress::Started(index))
            }
            Err(e) => Some(self.fail_front(&*deck, index, e).unwrap_or_else(|| self.advance(deck))),
        }
    }

    /// Fait avancer la demande en cours jusqu'à sa prochaine étape : une piste démarre, un chargement est lancé, ou plus aucune
    /// piste n'est à essayer.
    fn advance<D: Deck>(&mut self, deck: &mut D) -> Progress {
        loop {
            let (ticket, auto, next) = match &self.pending {
                Some(p) => (p.ticket, p.auto, p.todo.front().copied()),
                None => return Progress::Idle,
            };
            let Some((index, nav)) = next else {
                self.pending = None;
                return if self.skipped.is_empty() {
                    Progress::EndOfQueue { auto }
                } else {
                    Progress::Failed { error: anyhow!("pistes illisibles : {}", self.skipped.join(" ; ")), auto }
                };
            };
            let Some(track) = deck.track(index) else {
                self.drop_front(); // l'indice ne désigne plus rien (file remplacée)
                continue;
            };
            let Some(bytes) = deck.ready_bytes(&track) else {
                deck.spawn_load(ticket, track);
                return Progress::Loading;
            };
            match deck.start(index, nav, bytes) {
                Ok(()) => {
                    self.pending = None;
                    return Progress::Started(index);
                }
                Err(e) => {
                    if let Some(done) = self.fail_front(&*deck, index, e) {
                        return done;
                    }
                }
            }
        }
    }

    /// Enregistre l'échec de la piste `index`, en tête de la demande. `Some` : échec définitif (l'erreur est rendue telle quelle) ;
    /// `None` : la piste est sautée (son titre ira dans `drain_skipped`), à l'appelant d'essayer la suivante.
    fn fail_front<D: Deck>(&mut self, deck: &D, index: usize, error: anyhow::Error) -> Option<Progress> {
        let (skip, auto) = self.pending.as_ref().map_or((false, false), |p| (p.skip_errors, p.auto));
        if !skip {
            self.pending = None;
            return Some(Progress::Failed { error, auto });
        }
        let title = deck.track(index).map(|t| t.title).unwrap_or_default();
        self.skipped.push(format!("{title} ({error:#})"));
        self.drop_front();
        None
    }

    /// Retire de la demande en cours la piste en tête.
    fn drop_front(&mut self) {
        if let Some(p) = self.pending.as_mut() {
            p.todo.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Faux lecteur : des pistes numérotées de 0 à `tracks - 1` dont les octets sont leur propre numéro.
    #[derive(Default)]
    struct FakeDeck {
        tracks: usize,
        /// Pistes dont les octets sont déjà en mémoire.
        ready: HashSet<usize>,
        /// Pistes qui refusent de démarrer (décodage impossible).
        broken: HashSet<usize>,
        started: Vec<(usize, Nav)>,
        spawned: Vec<(u64, usize)>,
        renewed: Vec<(usize, String)>,
    }

    fn fake(tracks: usize, ready: &[usize], broken: &[usize]) -> FakeDeck {
        FakeDeck { tracks, ready: ready.iter().copied().collect(), broken: broken.iter().copied().collect(), ..Default::default() }
    }

    impl Deck for FakeDeck {
        type Bytes = usize;
        fn track(&self, index: usize) -> Option<Track> {
            (index < self.tracks).then(|| Track {
                number: index as u32,
                title: format!("T{index}"),
                artist: "A".into(),
                album: "B".into(),
                duration_secs: 1.0,
                stream_url: format!("u{index}"),
                quality: "mp3-128".into(),
                url: None,
                art_url: None,
                album_url: None,
                local_file: None,
            })
        }
        fn ready_bytes(&mut self, track: &Track) -> Option<usize> {
            let i = track.number as usize;
            self.ready.contains(&i).then_some(i)
        }
        fn spawn_load(&mut self, ticket: u64, track: Track) {
            self.spawned.push((ticket, track.number as usize));
        }
        fn start(&mut self, index: usize, nav: Nav, _: usize) -> Result<()> {
            if self.broken.contains(&index) {
                return Err(anyhow!("flux illisible"));
            }
            self.started.push((index, nav));
            Ok(())
        }
        fn renew_url(&mut self, index: usize, url: String) {
            self.renewed.push((index, url));
        }
    }

    const FWD: Nav = Nav::Forward;

    #[test]
    fn numero_vivant_suit_la_derniere_demande_et_son_annulation() {
        let mut d = fake(3, &[], &[]); // aucune piste prête : chaque demande lance un chargement
        let mut r = Requests::default();
        let live = r.live_ticket();
        r.begin(&mut d, vec![(0, FWD)], false, false);
        let premier = d.spawned[0].0;
        assert_eq!(live.load(Ordering::SeqCst), premier, "la demande en cours est la vivante");
        r.begin(&mut d, vec![(1, FWD)], false, false);
        let second = d.spawned[1].0;
        assert_ne!(live.load(Ordering::SeqCst), premier, "une nouvelle demande abandonne la précédente");
        assert_eq!(live.load(Ordering::SeqCst), second);
        r.cancel();
        assert_ne!(live.load(Ordering::SeqCst), second, "une annulation abandonne la demande en cours");
    }

    #[test]
    fn piste_deja_prete_demarre_aussitot() {
        let mut d = fake(3, &[1], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(1, FWD)], false, false), Progress::Started(1)));
        assert_eq!(d.started, [(1, FWD)]);
        assert!(d.spawned.is_empty());
        assert!(!r.is_loading());
    }

    #[test]
    fn piste_a_charger_demarre_a_la_fin_du_chargement() {
        let mut d = fake(3, &[], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(2, FWD)], false, false), Progress::Loading));
        assert!(r.is_loading());
        assert_eq!(d.spawned, [(1, 2)]);
        assert!(d.started.is_empty(), "rien ne démarre avant la fin du chargement");
        let step = r.finish(&mut d, 1, Ok((2, Some("fresh".into()))));
        assert!(matches!(step, Some(Progress::Started(2))));
        assert_eq!(d.started, [(2, FWD)]);
        assert_eq!(d.renewed, [(2, "fresh".to_string())]);
        assert!(!r.is_loading());
    }

    #[test]
    fn echec_d_une_demande_de_la_personne_n_essaie_pas_la_suivante() {
        let mut d = fake(3, &[0, 1], &[0]);
        let mut r = Requests::default();
        let step = r.begin(&mut d, vec![(0, FWD), (1, FWD)], false, false);
        assert!(matches!(&step, Progress::Failed { auto: false, error } if error.to_string() == "flux illisible"));
        assert!(d.started.is_empty());
        assert!(!r.is_loading());
    }

    #[test]
    fn piste_illisible_sautee_puis_suivante_demarree() {
        let mut d = fake(3, &[0, 1], &[0]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD), (1, FWD)], true, true), Progress::Started(1)));
        assert_eq!(d.started, [(1, FWD)]);
        assert_eq!(r.drain_skipped(), ["T0 (flux illisible)"]);
        assert!(r.drain_skipped().is_empty(), "vidées au passage");
    }

    #[test]
    fn toutes_illisibles_echec_avec_les_titres_et_l_origine_de_la_demande() {
        let mut d = fake(2, &[0, 1], &[0, 1]);
        let mut r = Requests::default();
        let step = r.begin(&mut d, vec![(0, FWD), (1, FWD)], true, true);
        assert!(matches!(&step, Progress::Failed { auto: true, error } if error.to_string().starts_with("pistes illisibles : T0 (")));
        assert!(!r.is_loading());
    }

    #[test]
    fn rien_a_essayer_ou_indice_hors_file_fin_de_file() {
        let mut d = fake(3, &[], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![], true, true), Progress::EndOfQueue { auto: true }));
        assert!(matches!(r.begin(&mut d, vec![(9, FWD)], true, false), Progress::EndOfQueue { auto: false }));
        assert!(!r.is_loading());
    }

    #[test]
    fn chargement_en_echec_saute_la_piste_et_charge_la_suivante() {
        let mut d = fake(3, &[], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD), (1, FWD)], true, false), Progress::Loading));
        // La piste 0 est introuvable : la 1 est chargée à son tour, dans la même demande.
        let step = r.finish(&mut d, 1, Err(anyhow!("404")));
        assert!(matches!(step, Some(Progress::Loading)));
        assert_eq!(d.spawned, [(1, 0), (1, 1)]);
        let step = r.finish(&mut d, 1, Ok((1, None)));
        assert!(matches!(step, Some(Progress::Started(1))));
        assert_eq!(r.drain_skipped(), ["T0 (404)"]);
    }

    #[test]
    fn resultat_d_une_demande_abandonnee_ignore() {
        let mut d = fake(3, &[], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD)], false, false), Progress::Loading));
        assert!(matches!(r.begin(&mut d, vec![(1, FWD)], false, false), Progress::Loading));
        assert!(r.finish(&mut d, 1, Ok((0, None))).is_none(), "la première demande a été remplacée");
        assert!(d.started.is_empty() && r.is_loading());
        assert!(matches!(r.finish(&mut d, 2, Ok((1, None))), Some(Progress::Started(1))));
        assert_eq!(d.started, [(1, FWD)]);
    }

    #[test]
    fn annulation_ignore_le_resultat_a_venir() {
        let mut d = fake(2, &[], &[]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD)], false, false), Progress::Loading));
        r.cancel();
        assert!(!r.is_loading());
        assert!(r.finish(&mut d, 1, Ok((0, None))).is_none());
        assert!(d.started.is_empty());
    }

    #[test]
    fn echec_au_demarrage_apres_chargement_est_un_echec_de_la_piste() {
        let mut d = fake(2, &[], &[0]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD)], false, false), Progress::Loading));
        let step = r.finish(&mut d, 1, Ok((0, None)));
        assert!(matches!(&step, Some(Progress::Failed { auto: false, .. })));
        assert!(!r.is_loading());
    }

    #[test]
    fn nouvelle_demande_repart_de_zero() {
        let mut d = fake(3, &[0, 1, 2], &[0]);
        let mut r = Requests::default();
        assert!(matches!(r.begin(&mut d, vec![(0, FWD), (1, FWD)], true, false), Progress::Started(1)));
        assert!(matches!(r.begin(&mut d, vec![(2, Nav::Back)], false, false), Progress::Started(2)));
        assert!(r.drain_skipped().is_empty(), "les pistes sautées de la demande précédente sont oubliées");
        assert_eq!(d.started, [(1, FWD), (2, Nav::Back)]);
    }
}
