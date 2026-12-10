//! `ItemKind`: the kind of a Bandcamp item (album, track, artist). It is the only representation of the kind in the app:
//! search results, account list items and Explorer rows. The one-letter code (`a`, `t`, `b`) is the one used by the
//! Bandcamp APIs. `page_kind` gives the kind of the page a URL points to (`path_kind`: from the path alone).

use super::{is_bandcamp_host, is_https};

/// Kind of a Bandcamp item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Album,
    Track,
    /// A click on an artist starts a new search (their releases), instead of loading a page.
    Artist,
    /// Search result type the app does not know: shown with “?”, never played.
    Other,
}

impl ItemKind {
    /// Kind of a search result from its code (`a` album, `t` track, `b` artist). Any other code gives `Other`.
    pub fn from_code(code: char) -> ItemKind {
        match code {
            'a' => ItemKind::Album,
            't' => ItemKind::Track,
            'b' => ItemKind::Artist,
            _ => ItemKind::Other,
        }
    }

    /// Kind of a list item (collection, wishlist) from the API text: `"t"` is a track, everything else an album.
    pub fn from_list_type(text: &str) -> ItemKind {
        if text == "t" {
            ItemKind::Track
        } else {
            ItemKind::Album
        }
    }

    /// One-letter code (`'?'` for `Other`).
    pub fn code(self) -> char {
        match self {
            ItemKind::Album => 'a',
            ItemKind::Track => 't',
            ItemKind::Artist => 'b',
            ItemKind::Other => '?',
        }
    }

    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Album => "album",
            ItemKind::Track => "track",
            ItemKind::Artist => "artist",
            ItemKind::Other => "?",
        }
    }

    /// Value of the `filter` parameter of `discover::search` to ask the server for this kind only (`""`: everything).
    pub fn search_filter(self) -> &'static str {
        match self {
            ItemKind::Album => "a",
            ItemKind::Track => "t",
            ItemKind::Artist => "b",
            ItemKind::Other => "",
        }
    }

    /// True for an album or a track, that is, what can be played.
    pub fn is_playable(self) -> bool {
        matches!(self, ItemKind::Album | ItemKind::Track)
    }

    /// Kind to open or display in a row: an unknown kind (`Other`) behaves like an album.
    pub fn or_album(self) -> ItemKind {
        if self == ItemKind::Other {
            ItemKind::Album
        } else {
            self
        }
    }
}

/// Bandcamp page type pointed to by a URL (`/track/…` → track, `/album/…` → album).
pub fn page_kind(url: &str) -> Option<ItemKind> {
    if !is_https(url) || !is_bandcamp_host(url) {
        return None;
    }
    path_kind(url)
}

/// Like `page_kind`, but from the path alone: neither the scheme nor the host is checked (an artist's personal domain is fine).
/// To display a row; to decide whether to open or load a page, use `page_kind`.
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
    fn codes_and_labels() {
        assert_eq!(ItemKind::from_code('a'), ItemKind::Album);
        assert_eq!(ItemKind::from_code('t'), ItemKind::Track);
        assert_eq!(ItemKind::from_code('b'), ItemKind::Artist);
        assert_eq!(ItemKind::from_code('f'), ItemKind::Other);
        for kind in [ItemKind::Album, ItemKind::Track, ItemKind::Artist, ItemKind::Other] {
            assert_eq!(ItemKind::from_code(kind.code()), kind, "code round trip");
        }
        assert_eq!(ItemKind::Album.label(), "album");
        assert_eq!(ItemKind::Track.label(), "track");
        assert_eq!(ItemKind::Artist.label(), "artist");
        assert_eq!(ItemKind::Other.label(), "?");
    }

    #[test]
    fn lenient_list_type() {
        // The API (and old caches) give a text: only "t" is a track.
        assert_eq!(ItemKind::from_list_type("t"), ItemKind::Track);
        for text in ["a", "album", "track", "", "p"] {
            assert_eq!(ItemKind::from_list_type(text), ItemKind::Album, "{text:?}");
        }
    }

    #[test]
    fn readable_filter_and_fallback() {
        assert!(ItemKind::Album.is_playable() && ItemKind::Track.is_playable());
        assert!(!ItemKind::Artist.is_playable() && !ItemKind::Other.is_playable());
        assert_eq!(ItemKind::Album.search_filter(), "a");
        assert_eq!(ItemKind::Track.search_filter(), "t");
        assert_eq!(ItemKind::Artist.search_filter(), "b");
        assert_eq!(ItemKind::Other.or_album(), ItemKind::Album);
        assert_eq!(ItemKind::Artist.or_album(), ItemKind::Artist);
    }

    #[test]
    fn page_kind_detection() {
        assert_eq!(page_kind("https://a.bandcamp.com/track/x"), Some(ItemKind::Track));
        assert_eq!(page_kind("https://a.bandcamp.com/album/y?from=search"), Some(ItemKind::Album));
        assert_eq!(page_kind("https://bandcamp.com/dan2bit/playlist/x"), None);
        assert_eq!(page_kind("https://a.bandcamp.com/"), None);
        assert_eq!(page_kind("http://a.bandcamp.com/track/x"), None); // https required
        assert_eq!(page_kind("https://evil.com/track/x"), None);
        // `path_kind` checks neither the scheme nor the host: an artist's personal domain gives its kind.
        assert_eq!(path_kind("https://music.example.com/track/x?from=discover"), Some(ItemKind::Track));
        assert_eq!(path_kind("https://music.example.com/album/y"), Some(ItemKind::Album));
        assert_eq!(path_kind("https://music.example.com/"), None);
    }
}
