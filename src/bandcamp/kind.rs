//! `ItemKind` : le genre d'un élément Bandcamp (album, morceau, artiste). C'est la seule représentation du genre dans l'appli :
//! résultats de recherche, éléments des listes du compte et lignes de l'Explorer. Le code d'une lettre (`a`, `t`, `b`) est celui des
//! API Bandcamp. `page_kind` donne le genre de la page pointée par une URL (`path_kind` : d'après le seul chemin).

use super::{is_bandcamp_host, is_https};

/// Genre d'un élément Bandcamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Album,
    Track,
    /// Un clic sur un artiste relance une recherche (ses sorties), au lieu de charger une page.
    Artist,
    /// Type de résultat de recherche que l'appli ne connaît pas : affiché avec « ? », jamais lu.
    Other,
}

impl ItemKind {
    /// Genre d'un résultat de recherche d'après son code (`a` album, `t` morceau, `b` artiste). Tout autre code donne `Other`.
    pub fn from_code(code: char) -> ItemKind {
        match code {
            'a' => ItemKind::Album,
            't' => ItemKind::Track,
            'b' => ItemKind::Artist,
            _ => ItemKind::Other,
        }
    }

    /// Genre d'un élément de liste (collection, souhaits) d'après le texte de l'API : `"t"` est un morceau, tout le reste un album.
    pub fn from_list_type(text: &str) -> ItemKind {
        if text == "t" {
            ItemKind::Track
        } else {
            ItemKind::Album
        }
    }

    /// Code d'une lettre (`'?'` pour `Other`).
    pub fn code(self) -> char {
        match self {
            ItemKind::Album => 'a',
            ItemKind::Track => 't',
            ItemKind::Artist => 'b',
            ItemKind::Other => '?',
        }
    }

    /// Libellé affiché.
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Album => "album",
            ItemKind::Track => "morceau",
            ItemKind::Artist => "artiste",
            ItemKind::Other => "?",
        }
    }

    /// Valeur du paramètre `filter` de `discover::search` pour ne demander que ce genre au serveur (`""` : tout).
    pub fn search_filter(self) -> &'static str {
        match self {
            ItemKind::Album => "a",
            ItemKind::Track => "t",
            ItemKind::Artist => "b",
            ItemKind::Other => "",
        }
    }

    /// Vrai pour un album ou un morceau, c'est-à-dire ce qu'on peut lire.
    pub fn is_playable(self) -> bool {
        matches!(self, ItemKind::Album | ItemKind::Track)
    }

    /// Genre à ouvrir ou à afficher dans une ligne : un genre inconnu (`Other`) se comporte comme un album.
    pub fn or_album(self) -> ItemKind {
        if self == ItemKind::Other {
            ItemKind::Album
        } else {
            self
        }
    }
}

/// Type de page Bandcamp pointé par une URL (`/track/…` → morceau, `/album/…` → album).
pub fn page_kind(url: &str) -> Option<ItemKind> {
    if !is_https(url) || !is_bandcamp_host(url) {
        return None;
    }
    path_kind(url)
}

/// Comme `page_kind`, mais d'après le seul chemin : ni le schéma ni l'hôte ne sont contrôlés (le domaine personnel d'un artiste convient).
/// Pour afficher une ligne ; pour décider d'ouvrir ou de charger une page, utilise `page_kind`.
pub fn path_kind(url: &str) -> Option<ItemKind> {
    let rest = url.split_once("://")?.1;
    let path = rest.split_once('/')?.1.split(['?', '#']).next()?;
    let p = format!("/{path}");
    if p.contains("/track/") {
        Some(ItemKind::Track)
    } else if p.contains("/album/") {
        Some(ItemKind::Album)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_et_libelles() {
        assert_eq!(ItemKind::from_code('a'), ItemKind::Album);
        assert_eq!(ItemKind::from_code('t'), ItemKind::Track);
        assert_eq!(ItemKind::from_code('b'), ItemKind::Artist);
        assert_eq!(ItemKind::from_code('f'), ItemKind::Other);
        for kind in [ItemKind::Album, ItemKind::Track, ItemKind::Artist, ItemKind::Other] {
            assert_eq!(ItemKind::from_code(kind.code()), kind, "aller-retour du code");
        }
        assert_eq!(ItemKind::Album.label(), "album");
        assert_eq!(ItemKind::Track.label(), "morceau");
        assert_eq!(ItemKind::Artist.label(), "artiste");
        assert_eq!(ItemKind::Other.label(), "?");
    }

    #[test]
    fn type_de_liste_tolerant() {
        // L'API (et les anciens caches) donnent un texte : seul "t" est un morceau.
        assert_eq!(ItemKind::from_list_type("t"), ItemKind::Track);
        for text in ["a", "album", "track", "", "p"] {
            assert_eq!(ItemKind::from_list_type(text), ItemKind::Album, "{text:?}");
        }
    }

    #[test]
    fn lisible_filtre_et_repli() {
        assert!(ItemKind::Album.is_playable() && ItemKind::Track.is_playable());
        assert!(!ItemKind::Artist.is_playable() && !ItemKind::Other.is_playable());
        assert_eq!(ItemKind::Album.search_filter(), "a");
        assert_eq!(ItemKind::Track.search_filter(), "t");
        assert_eq!(ItemKind::Artist.search_filter(), "b");
        assert_eq!(ItemKind::Other.or_album(), ItemKind::Album);
        assert_eq!(ItemKind::Artist.or_album(), ItemKind::Artist);
    }

    #[test]
    fn detection_du_genre_de_page() {
        assert_eq!(page_kind("https://a.bandcamp.com/track/x"), Some(ItemKind::Track));
        assert_eq!(page_kind("https://a.bandcamp.com/album/y?from=search"), Some(ItemKind::Album));
        assert_eq!(page_kind("https://bandcamp.com/dan2bit/playlist/x"), None);
        assert_eq!(page_kind("https://a.bandcamp.com/"), None);
        assert_eq!(page_kind("http://a.bandcamp.com/track/x"), None); // https exigé
        assert_eq!(page_kind("https://evil.com/track/x"), None);
        // `path_kind` ne contrôle ni le schéma ni l'hôte : le domaine personnel d'un artiste donne son genre.
        assert_eq!(path_kind("https://music.example.com/track/x?from=discover"), Some(ItemKind::Track));
        assert_eq!(path_kind("https://music.example.com/album/y"), Some(ItemKind::Album));
        assert_eq!(path_kind("https://music.example.com/"), None);
    }
}
