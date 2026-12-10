//! Bandcamp playlists of the logged-in user (private **and** public).
//!
//! - List: `POST /api/fan_collection/1/playlists` with the `identity` cookie
//!   (body `{page_fan_id, page_size, query, next_cursor?}`) — returns the account's
//!   playlists, with the `isPrivate` flag.
//! - Detail: the page `bandcamp.com/<user>/playlist/<slug>` embeds
//!   `<div id="PlaylistPage" data-blob="…">` → `appData.tracklist.tracks`, each track
//!   with its `streamUrl` (owned tracks) and its cover `artId`.
//!
//! These endpoints are not officially documented: they may change.

use crate::account::Account;
use crate::bandcamp::{self, json_text, Album, AlbumInfo, Track};
use anyhow::{anyhow, Context, Result};
use serde_json::Value;

const PLAYLISTS_URL: &str = "https://bandcamp.com/api/fan_collection/1/playlists";

/// A playlist in the list (private or public).
#[derive(Debug, Clone)]
pub struct PlaylistSummary {
    pub title: String,
    pub url: String,
    pub art_url: Option<String>,
    pub num_tracks: u32,
    pub is_private: bool,
}

/// A page of the account's playlist list, with the cursor of the next page.
#[derive(Debug, Default)]
pub struct PlaylistPage {
    pub items: Vec<PlaylistSummary>,
    pub next_cursor: Option<String>,
}

/// Detail of a playlist: playable tracks, each with its cover and its album.
#[derive(Debug, Clone)]
pub struct Playlist {
    pub title: String,
    pub url: String,
    pub curator: String,
    pub description: Option<String>,
    pub art_url: Option<String>,
    pub tracks: Vec<Track>,
}

/// Cover URL from a Bandcamp `art_id`/`imageId` (size 9 = 350 px).
pub fn art_url_from_id(id: &serde_json::Value) -> Option<String> {
    let id = match id {
        Value::Number(n) => n.to_string(),
        Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => s.clone(),
        _ => return None,
    };
    Some(format!("https://f4.bcbits.com/img/a{id}_9.jpg"))
}

/// Parses the response of `fan_collection/1/playlists`.
pub fn parse_playlists_list(raw: &str) -> Result<PlaylistPage> {
    let v: Value = bandcamp::json_of(raw, "playlists")?;
    if v.get("error").and_then(Value::as_bool).unwrap_or(false) {
        return Err(anyhow!("playlists API error: {}", v.get("error_message").and_then(Value::as_str).unwrap_or("?")));
    }
    let mut items = vec![];
    if let Some(arr) = v.get("items").and_then(Value::as_array) {
        for it in arr {
            let url = json_text(it, "itemUrl").unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            items.push(PlaylistSummary {
                title: json_text(it, "title").unwrap_or_else(|| "(untitled)".into()),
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

/// Parses a playlist's page (its `PlaylistPage[data-blob]`).
pub fn parse_playlist_page(html: &str, page_url: &str) -> Result<Playlist> {
    let raw = bandcamp::extract_attr_after(html, "id=\"PlaylistPage\"", "data-blob")
        .ok_or_else(|| anyhow!("PlaylistPage data not found (private playlist without a session?)"))?;
    let v: Value = serde_json::from_str(&raw).context("invalid PlaylistPage JSON")?;
    let app = v.get("appData").context("appData missing")?;
    let title = json_text(app, "title").unwrap_or_else(|| "(untitled)".into());
    let curator = app
        .get("curator")
        .and_then(|c| json_text(c, "name"))
        .or_else(|| app.get("curator").and_then(|c| json_text(c, "username")))
        .unwrap_or_default();
    let art_url = app.get("imageId").and_then(art_url_from_id);
    let description = json_text(app, "description").filter(|s| !s.is_empty());

    let tracks_val = app
        .get("tracklist")
        .and_then(|t| t.get("tracks"))
        .or_else(|| app.get("tracks"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut tracks = vec![];
    for (i, t) in tracks_val.iter().enumerate() {
        // Without a streamUrl, the track cannot be streamed: it is skipped
        // (same behavior as for an album with a “purchase only” track).
        // An address that is not https is dropped the same way (see `bandcamp::is_https`).
        let Some(stream_url) = json_text(t, "streamUrl").filter(|u| bandcamp::is_https(u)) else { continue };
        let album = t.get("album");
        let album_title = album.and_then(|a| json_text(a, "title")).unwrap_or_default();
        let album_url = album.and_then(|a| json_text(a, "url")).filter(|u| bandcamp::is_https(u));
        tracks.push(Track {
            number: (i + 1) as u32,
            title: json_text(t, "title").unwrap_or_else(|| "(untitled)".into()),
            artist: json_text(t, "artistName").unwrap_or_default(),
            album: if album_title.is_empty() { title.clone() } else { album_title },
            duration_secs: t.get("duration").and_then(Value::as_f64).unwrap_or(0.0),
            stream_url,
            quality: "mp3-128".to_string(),
            url: json_text(t, "url").filter(|u| bandcamp::is_https(u)),
            art_url: t.get("artId").and_then(art_url_from_id),
            album_url,
            local_file: None,
        });
    }
    if tracks.is_empty() {
        return Err(anyhow!("no playable track in this playlist"));
    }
    Ok(Playlist { title, url: page_url.to_string(), curator, description, art_url, tracks })
}

impl Playlist {
    /// Pages of the albums to download: the original album of each track (or the track's page if it has none), without duplicates.
    pub fn album_urls(&self) -> Vec<String> {
        bandcamp::unique_page_urls(self.tracks.iter().filter_map(|t| t.album_url.clone().or_else(|| t.url.clone())))
    }

    /// “Album” view for the player: the header shows the playlist (title, cover,
    /// track count), each track keeps its own cover in `Track::art_url`.
    pub fn into_album(self) -> Album {
        let duration_secs: f64 = self.tracks.iter().map(|t| t.duration_secs).sum();
        let artist = if self.curator.is_empty() { "Playlist".to_string() } else { format!("Playlist by {}", self.curator) };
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
    /// Page of the connected account's playlist list (private + public).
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

    /// Detail of a playlist (page scraped with the cookie: also works for private ones).
    pub fn playlist(&self, url: &str) -> Result<Playlist> {
        if !bandcamp::is_bandcamp_host(url) {
            return Err(anyhow!("URL outside bandcamp.com refused"));
        }
        let html = bandcamp::fetch_page(url, Some(self.identity()))?;
        parse_playlist_page(&html, url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_the_list() {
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
    fn page_parsing_drops_non_https_streams() {
        let page = PAGE.replace("https://t4.bcbits.com/stream/abc", "http://t4.bcbits.com/stream/abc");
        // The only playable stream is over http://: no track left, the page is refused like a playlist without a stream.
        let e = parse_playlist_page(&page, "https://bandcamp.com/dan2bit/playlist/red-hat-signers").unwrap_err();
        assert!(format!("{e:#}").contains("no playable track"), "an http:// stream is not playable: {e:#}");
    }

    #[test]
    fn parsing_the_page() {
        let pl = parse_playlist_page(PAGE, "https://bandcamp.com/dan2bit/playlist/red-hat-signers").unwrap();
        assert_eq!(pl.title, "Red Hat Signers");
        assert_eq!(pl.curator, "dan2bit");
        assert_eq!(pl.art_url.as_deref(), Some("https://f4.bcbits.com/img/a48541514_9.jpg"));
        assert_eq!(pl.tracks.len(), 1); // the track without a streamUrl is skipped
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
    fn album_urls_of_a_playlist() {
        let pl = parse_playlist_page(PAGE, "https://bandcamp.com/dan2bit/playlist/red-hat-signers").unwrap();
        assert_eq!(pl.album_urls(), ["https://zzward.bandcamp.com/album/x"]);
    }

    #[test]
    fn conversion_to_album_view() {
        let pl = parse_playlist_page(PAGE, "https://bandcamp.com/dan2bit/playlist/red-hat-signers").unwrap();
        let a = pl.into_album();
        assert_eq!(a.info.title, "Red Hat Signers");
        assert_eq!(a.info.artist, "Playlist by dan2bit");
        assert_eq!(a.info.art_url.as_deref(), Some("https://f4.bcbits.com/img/a48541514_9.jpg"));
        assert_eq!(a.info.track_count, 1);
        assert_eq!(a.tracks.len(), 1);
        assert!(a.tracks[0].art_url.is_some()); // per-track cover kept
        assert!(a.info.meta_line().contains("1 track"));
    }

    #[test]
    fn missing_blob_gives_an_error() {
        assert!(parse_playlist_page("<html></html>", "u").is_err());
    }

    #[test]
    #[ignore = "network: cargo test -- --ignored"]
    fn network_public_playlists() {
        // Network required (ignored by default): public list (without a cookie) of a known fan.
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
        assert!(bandcamp::is_https(&pl.tracks[0].stream_url));
    }
}
