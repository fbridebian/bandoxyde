//! Playlists Bandcamp de l'utilisateur connecté (privées **et** publiques).
//!
//! - Liste : `POST /api/fan_collection/1/playlists` avec le cookie `identity`
//!   (corps `{page_fan_id, page_size, query, next_cursor?}`) — renvoie les playlists
//!   du compte, avec le drapeau `isPrivate`.
//! - Détail : la page `bandcamp.com/<user>/playlist/<slug>` embarque
//!   `<div id="PlaylistPage" data-blob="…">` → `appData.tracklist.tracks`, chaque piste
//!   avec son `streamUrl` (pistes possédées) et sa pochette `artId`.
//!
//! Ces points d'accès ne sont pas documentés officiellement : ils peuvent changer.

use crate::account::Account;
use crate::bandcamp::{self, Album, AlbumInfo, Track};
use anyhow::{anyhow, Context, Result};
use serde_json::Value;

const PLAYLISTS_URL: &str = "https://bandcamp.com/api/fan_collection/1/playlists";

/// Une playlist dans la liste (privée ou publique).
#[derive(Debug, Clone)]
pub struct PlaylistSummary {
    pub title: String,
    pub url: String,
    pub art_url: Option<String>,
    pub num_tracks: u32,
    pub is_private: bool,
}

/// Une page de la liste des playlists du compte, avec le curseur de la page suivante.
#[derive(Debug, Default)]
pub struct PlaylistPage {
    pub items: Vec<PlaylistSummary>,
    pub next_cursor: Option<String>,
}

/// Détail d'une playlist : pistes jouables, chacune avec sa pochette et son album.
#[derive(Debug, Clone)]
pub struct Playlist {
    pub title: String,
    pub url: String,
    pub curator: String,
    pub description: Option<String>,
    pub art_url: Option<String>,
    pub tracks: Vec<Track>,
}

/// URL de pochette à partir d'un `art_id`/`imageId` Bandcamp (taille 9 = 350 px).
pub fn art_url_from_id(id: &serde_json::Value) -> Option<String> {
    let id = match id {
        Value::Number(n) => n.to_string(),
        Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => s.clone(),
        _ => return None,
    };
    Some(format!("https://f4.bcbits.com/img/a{id}_9.jpg"))
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// Analyse la réponse de `fan_collection/1/playlists`.
pub fn parse_playlists_list(raw: &str) -> Result<PlaylistPage> {
    let v: Value = bandcamp::json_of(raw, "playlists")?;
    if v.get("error").and_then(Value::as_bool).unwrap_or(false) {
        return Err(anyhow!("API playlists en erreur : {}", v.get("error_message").and_then(Value::as_str).unwrap_or("?")));
    }
    let mut items = vec![];
    if let Some(arr) = v.get("items").and_then(Value::as_array) {
        for it in arr {
            let url = text(it, "itemUrl").unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            items.push(PlaylistSummary {
                title: text(it, "title").unwrap_or_else(|| "(sans titre)".into()),
                url,
                art_url: it.get("imageId").and_then(art_url_from_id),
                num_tracks: it.get("tracksSummary").and_then(|t| t.get("totalCount")).and_then(Value::as_u64).unwrap_or(0) as u32,
                is_private: it.get("isPrivate").and_then(Value::as_bool).unwrap_or(false),
            });
        }
    }
    let next_cursor = v.get("nextCursor").and_then(Value::as_str).map(str::to_string);
    Ok(PlaylistPage { items, next_cursor })
}

/// Analyse la page d'une playlist (son `PlaylistPage[data-blob]`).
pub fn parse_playlist_page(html: &str, page_url: &str) -> Result<Playlist> {
    let raw = bandcamp::extract_attr_after(html, "id=\"PlaylistPage\"", "data-blob")
        .ok_or_else(|| anyhow!("données PlaylistPage introuvables (playlist privée sans session ?)"))?;
    let v: Value = serde_json::from_str(&raw).context("JSON PlaylistPage invalide")?;
    let app = v.get("appData").context("appData absent")?;
    let title = text(app, "title").unwrap_or_else(|| "(sans titre)".into());
    let curator = app
        .get("curator")
        .and_then(|c| text(c, "name"))
        .or_else(|| app.get("curator").and_then(|c| text(c, "username")))
        .unwrap_or_default();
    let art_url = app.get("imageId").and_then(art_url_from_id);
    let description = text(app, "description").filter(|s| !s.is_empty());

    let tracks_val = app
        .get("tracklist")
        .and_then(|t| t.get("tracks"))
        .or_else(|| app.get("tracks"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut tracks = vec![];
    for (i, t) in tracks_val.iter().enumerate() {
        // Sans streamUrl, la piste n'est pas écoutable en streaming : on la saute
        // (même comportement que pour un album dont une piste serait "achat seul").
        // Une adresse qui n'est pas en https est écartée de la même façon (voir `bandcamp::is_https`).
        let Some(stream_url) = text(t, "streamUrl").filter(|u| bandcamp::is_https(u)) else { continue };
        let album = t.get("album");
        let album_title = album.and_then(|a| text(a, "title")).unwrap_or_default();
        let album_url = album.and_then(|a| text(a, "url")).filter(|u| u.starts_with("https://"));
        tracks.push(Track {
            number: (i + 1) as u32,
            title: text(t, "title").unwrap_or_else(|| "(sans titre)".into()),
            artist: text(t, "artistName").unwrap_or_default(),
            album: if album_title.is_empty() { title.clone() } else { album_title },
            duration_secs: t.get("duration").and_then(Value::as_f64).unwrap_or(0.0),
            stream_url,
            quality: "mp3-128".to_string(),
            url: text(t, "url").filter(|u| u.starts_with("https://")),
            art_url: t.get("artId").and_then(art_url_from_id),
            album_url,
            local_file: None,
        });
    }
    if tracks.is_empty() {
        return Err(anyhow!("aucune piste écoutable dans cette playlist"));
    }
    Ok(Playlist { title, url: page_url.to_string(), curator, description, art_url, tracks })
}

impl Playlist {
    /// Pages des albums à télécharger : l'album d'origine de chaque piste (ou la page de la piste si elle n'en a pas), sans doublon.
    pub fn album_urls(&self) -> Vec<String> {
        bandcamp::unique_page_urls(self.tracks.iter().filter_map(|t| t.album_url.clone().or_else(|| t.url.clone())))
    }

    /// Vue « album » pour le lecteur : l'en-tête affiche la playlist (titre, pochette,
    /// nombre de pistes), chaque piste garde sa propre pochette dans `Track::art_url`.
    pub fn into_album(self) -> Album {
        let duration_secs: f64 = self.tracks.iter().map(|t| t.duration_secs).sum();
        let artist = if self.curator.is_empty() { "Playlist".to_string() } else { format!("Playlist de {}", self.curator) };
        let info = AlbumInfo {
            url: self.url.clone(),
            title: self.title.clone(),
            artist,
            release: None,
            tags: vec![],
            about: self.description.clone(),
            credits: None,
            art_url: self.art_url.clone(),
            page_album_url: None,
            track_count: self.tracks.len(),
            duration_secs,
        };
        Album { info, tracks: self.tracks }
    }
}

impl Account {
    /// Page de la liste des playlists du compte connecté (privées + publiques).
    pub fn playlists(&self, fan_id: i64, cursor: Option<&str>, page_size: u32) -> Result<(PlaylistPage, String)> {
        let mut body = serde_json::json!({
            "page_fan_id": fan_id,
            "page_size": page_size,
            "query": "",
        });
        if let Some(c) = cursor {
            body["next_cursor"] = Value::String(c.to_string());
        }
        let raw = self.request("POST", PLAYLISTS_URL, Some(body.to_string()))?;
        Ok((parse_playlists_list(&raw)?, raw))
    }

    /// Détail d'une playlist (page scrapée avec le cookie : fonctionne aussi en privé).
    pub fn playlist(&self, url: &str) -> Result<Playlist> {
        if !bandcamp::is_bandcamp_host(url) {
            return Err(anyhow!("URL hors bandcamp.com refusée"));
        }
        let html = bandcamp::fetch_page(url, Some(self.identity()))?;
        parse_playlist_page(&html, url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyse_de_la_liste() {
        let raw = r#"{"items":[
            {"itemId":1031271,"itemUrl":"https://bandcamp.com/dan2bit/playlist/red-hat-signers",
             "title":"Red Hat Signers","imageId":48541514,"isPrivate":false,
             "tracksSummary":{"totalCount":41,"totalDuration":10053.0}},
            {"itemId":2,"itemUrl":"https://bandcamp.com/dan2bit/playlist/secret","title":"Brouillon",
             "imageId":null,"isPrivate":true,"tracksSummary":{"totalCount":3,"totalDuration":200.0}}
        ],"nextCursor":"abc","totalCount":2}"#;
        let p = parse_playlists_list(raw).unwrap();
        assert_eq!(p.items.len(), 2);
        assert_eq!(p.items[0].title, "Red Hat Signers");
        assert_eq!(p.items[0].url, "https://bandcamp.com/dan2bit/playlist/red-hat-signers");
        assert_eq!(p.items[0].art_url.as_deref(), Some("https://f4.bcbits.com/img/a48541514_9.jpg"));
        assert_eq!(p.items[0].num_tracks, 41);
        assert!(!p.items[0].is_private);
        assert!(p.items[1].is_private);
        assert_eq!(p.items[1].art_url, None);
        assert_eq!(p.next_cursor.as_deref(), Some("abc"));
        assert!(parse_playlists_list(r#"{"error":true,"error_message":"bad"}"#).is_err());
    }

    const PAGE: &str = r#"<html><body><div id="PlaylistPage" data-ssr-rendered data-blob="{&quot;appData&quot;:{&quot;playlistId&quot;:1031271,&quot;title&quot;:&quot;Red Hat Signers&quot;,&quot;description&quot;:null,&quot;imageId&quot;:48541514,&quot;isPrivate&quot;:false,&quot;curator&quot;:{&quot;name&quot;:&quot;dan2bit&quot;,&quot;username&quot;:&quot;dan2bit&quot;},&quot;tracklist&quot;:{&quot;tracks&quot;:[
        {&quot;id&quot;:2342618892,&quot;title&quot;:&quot;Forget About Us&quot;,&quot;artistName&quot;:&quot;ZZ Ward&quot;,&quot;duration&quot;:165.626,&quot;artId&quot;:3967595550,&quot;bandId&quot;:705068709,&quot;album&quot;:{&quot;id&quot;:1,&quot;title&quot;:&quot;Sweet Low&quot;,&quot;url&quot;:&quot;https://zzward.bandcamp.com/album/x&quot;},&quot;streamUrl&quot;:&quot;https://t4.bcbits.com/stream/abc/mp3-128/2342618892?p=0&quot;,&quot;url&quot;:&quot;https://zzward.bandcamp.com/track/forget-about-us&quot;},
        {&quot;id&quot;:3,&quot;title&quot;:&quot;Non streamable&quot;,&quot;artistName&quot;:&quot;X&quot;,&quot;duration&quot;:10.0,&quot;artId&quot;:1,&quot;streamUrl&quot;:null}
      ],&quot;tracksSummary&quot;:{&quot;totalCount&quot;:2,&quot;totalDuration&quot;:175.6}}}}"></div></body></html>"#;

    #[test]
    fn analyse_de_la_page_ecarte_les_flux_non_https() {
        let page = PAGE.replace("https://t4.bcbits.com/stream/abc", "http://t4.bcbits.com/stream/abc");
        // Le seul flux jouable passe en http:// : plus aucune piste, la page est refusée comme une playlist sans flux.
        let e = parse_playlist_page(&page, "https://bandcamp.com/dan2bit/playlist/red-hat-signers").unwrap_err();
        assert!(format!("{e:#}").contains("aucune piste écoutable"), "un flux en http:// n'est pas jouable : {e:#}");
    }

    #[test]
    fn analyse_de_la_page() {
        let pl = parse_playlist_page(PAGE, "https://bandcamp.com/dan2bit/playlist/red-hat-signers").unwrap();
        assert_eq!(pl.title, "Red Hat Signers");
        assert_eq!(pl.curator, "dan2bit");
        assert_eq!(pl.art_url.as_deref(), Some("https://f4.bcbits.com/img/a48541514_9.jpg"));
        assert_eq!(pl.tracks.len(), 1); // la piste sans streamUrl est sautée
        let t = &pl.tracks[0];
        assert_eq!(t.number, 1);
        assert_eq!(t.title, "Forget About Us");
        assert_eq!(t.artist, "ZZ Ward");
        assert_eq!(t.album, "Sweet Low");
        assert_eq!(t.duration_secs, 165.626);
        assert_eq!(t.stream_url, "https://t4.bcbits.com/stream/abc/mp3-128/2342618892?p=0");
        assert_eq!(t.quality, "mp3-128");
        assert_eq!(t.art_url.as_deref(), Some("https://f4.bcbits.com/img/a3967595550_9.jpg"));
        assert_eq!(t.album_url.as_deref(), Some("https://zzward.bandcamp.com/album/x"));
    }

    #[test]
    fn album_urls_d_une_playlist() {
        let pl = parse_playlist_page(PAGE, "https://bandcamp.com/dan2bit/playlist/red-hat-signers").unwrap();
        assert_eq!(pl.album_urls(), ["https://zzward.bandcamp.com/album/x"]);
    }

    #[test]
    fn conversion_en_vue_d_album() {
        let pl = parse_playlist_page(PAGE, "https://bandcamp.com/dan2bit/playlist/red-hat-signers").unwrap();
        let a = pl.into_album();
        assert_eq!(a.info.title, "Red Hat Signers");
        assert_eq!(a.info.artist, "Playlist de dan2bit");
        assert_eq!(a.info.art_url.as_deref(), Some("https://f4.bcbits.com/img/a48541514_9.jpg"));
        assert_eq!(a.info.track_count, 1);
        assert_eq!(a.tracks.len(), 1);
        assert!(a.tracks[0].art_url.is_some()); // pochette par piste conservée
        assert!(a.info.meta_line().contains("1 piste"));
    }

    #[test]
    fn blob_absent_donne_une_erreur() {
        assert!(parse_playlist_page("<html></html>", "u").is_err());
    }

    #[test]
    #[ignore = "réseau : cargo test -- --ignored"]
    fn reseau_playlists_publiques() {
        // Réseau requis (ignoré par défaut) : liste publique (sans cookie) d'un fan connu.
        let raw = ureq::post(PLAYLISTS_URL)
            .set("User-Agent", "Mozilla/5.0")
            .set("Accept", "application/json")
            .set("Content-Type", "application/json")
            .send_string(r#"{"page_fan_id":4498338,"page_size":20,"query":""}"#)
            .unwrap()
            .into_string()
            .unwrap();
        let p = parse_playlists_list(&raw).unwrap();
        assert!(!p.items.is_empty());
        let html = bandcamp::fetch_page(&p.items[0].url, None).unwrap();
        let pl = parse_playlist_page(&html, &p.items[0].url).unwrap();
        assert!(!pl.tracks.is_empty());
        assert!(pl.tracks[0].stream_url.starts_with("https://"));
    }
}
