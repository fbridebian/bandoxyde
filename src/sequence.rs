//! Ordre de lecture : suivant / précédent, lecture aléatoire sans répétition, répétition.
//!
//! Logique pure (aucun accès audio ni réseau) : elle est testée à part du lecteur.
//!
//! Lecture aléatoire « en sac » : à chaque cycle, chaque piste est jouée une seule fois, dans un
//! ordre tiré au hasard ; un historique permet de revenir en arrière (« précédent »). Le cycle suivant
//! ne démarre que si la répétition de toute la file est activée.

/// Mode de répétition en fin de file / de piste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl RepeatMode {
    /// Mode suivant : Off → All → One → Off.
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
    /// Libellé français du mode.
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "répétition désactivée",
            Self::All => "répéter toute la file",
            Self::One => "répéter le morceau en cours",
        }
    }
}

/// Ordre de lecture pur, sans audio : piste courante, aléatoire « en sac » et répétition.
#[derive(Debug, Clone)]
pub struct Sequencer {
    n: usize,
    current: Option<usize>,
    shuffle: bool,
    repeat: RepeatMode,
    /// Lecture aléatoire : pistes restant à jouer dans ce cycle. La PROCHAINE est en fin de vecteur.
    upcoming: Vec<usize>,
    /// Lecture aléatoire : pistes déjà jouées (la dernière en fin), pour « précédent ».
    history: Vec<usize>,
    /// État du générateur pseudo-aléatoire (xorshift64*), propre à chaque instance : pas d'état global.
    rng: u64,
}

impl Sequencer {
    /// Séquenceur vide ; `seed` initialise le générateur pseudo-aléatoire de l'ordre « en sac ».
    pub fn new(seed: u64) -> Self {
        Self { n: 0, current: None, shuffle: false, repeat: RepeatMode::Off, upcoming: vec![], history: vec![], rng: seed | 1 }
    }

    fn rand_below(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        ((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as usize) % n
    }

    /// Indices `0..n` sauf `except`, dans un ordre aléatoire (Fisher-Yates).
    fn shuffled_except(&mut self, except: Option<usize>) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.n).filter(|i| Some(*i) != except).collect();
        for i in (1..v.len()).rev() {
            let j = self.rand_below(i + 1);
            v.swap(i, j);
        }
        v
    }

    /// Nouvelle file de `n` pistes : plus de piste courante, historique vidé.
    pub fn reset(&mut self, n: usize) {
        self.n = n;
        self.current = None;
        self.history.clear();
        self.upcoming = if self.shuffle { self.shuffled_except(None) } else { vec![] };
    }

    /// Indice de la piste en cours ; `None` tant qu'aucune n'a été choisie.
    pub fn current(&self) -> Option<usize> {
        self.current
    }

    /// Lecture aléatoire activée ?
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    /// Mode de répétition courant.
    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    /// Active ou désactive l'aléatoire : l'historique est vidé et, à l'activation, un cycle est tiré (sans la piste courante).
    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        self.history.clear();
        self.upcoming = if on { self.shuffled_except(self.current) } else { vec![] };
    }

    /// Change le mode de répétition ; un nouveau cycle aléatoire est tiré si le précédent est épuisé et que la file se répète.
    pub fn set_repeat(&mut self, r: RepeatMode) {
        self.repeat = r;
        self.refill_if_needed();
    }

    /// Nouveau cycle aléatoire quand le précédent est épuisé et que la file se répète.
    /// Le cycle contient TOUTES les pistes ; seule la répétition immédiate de la piste en cours
    /// est évitée (si elle tombait en tête, on l'échange avec une autre place).
    fn refill_if_needed(&mut self) {
        if self.shuffle && self.upcoming.is_empty() && self.repeat == RepeatMode::All && self.n > 1 {
            let mut v = self.shuffled_except(None);
            let last = v.len() - 1;
            if v.last().copied() == self.current {
                let j = self.rand_below(last);
                v.swap(j, last);
            }
            self.upcoming = v;
        }
    }

    /// Ajoute `by` pistes en fin de file (indices `n..n+by`) sans toucher à la piste en cours ni à l'historique.
    /// Lecture aléatoire : chacune est glissée à une place tirée au hasard dans le reste du cycle.
    pub fn extend(&mut self, by: usize) {
        let old = self.n;
        self.n += by;
        if self.shuffle {
            for i in old..self.n {
                let pos = self.rand_below(self.upcoming.len() + 1);
                self.upcoming.insert(pos, i);
            }
        }
        self.refill_if_needed();
    }

    /// Enregistre que la piste `i` devient la piste en cours (lecture réellement démarrée).
    pub fn play(&mut self, i: usize) {
        if i >= self.n {
            return;
        }
        if self.shuffle {
            if let Some(c) = self.current {
                if c != i {
                    self.history.push(c);
                }
            }
            self.upcoming.retain(|&x| x != i);
        }
        self.current = Some(i);
        self.refill_if_needed();
    }

    /// Piste qui suit `x` dans l'ordre prévu (sans modifier l'état).
    pub fn after(&self, x: usize) -> Option<usize> {
        if self.n == 0 {
            return None;
        }
        if self.shuffle {
            // `x` est la piste en cours : son suivant est le prochain du sac.
            if self.current == Some(x) {
                return self.upcoming.last().copied().or_else(|| (self.repeat == RepeatMode::All && self.n == 1).then_some(x));
            }
            // Sinon `upcoming` se lit de la fin vers le début : le suivant de `x` est juste avant lui.
            if let Some(pos) = self.upcoming.iter().position(|&v| v == x) {
                return pos.checked_sub(1).map(|p| self.upcoming[p]);
            }
            return None;
        }
        if x + 1 < self.n {
            Some(x + 1)
        } else if self.repeat == RepeatMode::All {
            Some(0)
        } else {
            None
        }
    }

    /// Prochaine piste (bouton « suivant » et enchaînement automatique, hors `RepeatMode::One`).
    pub fn peek(&self) -> Option<usize> {
        match self.current {
            Some(c) => self.after(c),
            None if self.n == 0 => None,
            None if self.shuffle => self.upcoming.last().copied(),
            None => Some(0),
        }
    }

    /// Pistes à essayer, dans l'ordre, pour passer à la suivante en sautant les flux illisibles.
    /// Fin de file sans répétition : liste vide.
    pub fn candidates(&mut self) -> Vec<usize> {
        let n = self.n;
        if n == 0 {
            return vec![];
        }
        let mut out: Vec<usize> = Vec::with_capacity(n);
        if self.shuffle {
            out.extend(self.upcoming.iter().rev().copied());
            if self.repeat == RepeatMode::All {
                // Cycle suivant : toutes les autres pistes, puis la piste en cours en dernier recours.
                let mut rest = self.shuffled_except(None);
                rest.retain(|i| !out.contains(i) && Some(*i) != self.current);
                out.extend(rest);
                if let Some(c) = self.current {
                    if !out.contains(&c) {
                        out.push(c);
                    }
                }
            }
        } else {
            let start = self.current.map_or(0, |c| c + 1);
            out.extend(start..n);
            if self.repeat == RepeatMode::All {
                out.extend(0..start.min(n));
            }
        }
        out
    }

    /// Cible de « précédent ». Lecture aléatoire : la piste jouée juste avant (historique) ;
    /// sans historique, ou hors lecture aléatoire, on revient d'une piste (la première se rejoue).
    pub fn back(&self) -> Option<usize> {
        if self.n == 0 {
            return None;
        }
        if self.shuffle {
            return self.history.last().copied().or(self.current);
        }
        Some(self.current.map_or(0, |c| c.saturating_sub(1)))
    }

    /// Enregistre que « précédent » a bien démarré la piste `i`. Lecture aléatoire : la piste quittée
    /// redevient la prochaine (« suivant » nous y ramène), sans que l'historique soit réécrit.
    pub fn commit_back(&mut self, i: usize) {
        if i >= self.n {
            return;
        }
        if self.shuffle && self.current != Some(i) {
            self.history.pop();
            if let Some(c) = self.current {
                // Elle peut déjà figurer dans le sac (nouveau cycle) : jamais deux fois.
                self.upcoming.retain(|&x| x != c);
                self.upcoming.push(c);
            }
            self.upcoming.retain(|&x| x != i);
        }
        self.current = Some(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn seq(n: usize, shuffle: bool, repeat: RepeatMode) -> Sequencer {
        let mut s = Sequencer::new(0x1234_5678_9ABC_DEF1);
        s.set_repeat(repeat);
        s.set_shuffle(shuffle);
        s.reset(n);
        s
    }

    #[test]
    fn extend_ajoute_des_pistes_en_fin_de_file() {
        // Sans aléatoire : la file continue avec les nouvelles pistes, y compris après la dernière.
        let mut s = seq(3, false, RepeatMode::Off);
        assert_eq!(walk(&mut s, 5), vec![0, 1, 2]);
        assert_eq!(s.peek(), None);
        s.extend(2);
        assert_eq!(s.peek(), Some(3));
        assert_eq!(walk(&mut s, 5), vec![3, 4]);
        // Aléatoire : les nouvelles pistes rejoignent le cycle en cours, chacune une seule fois.
        let mut s = seq(3, true, RepeatMode::Off);
        s.play(0);
        s.extend(2);
        let played = walk(&mut s, 10);
        assert_eq!(played.len(), 4);
        assert_eq!(played.into_iter().collect::<HashSet<_>>(), HashSet::from([1, 2, 3, 4]));
    }

    /// Joue `steps` pistes en suivant toujours `peek()`.
    fn walk(s: &mut Sequencer, steps: usize) -> Vec<usize> {
        let mut out = vec![];
        for _ in 0..steps {
            let Some(i) = s.peek() else { break };
            s.play(i);
            out.push(i);
        }
        out
    }

    #[test]
    fn ordre_sequentiel_et_fin() {
        let mut s = seq(3, false, RepeatMode::Off);
        assert_eq!(s.peek(), Some(0)); // rien de joué : on commence au début
        s.play(0);
        assert_eq!(s.peek(), Some(1));
        s.play(2);
        assert_eq!(s.peek(), None); // fin de file
        assert!(s.candidates().is_empty());
        assert_eq!(seq(0, false, RepeatMode::Off).peek(), None);
    }

    #[test]
    fn sequentiel_repeter_tout_reboucle() {
        let mut s = seq(3, false, RepeatMode::All);
        s.play(2);
        assert_eq!(s.peek(), Some(0));
        let mut one = seq(1, false, RepeatMode::All);
        one.play(0);
        assert_eq!(one.peek(), Some(0)); // un seul morceau : il se rejoue
    }

    #[test]
    fn candidats_sequentiels_ordre_apres_saut() {
        let mut s = seq(5, false, RepeatMode::Off);
        s.play(2);
        assert_eq!(s.candidates(), vec![3, 4]);
        s.set_repeat(RepeatMode::All);
        assert_eq!(s.candidates(), vec![3, 4, 0, 1, 2]); // la piste en cours en dernier recours
        let mut fresh = seq(3, false, RepeatMode::Off);
        assert_eq!(fresh.candidates(), vec![0, 1, 2]);
    }

    #[test]
    fn aleatoire_joue_chaque_piste_une_fois_par_cycle() {
        for seed in 1..40u64 {
            let mut s = Sequencer::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            s.set_shuffle(true);
            s.reset(20);
            s.play(7); // démarrage sur la piste 7
            let mut played = vec![7];
            played.extend(walk(&mut s, 100));
            assert_eq!(played.len(), 20, "un cycle = chaque piste une fois (seed {seed})");
            assert_eq!(played.iter().collect::<HashSet<_>>().len(), 20, "aucune répétition (seed {seed})");
            assert_eq!(s.peek(), None, "fin de cycle sans répétition");
        }
    }

    #[test]
    fn aleatoire_repeter_tout_nouveau_cycle_sans_repetition_immediate() {
        let mut s = seq(6, true, RepeatMode::All);
        let first_cycle = walk(&mut s, 6);
        assert_eq!(first_cycle.iter().collect::<HashSet<_>>().len(), 6);
        let last = *first_cycle.last().unwrap();
        let next = s.peek().expect("le cycle suivant doit exister");
        assert_ne!(next, last, "la dernière piste n'est pas rejouée tout de suite");
        let second_cycle = walk(&mut s, 6);
        assert_eq!(second_cycle.iter().collect::<HashSet<_>>().len(), 6);
    }

    #[test]
    fn aleatoire_repeter_tout_cycles_complets_sans_repetition_immediate() {
        for n in [2usize, 3, 5, 12] {
            let mut s = seq(n, true, RepeatMode::All);
            let plays = walk(&mut s, n * 6);
            assert_eq!(plays.len(), n * 6, "la lecture ne doit jamais s'arrêter (n = {n})");
            for (k, cycle) in plays.chunks(n).enumerate() {
                assert_eq!(cycle.iter().collect::<HashSet<_>>().len(), n, "cycle {k} incomplet pour n = {n} : {cycle:?}");
            }
            assert!(plays.windows(2).all(|w| w[0] != w[1]), "répétition immédiate (n = {n}) : {plays:?}");
        }
    }

    #[test]
    fn aleatoire_repeter_tout_piste_unique_rejouee() {
        let mut s = seq(1, true, RepeatMode::All);
        s.play(0);
        assert_eq!(s.peek(), Some(0));
        let mut off = seq(1, true, RepeatMode::Off);
        off.play(0);
        assert_eq!(off.peek(), None);
    }

    #[test]
    fn saut_retire_la_piste_du_sac() {
        let mut s = seq(10, true, RepeatMode::Off);
        s.play(3);
        let next = s.peek().unwrap();
        // L'utilisateur saute sur une autre piste que la prochaine prévue.
        let target = (0..10).find(|i| *i != 3 && *i != next).unwrap();
        s.play(target);
        let rest = walk(&mut s, 100);
        assert!(!rest.contains(&target) && !rest.contains(&3), "pistes déjà jouées exclues : {rest:?}");
        assert_eq!(rest.len(), 10 - 2);
    }

    #[test]
    fn retour_utilise_l_historique_et_suivant_revient() {
        let mut s = seq(8, true, RepeatMode::Off);
        s.play(1);
        let b = s.peek().unwrap();
        s.play(b);
        let c = s.peek().unwrap();
        s.play(c);
        // précédent : la piste jouée juste avant
        assert_eq!(s.back(), Some(b));
        s.commit_back(b);
        assert_eq!(s.current(), Some(b));
        // « suivant » nous ramène à la piste quittée
        assert_eq!(s.peek(), Some(c));
        s.play(c);
        // et l'historique est cohérent : précédent redonne b, puis 1
        assert_eq!(s.back(), Some(b));
        s.commit_back(b);
        assert_eq!(s.back(), Some(1));
        s.commit_back(1);
        // plus d'historique : « précédent » rejoue la piste en cours
        assert_eq!(s.back(), Some(1));
    }

    #[test]
    fn retour_sequentiel() {
        let mut s = seq(4, false, RepeatMode::Off);
        s.play(2);
        assert_eq!(s.back(), Some(1));
        s.commit_back(1);
        assert_eq!(s.current(), Some(1));
        s.play(0);
        assert_eq!(s.back(), Some(0)); // la première se rejoue
    }

    #[test]
    fn bascule_de_l_aleatoire_en_cours_de_route() {
        let mut s = seq(6, false, RepeatMode::Off);
        s.play(2);
        s.set_shuffle(true);
        let rest = walk(&mut s, 100);
        assert_eq!(rest.len(), 5);
        assert!(!rest.contains(&2), "la piste en cours n'est pas rejouée");
        s.set_shuffle(false);
        s.play(1);
        assert_eq!(s.peek(), Some(2)); // retour à l'ordre normal depuis la piste en cours
    }

    #[test]
    fn reinitialisation_pour_une_nouvelle_file() {
        let mut s = seq(5, true, RepeatMode::Off);
        walk(&mut s, 3);
        s.reset(3);
        assert_eq!(s.current(), None);
        s.play(1);
        let rest = walk(&mut s, 10);
        assert_eq!(rest.len(), 2);
        assert!(rest.iter().all(|i| *i < 3));
    }

    #[test]
    fn after_concorde_avec_peek_et_le_deuxieme_en_file() {
        let mut s = seq(9, true, RepeatMode::Off);
        s.play(4);
        let first = s.peek().unwrap();
        let second = s.after(first);
        s.play(first);
        assert_eq!(s.peek(), second, "ce que `after` annonce est bien la piste suivante");
        let q = seq(4, false, RepeatMode::All);
        assert_eq!(q.after(3), Some(0));
        assert_eq!(q.after(1), Some(2));
    }

    #[test]
    fn candidats_aleatoires_liste_complete_et_sans_doublon() {
        let mut s = seq(7, true, RepeatMode::All);
        s.play(3);
        s.play(s.peek().unwrap());
        let c = s.candidates();
        assert_eq!(c.first().copied(), s.peek(), "la première candidate est la prochaine du sac");
        assert_eq!(c.iter().collect::<HashSet<_>>().len(), c.len(), "pas de doublon : {c:?}");
        assert!(c.iter().all(|i| *i < 7));
        assert_eq!(c.len(), 7, "répétition : toutes les pistes, la courante en dernier");
        assert_eq!(c.last().copied(), s.current());
        let mut off = seq(7, true, RepeatMode::Off);
        off.play(0);
        assert_eq!(off.candidates().len(), 6, "sans répétition : seulement celles qui restent");
    }

    /// Marche aléatoire d'opérations : les invariants doivent toujours tenir.
    #[test]
    fn operations_aleatoires_gardent_les_invariants() {
        for seed in 1..60u64 {
            let mut rng = Sequencer::new(seed.wrapping_mul(0xD134_2543_DE82_EF95));
            let mut s = Sequencer::new(seed ^ 0xABCD);
            s.reset(1 + rng.rand_below(12));
            for _ in 0..400 {
                match rng.rand_below(8) {
                    0 => {
                        if let Some(i) = s.peek() {
                            s.play(i)
                        }
                    }
                    1 => {
                        let n = s.n;
                        if n > 0 {
                            s.play(rng.rand_below(n))
                        }
                    }
                    2 => {
                        if let Some(i) = s.back() {
                            s.commit_back(i)
                        }
                    }
                    3 => s.set_shuffle(rng.rand_below(2) == 0),
                    4 => s.set_repeat([RepeatMode::Off, RepeatMode::All, RepeatMode::One][rng.rand_below(3)]),
                    5 => {
                        let n = 1 + rng.rand_below(12);
                        s.reset(n)
                    }
                    6 => s.extend(1 + rng.rand_below(4)),
                    _ => {
                        let _ = s.candidates();
                    }
                }
                let ups: HashSet<_> = s.upcoming.iter().collect();
                assert_eq!(ups.len(), s.upcoming.len(), "doublon dans le sac (seed {seed}) : {:?}", s.upcoming);
                assert!(s.upcoming.iter().all(|i| *i < s.n), "indice hors file dans le sac");
                assert!(s.history.iter().all(|i| *i < s.n), "indice hors file dans l'historique");
                if let Some(c) = s.current {
                    assert!(c < s.n);
                }
                if let Some(p) = s.peek() {
                    assert!(p < s.n);
                }
            }
        }
    }
}
