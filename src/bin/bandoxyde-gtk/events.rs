//! Commandes envoyées au thread audio et événements renvoyés à l'interface.

use crate::prelude::*;

#[derive(Clone)]
pub(crate) enum Cmd {
    Load(Vec<Track>),
    /// Ajoute des pistes à la fin de la file en cours, sans la remplacer ni interrompre la lecture.
    Enqueue(Vec<Track>),
    /// Vide la file et arrête la lecture (le thread audio répond par `Event::Ended`).
    Clear,
    Play(usize),
    Toggle,
    Stop,
    Next,
    Prev,
    Seek(f64),
    Volume(f32),
    ToggleShuffle,
    CycleRepeat,
    SetShuffle(bool),
    SetRepeat(RepeatMode),
    /// Cookie de session (ou `None`) : sert à renouveler les flux expirés.
    Identity(Option<String>),
}

/// Compte dont le cookie vient d'être vérifié auprès de Bandcamp (`Event::Account`).
pub(crate) struct VerifiedAccount {
    pub(crate) fan: Fan,
    /// Identité (cookie), gardée en mémoire pour les requêtes authentifiées.
    pub(crate) id: String,
    /// `Some(fichier)` quand le cookie a été enregistré dans ce fichier faute de trousseau (le gestionnaire le dit à la personne) ;
    /// `None` : trousseau, session éphémère ou cookie déjà enregistré (lancement).
    pub(crate) stored_in_file: Option<std::path::PathBuf>,
}

pub(crate) enum Event {
    Tracks(Result<Album, String>),
    /// Album(s) à ajouter à la fin de la file (menu contextuel) ; file vide : équivaut à `Tracks`.
    Queue(Result<Album, String>),
    Now(usize),
    Paused(bool),
    Position(f64),
    Seeked(f64),
    Volume(f64),
    /// État shuffle/répétition (boutons de la barre + MPRIS).
    Modes(bool, RepeatMode),
    Ended,
    Error(String),
    /// Message d'information simple (toast), sans autre effet.
    Info(String),
    /// Compte vérifié (ou message d'erreur).
    Account(Result<VerifiedAccount, String>),
    /// Aucun cookie enregistré au démarrage.
    NoAccount,
    /// Mise à jour d'une liste (cache, nouveautés…), voir `library::sync`.
    ListMsg {
        kind: ListKind,
        msg: Msg,
    },
    SyncDone {
        kind: ListKind,
        result: Result<(), String>,
    },
    Cover(String, Vec<u8>),
    /// Échec de téléchargement d'une pochette : on libère l'URL pour permettre un nouvel essai.
    CoverFailed(String),
    /// Page de la liste des playlists (privées + publiques) du compte connecté.
    Playlists {
        page: Result<PlaylistPage, String>,
        append: bool,
    },
    /// Pistes d'une playlist du compte dépliée dans l'onglet Playlists (lues sur la page de la playlist, au premier dépliage).
    PlaylistTracks {
        url: String,
        result: Result<Vec<Track>, String>,
    },
    /// Albums d'une playlist du compte (titre, adresses des pages), lus pour la télécharger : l'interface demande confirmation.
    PlaylistAlbums(Result<(String, Vec<String>), String>),
    /// Infos complètes de l'album de la piste en cours (lecture de playlist) :
    /// ne met à jour que l'en-tête, pas la file d'attente.
    AlbumInfo {
        url: String,
        result: Result<AlbumInfo, String>,
    },
    /// Changement sur les playlists locales (ajout/suppression/création) ; message pour toast.
    /// Une erreur ne change rien : seul un succès relit les playlists.
    Local(Result<String, String>),
    /// Playlists locales relues sur le disque (`make_rebuild_playlists`) : remplacent les lignes locales de l'onglet Playlists.
    /// `generation` (voir `PlaylistView::next_local_generation`) permet au gestionnaire d'écarter une lecture périmée quand deux
    /// demandes se suivent de près.
    LocalPlaylists {
        generation: u32,
        result: Result<Vec<offline_playlists::LocalPlaylist>, String>,
    },
    /// Suppression d'albums téléchargés (un ou plusieurs) ; message pour toast. Relit l'onglet Téléchargés même en cas d'erreur
    /// (une suppression en lot peut avoir réussi en partie).
    OfflineAlbumsChanged(Result<String, String>),
    /// Albums téléchargés, dossier de téléchargement courant et pages déjà téléchargées (dans ce dossier ou dans un ancien : lus sur disque en arrière-plan).
    /// L'interface garde ce dossier et ces pages en mémoire (`OfflineView`) : le fil GTK ne relit ni la config ni l'index.
    OfflineAlbums {
        albums: Vec<offline::OfflineAlbum>,
        dir: std::path::PathBuf,
        /// URL de page → racine et dossier de l'album, pour toutes les racines de lecture, pas seulement `dir`
        /// (voir `offline::downloaded_pages`).
        downloaded: HashMap<String, offline::DownloadedPage>,
    },
    /// Résultat de l'enregistrement du dossier de téléchargement (`choose_download_dir`) : affiché en toast ; un succès relit l'onglet Téléchargés.
    DownloadDirChanged(Result<String, String>),
    /// Page du flux du compte (onglet Flux) : `append` = « Charger plus ». `generation` (voir `FeedView::generation`) permet d'écarter la
    /// réponse d'une lecture lancée avant une déconnexion.
    Feed {
        generation: u32,
        page: Result<FeedPage, String>,
        append: bool,
    },
    /// Résultats de l'onglet Explorer (recherche globale ou discover) : lignes + total serveur.
    Explorer {
        mode: ExplorerMode,
        page: u32,
        result: Result<(Vec<ExplorerRow>, u64), String>,
        append: bool,
        /// Résultats de la vue d'un artiste (albums + morceaux) : affiche le filtre Tout / Albums / Morceaux.
        artist: bool,
    },
    /// Suggestions de lieux pour le champ « Lieu » de l'Explorer : texte cherché + résultat.
    Places {
        query: String,
        result: Result<Vec<discover::Place>, String>,
    },
    /// Adresses des albums / morceaux d'un artiste de l'Explorer (bouton ▶ de sa ligne), lues en arrière-plan :
    /// on les lit ensuite en une file.
    ArtistUrls {
        name: String,
        result: Result<Vec<String>, String>,
    },
    ShowLogin,
    /// Lieu d'un artiste (clé = origine de sa page) lu en arrière-plan pour le filtre par lieu
    /// de Collection / Souhaits : `Ok(None)` = page lue sans lieu affiché, `Err` = échec réseau.
    Location(String, Result<Option<String>, String>),
    /// Tags d'un élément (clé = URL de sa page) lus en arrière-plan pour le filtre « Tag ».
    Tags(String, Result<Vec<String>, String>),
    /// Fin de la lecture des tags ; `aborted` = arrêt après des échecs répétés (`last_error` : la dernière cause).
    TagsDone {
        aborted: bool,
        last_error: Option<String>,
    },
    /// Fin de la lecture des lieux ; `aborted` = arrêt après des échecs répétés (pas de relance automatique).
    LocationsDone {
        aborted: bool,
    },
    /// Téléchargement en lot : album en cours (position à partir de 1, total, libellé).
    BatchProgress {
        index: usize,
        total: usize,
        label: String,
    },
    /// Résultat de l'ajout (`added`) ou du retrait aux/des souhaits Bandcamp : titre de l'album, ou message d'erreur.
    Wishlisted {
        added: bool,
        url: String,
        result: Result<String, String>,
    },
    /// Fin du téléchargement en lot (terminé, annulé ou interrompu).
    BatchDone(BatchSummary),
}
