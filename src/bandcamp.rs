//! Récupération et analyse d'une page Bandcamp (album ou morceau).
//!
//! Bandcamp n'a pas d'API publique : les infos de lecture sont dans l'attribut
//! `data-tralbum` d'une balise <script>, au format JSON.

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::Read;

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";

#[derive(Debug, Clone)]
pub struct Track {
    pub number: u32,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub stream_url: String,
    /// Clé du flux retenu (ex. "mp3-128", "mp3-v0").
    pub quality: String,
}

#[derive(Deserialize)]
struct TrAlbum {
    artist: Option<String>,
    current: Option<Current>,
    #[serde(default)]
    trackinfo: Vec<TrackInfo>,
    // Champs optionnels lus en `Value` : un type inattendu ne doit jamais empêcher la lecture.
    album_release_date: Option<serde_json::Value>,
    art_id: Option<serde_json::Value>,
}

#[derive(Deserialize, Default)]
struct Current {
    title: Option<String>,
    release_date: Option<serde_json::Value>,
    about: Option<serde_json::Value>,
    credits: Option<serde_json::Value>,
    art_id: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct TrackInfo {
    title: Option<String>,
    artist: Option<String>,
    track_num: Option<u32>,
    duration: Option<f64>,
    file: Option<HashMap<String, String>>,
}

/// Vrai si l'URL pointe vers bandcamp.com ou un de ses sous-domaines.
/// Garde-fou : le cookie de session ne doit jamais partir ailleurs.
pub fn is_bandcamp_host(url: &str) -> bool {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or("");
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    host == "bandcamp.com" || host.ends_with(".bandcamp.com")
}

/// Télécharge une page et renvoie ses pistes jouables (sans identification).
pub fn fetch_tracks(url: &str) -> Result<Vec<Track>> {
    fetch_tracks_auth(url, None)
}

/// Comme `fetch_tracks`, avec le cookie `identity` si fourni. Le cookie n'est envoyé qu'aux
/// domaines bandcamp.com ; les redirections sont suivies à la main pour garder ce contrôle
/// (un sous-domaine bandcamp.com peut rediriger vers le domaine personnel d'un artiste).
pub fn fetch_tracks_auth(url: &str, identity: Option<&str>) -> Result<Vec<Track>> {
    fetch_album_auth(url, identity).map(|a| a.tracks)
}

/// Infos de l'album + pistes (avec le cookie si fourni, même garde-fous que ci-dessus).
pub fn fetch_album_auth(url: &str, identity: Option<&str>) -> Result<Album> {
    parse_album(&fetch_page(url, identity)?, url)
}

/// Album + champs détectés dans la page (noms seulement), en une seule requête. Pour diagnostic.
pub fn inspect(url: &str, identity: Option<&str>) -> Result<(Album, String)> {
    let html = fetch_page(url, identity)?;
    Ok((parse_album(&html, url)?, describe_keys(&html)))
}

fn join_location(current: &str, loc: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    let scheme_end = current.find("://").map(|i| i + 3).unwrap_or(0);
    let host_end = current[scheme_end..].find('/').map(|i| i + scheme_end).unwrap_or(current.len());
    let base = &current[..host_end];
    if loc.starts_with('/') { format!("{base}{loc}") } else { format!("{base}/{loc}") }
}

fn fetch_page(url: &str, identity: Option<&str>) -> Result<String> {
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let mut current = url.to_string();
    for _ in 0..6 {
        let mut req = agent.get(&current).set("User-Agent", USER_AGENT);
        if let Some(id) = identity {
            if is_bandcamp_host(&current) {
                req = req.set("Cookie", &format!("identity={id}"));
            }
        }
        let resp = req.call().context("requête échouée")?;
        if (300..400).contains(&resp.status()) {
            let loc = resp.header("Location").context("redirection sans destination")?.to_string();
            current = join_location(&current, &loc);
            continue;
        }
        return Ok(resp.into_string()?);
    }
    bail!("trop de redirections")
}

/// Télécharge un flux audio en mémoire (mp3 128k : quelques Mo).
pub fn download(url: &str) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    ureq::get(url)
        .set("User-Agent", USER_AGENT)
        .call()
        .with_context(|| "téléchargement du flux échoué")?
        .into_reader()
        .read_to_end(&mut buf)?;
    Ok(buf)
}


/// Décode les entités HTML courantes (le JSON embarqué est échappé).
fn decode_entities(raw: &str) -> String {
    raw.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&") // en dernier, pour ne pas double-décoder
}

/// Extrait la valeur d'un attribut HTML (entre guillemets doubles) et décode
/// les entités courantes. Suffisant pour `data-tralbum`, dont le JSON est échappé.
fn extract_attr(html: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = html.find(&needle)? + needle.len();
    let len = html[start..].find('"')?;
    Some(decode_entities(&html[start..start + len]))
}

/// Date de sortie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Release {
    pub day: u32,
    pub month: u32,
    pub year: i32,
}

const MOIS: [&str; 12] = [
    "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre",
];

impl Release {
    /// « 8 mars 2024 »
    pub fn french(&self) -> String {
        let day = if self.day == 1 { "1er".to_string() } else { self.day.to_string() };
        format!("{day} {} {}", MOIS[(self.month - 1) as usize], self.year)
    }
}

/// Lit « 08 Mar 2024 00:00:00 GMT » (format de Bandcamp) ou « 2024-03-08… » (ISO).
pub fn parse_release(s: &str) -> Option<Release> {
    let s = s.trim();
    let parts: Vec<&str> = s.split_whitespace().collect();
    let (day, month, year) = if parts.len() >= 3 && parts[0].chars().all(|c| c.is_ascii_digit()) {
        let month = match parts[1].get(..3)?.to_ascii_lowercase().as_str() {
            "jan" => 1, "feb" => 2, "mar" => 3, "apr" => 4, "may" => 5, "jun" => 6,
            "jul" => 7, "aug" => 8, "sep" => 9, "oct" => 10, "nov" => 11, "dec" => 12,
            _ => return None,
        };
        (parts[0].parse::<u32>().ok()?, month, parts[2].parse::<i32>().ok()?)
    } else if s.get(4..5) == Some("-") && s.get(7..8) == Some("-") {
        (s.get(8..10)?.parse().ok()?, s.get(5..7)?.parse().ok()?, s.get(..4)?.parse().ok()?)
    } else {
        return None;
    };
    ((1..=31).contains(&day) && (1..=12).contains(&month) && (1900..=2100).contains(&year))
        .then_some(Release { day, month, year })
}

/// Infos d'album pour l'affichage. Tout est facultatif : une page peut en omettre une partie.
#[derive(Debug, Clone, Default)]
pub struct AlbumInfo {
    pub url: String,
    pub title: String,
    pub artist: String,
    pub release: Option<Release>,
    pub tags: Vec<String>,
    pub about: Option<String>,
    pub credits: Option<String>,
    /// Pochette (URL https).
    pub art_url: Option<String>,
    /// Nombre de pistes de l'album (y compris celles non écoutables en streaming).
    pub track_count: usize,
    pub duration_secs: f64,
}

#[derive(Debug, Clone)]
pub struct Album {
    pub info: AlbumInfo,
    pub tracks: Vec<Track>,
}

fn fmt_total(secs: f64) -> String {
    let mins = (secs / 60.0).round() as u64;
    if mins >= 60 { format!("{} h {:02}", mins / 60, mins % 60) } else { format!("{mins} min") }
}

impl AlbumInfo {
    /// « 8 mars 2024 · 5 pistes · 17 min » (les éléments inconnus sont omis).
    pub fn meta_line(&self) -> String {
        let mut parts = vec![];
        if let Some(r) = &self.release {
            parts.push(r.french());
        }
        if self.track_count > 0 {
            parts.push(format!("{} {}", self.track_count, if self.track_count == 1 { "piste" } else { "pistes" }));
        }
        if self.duration_secs >= 30.0 {
            parts.push(fmt_total(self.duration_secs));
        }
        parts.join(" · ")
    }
}

fn text_of(v: &Option<serde_json::Value>) -> Option<String> {
    match v {
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

fn art_id_of(v: &Option<serde_json::Value>) -> Option<String> {
    match v.as_ref()? {
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => Some(s.clone()),
        _ => None,
    }
}

#[derive(Default)]
struct LdInfo {
    date: Option<String>,
    image: Option<String>,
    tags: Vec<String>,
    keys: Vec<String>,
}

/// Bloc JSON-LD (`<script type="application/ld+json">`) : date, image et mots-clés.
fn parse_ld(html: &str) -> LdInfo {
    use serde_json::Value;
    let mut out = LdInfo::default();
    let Some(i) = html.find("application/ld+json") else { return out };
    let rest = &html[i..];
    let Some(gt) = rest.find('>') else { return out };
    let body = &rest[gt + 1..];
    let Some(end) = body.find("</script>") else { return out };
    let Ok(v) = serde_json::from_str::<Value>(body[..end].trim()) else { return out };
    if let Some(o) = v.as_object() {
        out.keys = o.keys().cloned().collect();
    }
    out.date = v.get("datePublished").and_then(Value::as_str).map(String::from);
    out.image = match v.get("image") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Array(a)) => a.iter().find_map(|x| x.as_str().map(String::from)),
        _ => None,
    };
    let clean = |s: &str| {
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    };
    out.tags = match v.get("keywords") {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().and_then(clean)).collect(),
        Some(Value::String(s)) => s.split(',').filter_map(clean).collect(),
        _ => vec![],
    };
    out
}

/// Contenu d'une balise `<meta property="…" content="…">`.
fn meta_content(html: &str, property: &str) -> Option<String> {
    let needle = format!("\"{property}\"");
    let mut rest = html;
    while let Some(p) = rest.find("<meta") {
        let tag_rest = &rest[p..];
        let end = tag_rest.find('>')?;
        let tag = &tag_rest[..end];
        if tag.contains(&needle) {
            if let Some(c) = extract_attr(tag, "content") {
                return Some(c);
            }
        }
        rest = &tag_rest[end..];
    }
    None
}

/// Noms des champs reconnus dans la page (jamais les valeurs) : sert au diagnostic (`bcplayer info`).
pub fn describe_keys(html: &str) -> String {
    let names = |v: Option<&serde_json::Value>| -> String {
        v.and_then(|v| v.as_object()).map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_else(|| "(absent)".into())
    };
    let tralbum: Option<serde_json::Value> = extract_attr(html, "data-tralbum").and_then(|r| serde_json::from_str(&r).ok());
    let ld = parse_ld(html);
    format!(
        "data-tralbum : {}\ndata-tralbum.current : {}\nld+json : {}\nog:image : {}",
        names(tralbum.as_ref()),
        names(tralbum.as_ref().and_then(|t| t.get("current"))),
        if ld.keys.is_empty() { "(absent)".to_string() } else { ld.keys.join(", ") },
        if meta_content(html, "og:image").is_some() { "oui" } else { "non" },
    )
}

pub fn parse_tracks(html: &str) -> Result<Vec<Track>> {
    parse_album(html, "").map(|a| a.tracks)
}

/// Analyse une page d'album ou de morceau : infos + pistes écoutables.
pub fn parse_album(html: &str, page_url: &str) -> Result<Album> {
    let raw = extract_attr(html, "data-tralbum")
        .ok_or_else(|| anyhow!("données data-tralbum introuvables (page non Bandcamp ou format changé ?)"))?;

    let data: TrAlbum = serde_json::from_str(&raw).context("JSON data-tralbum invalide")?;
    let cur = data.current.unwrap_or_default();
    let album = cur.title.clone().unwrap_or_default();
    let album_artist = data.artist.unwrap_or_default();
    let track_count = data.trackinfo.len();
    let duration_secs: f64 = data.trackinfo.iter().filter_map(|t| t.duration).sum();

    let ld = parse_ld(html);
    let release = [text_of(&cur.release_date), text_of(&data.album_release_date), ld.date.clone()]
        .into_iter()
        .flatten()
        .find_map(|s| parse_release(&s));
    let art_url = meta_content(html, "og:image")
        .or_else(|| ld.image.clone())
        .filter(|u| u.starts_with("https://"))
        .or_else(|| {
            art_id_of(&cur.art_id)
                .or_else(|| art_id_of(&data.art_id))
                .map(|id| format!("https://f4.bcbits.com/img/a{id}_16.jpg"))
        });
    let info = AlbumInfo {
        url: page_url.to_string(),
        title: album.clone(),
        artist: album_artist.clone(),
        release,
        tags: ld.tags.into_iter().take(10).collect(),
        about: text_of(&cur.about),
        credits: text_of(&cur.credits),
        art_url,
        track_count,
        duration_secs,
    };

    let tracks: Vec<Track> = data
        .trackinfo
        .into_iter()
        .enumerate()
        .filter_map(|(i, t)| {
            // Pas de flux = morceau non écoutable en streaming (achat seul).
            // On prend la meilleure qualité proposée.
            let files = t.file?;
            let quality = ["mp3-v0", "mp3-320", "mp3-128"]
                .iter()
                .find(|k| files.contains_key(**k))
                .map(|k| k.to_string())
                .or_else(|| files.keys().find(|k| k.starts_with("mp3")).cloned())?;
            let url = files.get(&quality)?.clone();
            Some(Track {
                number: t.track_num.unwrap_or(i as u32 + 1),
                title: t.title.unwrap_or_else(|| "(sans titre)".into()),
                artist: t.artist.filter(|a| !a.is_empty()).unwrap_or_else(|| album_artist.clone()),
                album: album.clone(),
                duration_secs: t.duration.unwrap_or(0.0),
                stream_url: url,
                quality,
            })
        })
        .collect();

    if tracks.is_empty() {
        return Err(anyhow!("aucune piste écoutable trouvée sur cette page"));
    }
    Ok(Album { info, tracks })
}

/// Une piste d'une playlist Bandcamp : elle référence une page d'album ; le flux
/// est retiré de cette page au moment de la lecture (les URL de flux expirent).
#[derive(Debug, Clone)]
pub struct PlaylistTrackRef {
    pub title: String,
    pub artist: String,
    pub album_title: String,
    /// Page de l'album à donner à `fetch_album_auth` (None = piste sans album).
    pub album_url: Option<String>,
    pub duration_secs: f64,
    pub art_url: Option<String>,
}

/// Contenu d'une playlist Bandcamp (page `bandcamp.com/…/playlist/…`).
#[derive(Debug, Clone)]
pub struct FanPlaylistPage {
    pub id: i64,
    pub title: String,
    pub tracks: Vec<PlaylistTrackRef>,
    /// Curseur de pagination (format actuel : pistes chargées par lots de 50).
    pub next_cursor: Option<i64>,
}

const PLAYLIST_TRACKS_URL: &str = "https://bandcamp.com/api/playlist/1/load_web_tracks_async";
const PLAYER_DATA_URL: &str = "https://bandcamp.com/api/player/2/player_data_web";

#[derive(Deserialize)]
struct PlaylistBlob {
    #[serde(rename = "appData")]
    app_data: Option<PlaylistAppData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlaylistAppData {
    playlist_id: Option<i64>,
    title: Option<String>,
    #[serde(default)]
    tracks: Vec<RawPlaylistTrack>,
    /// Format actuel : les pistes vivent dans `tracklist`, par lots de 50.
    tracklist: Option<RawTracklist>,
    additional_track_ids: Option<Vec<i64>>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawTracklist {
    #[serde(default)]
    tracks: Vec<RawPlaylistTrack>,
    next_cursor: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct PlayerDataResponse {
    tracklist: Option<RawTracklist>,
}

fn cursor_i64(v: &serde_json::Value) -> Option<i64> {
    match v {
        serde_json::Value::Number(n) => n.as_i64(),
        serde_json::Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPlaylistTrack {
    title: Option<String>,
    artist_name: Option<String>,
    duration: Option<f64>,
    art_id: Option<serde_json::Value>,
    album: Option<RawPlaylistAlbum>,
}

#[derive(Deserialize)]
struct RawPlaylistAlbum {
    title: Option<String>,
    url: Option<String>,
}

fn map_playlist_track(t: &RawPlaylistTrack) -> PlaylistTrackRef {
    PlaylistTrackRef {
        title: t.title.clone().unwrap_or_else(|| "(sans titre)".into()),
        artist: t.artist_name.clone().unwrap_or_default(),
        album_title: t.album.as_ref().and_then(|a| a.title.clone()).unwrap_or_default(),
        album_url: t.album.as_ref().and_then(|a| a.url.clone()).filter(|u| is_bandcamp_host(u)),
        duration_secs: t.duration.unwrap_or(0.0),
        art_url: art_id_url(&t.art_id),
    }
}

fn art_id_url(v: &Option<serde_json::Value>) -> Option<String> {
    let id = match v.as_ref()? {
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) if s.chars().all(|c| c.is_ascii_digit()) => s.clone(),
        _ => return None,
    };
    Some(format!("https://f4.bcbits.com/img/a{id}_9.jpg"))
}

/// Extrait le `data-blob` de l'élément `#PlaylistPage` (la page en contient d'autres,
/// comme `pagedata` : on cherche le premier après l'ancre, dans la même balise).
fn extract_playlist_blob(html: &str) -> Option<String> {
    const ANCHOR: &str = "id=\"PlaylistPage\"";
    const NEEDLE: &str = "data-blob=\"";
    let anchor = html.find(ANCHOR)? + ANCHOR.len();
    let start = anchor + html[anchor..].find(NEEDLE)? + NEEDLE.len();
    let len = html[start..].find('"')?;
    Some(decode_entities(&html[start..start + len]))
}

/// Décode une playlist Bandcamp depuis le HTML de sa page.
fn parse_fan_playlist(html: &str) -> Result<(FanPlaylistPage, Vec<i64>)> {
    let blob = extract_playlist_blob(html)
        .ok_or_else(|| anyhow!("données data-blob de playlist introuvables (page non Bandcamp ou format changé ?)"))?;
    let blob: PlaylistBlob = serde_json::from_str(&blob).context("JSON data-blob de playlist invalide")?;
    let app = blob.app_data.ok_or_else(|| anyhow!("appData absent de la playlist"))?;
    let id = app.playlist_id.ok_or_else(|| anyhow!("playlistId absent de la playlist"))?;
    let (tracks, next_cursor) = match &app.tracklist {
        Some(tl) => (
            tl.tracks.iter().map(map_playlist_track).collect(),
            tl.next_cursor.as_ref().and_then(cursor_i64),
        ),
        None => (app.tracks.iter().map(map_playlist_track).collect(), None),
    };
    let page = FanPlaylistPage {
        id,
        title: app.title.unwrap_or_else(|| "(sans titre)".into()),
        tracks,
        next_cursor,
    };
    Ok((page, app.additional_track_ids.unwrap_or_default()))
}

fn post_json(url: &str, body: &str, identity: Option<&str>) -> Result<String> {
    // Garde-fou : comme pour fetch_page, le cookie ne part que sur bandcamp.com.
    if !is_bandcamp_host(url) {
        bail!("refus d'envoyer une requête authentifiée hors bandcamp.com");
    }
    let mut req = ureq::post(url)
        .set("User-Agent", USER_AGENT)
        .set("Content-Type", "application/json");
    if let Some(id) = identity {
        req = req.set("Cookie", &format!("identity={id}"));
    }
    match req.send_string(body) {
        Ok(r) => Ok(r.into_string()?),
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            bail!("HTTP {code} sur {url} : {}", body.chars().take(300).collect::<String>())
        }
        Err(e) => Err(anyhow!(e)).context("requête échouée"),
    }
}

/// Télécharge une playlist Bandcamp (page + pistes au-delà du premier lot).
/// Les playlists privées nécessitent le cookie `identity`.
pub fn fetch_fan_playlist(url: &str, identity: Option<&str>) -> Result<FanPlaylistPage> {
    let html = fetch_page(url, identity)?;
    let (mut page, additional) = parse_fan_playlist(&html)?;
    let mut pages = 0;
    while let Some(cursor) = page.next_cursor {
        if pages >= 100 {
            eprintln!("playlist « {} » : trop de pages, arrêt de la pagination", page.title);
            break;
        }
        let body = serde_json::json!({ "item_type": "playlist", "item_id": page.id, "next_cursor": cursor }).to_string();
        match post_json(PLAYER_DATA_URL, &body, identity) {
            Ok(raw) => match serde_json::from_str::<PlayerDataResponse>(&raw) {
                Ok(resp) => {
                    let tl = resp.tracklist.unwrap_or_default();
                    page.tracks.extend(tl.tracks.iter().map(map_playlist_track));
                    page.next_cursor = tl.next_cursor.as_ref().and_then(cursor_i64);
                }
                Err(e) => {
                    eprintln!("suite de la playlist illisible : {e}");
                    page.next_cursor = None;
                }
            },
            Err(e) => {
                eprintln!("suite de la playlist indisponible : {e:#}");
                page.next_cursor = None;
            }
        }
        pages += 1;
    }
    if !additional.is_empty() {
        let body = serde_json::json!({ "playlist_id": page.id, "track_ids": additional }).to_string();
        match post_json(PLAYLIST_TRACKS_URL, &body, identity) {
            Ok(raw) => match serde_json::from_str::<Vec<RawPlaylistTrack>>(&raw) {
                Ok(tracks) => page.tracks.extend(tracks.iter().map(map_playlist_track)),
                Err(e) => eprintln!("pistes supplémentaires illisibles : {e}"),
            },
            Err(e) => eprintln!("pistes supplémentaires indisponibles : {e:#}"),
        }
    }
    if page.tracks.is_empty() {
        bail!(
            "playlist « {} » : aucune piste trouvée dans la page (format changé ou playlist vide ?)",
            page.title
        );
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fixture() {
        let html = r#"<html><head><script type="text/javascript"
            data-tralbum="{&quot;artist&quot;:&quot;Test Band&quot;,&quot;current&quot;:{&quot;title&quot;:&quot;Mon Album&quot;},
            &quot;trackinfo&quot;:[
              {&quot;title&quot;:&quot;Un&quot;,&quot;track_num&quot;:1,&quot;duration&quot;:61.5,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t.bcbits.com/a&quot;}},
              {&quot;title&quot;:&quot;Deux (achat seul)&quot;,&quot;track_num&quot;:2,&quot;duration&quot;:90.0,&quot;file&quot;:null}
            ]}"></script></head></html>"#;
        let t = parse_tracks(html).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].title, "Un");
        assert_eq!(t[0].artist, "Test Band");
        assert_eq!(t[0].album, "Mon Album");
        assert_eq!(t[0].stream_url, "https://t.bcbits.com/a");
    }

    #[test]
    fn bandcamp_host_check() {
        assert!(is_bandcamp_host("https://noah390.bandcamp.com/album/lacunae"));
        assert!(is_bandcamp_host("https://bandcamp.com/discover"));
        assert!(!is_bandcamp_host("https://music.example.com/album/x"));
        assert!(!is_bandcamp_host("https://evil.com/.bandcamp.com"));
        assert!(!is_bandcamp_host("https://x.bandcamp.com.evil.com/a"));
        assert!(!is_bandcamp_host("https://bandcamp.com@evil.com/a"));
        assert!(!is_bandcamp_host("ftp://x.bandcamp.com/a"));
    }

    #[test]
    fn redirect_join() {
        assert_eq!(join_location("https://a.bandcamp.com/album/x", "/album/y"), "https://a.bandcamp.com/album/y");
        assert_eq!(join_location("https://a.bandcamp.com", "z"), "https://a.bandcamp.com/z");
        assert_eq!(join_location("https://a.bandcamp.com/x", "https://b.com/y"), "https://b.com/y");
    }

    #[test]
    fn best_quality_preferred() {
        let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;T&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;u128&quot;,&quot;mp3-v0&quot;:&quot;uv0&quot;}}]}"></script>"#;
        let t = parse_tracks(html).unwrap();
        assert_eq!((t[0].quality.as_str(), t[0].stream_url.as_str()), ("mp3-v0", "uv0"));
    }

    const ALBUM_PAGE: &str = r#"<html><head>
        <meta property="og:image" content="https://f4.bcbits.com/img/a123_10.jpg">
        <script type="application/ld+json">{"@type":"MusicAlbum","datePublished":"08 Mar 2024 00:00:00 GMT",
          "image":"https://f4.bcbits.com/img/a999_5.jpg","keywords":["ambient","drone"," experimental "]}</script>
        <script data-tralbum="{&quot;artist&quot;:&quot;Noah&quot;,&quot;art_id&quot;:456,
          &quot;current&quot;:{&quot;title&quot;:&quot;Lacunae&quot;,&quot;release_date&quot;:&quot;01 Feb 2023 00:00:00 GMT&quot;,
            &quot;about&quot;:&quot;Un album calme.&quot;,&quot;credits&quot;:null,&quot;art_id&quot;:123},
          &quot;trackinfo&quot;:[
            {&quot;title&quot;:&quot;Un&quot;,&quot;track_num&quot;:1,&quot;duration&quot;:120.0,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;https://t/a&quot;}},
            {&quot;title&quot;:&quot;Deux&quot;,&quot;track_num&quot;:2,&quot;duration&quot;:1000.0,&quot;file&quot;:null}]}"></script></head></html>"#;

    #[test]
    fn album_info_full() {
        let a = parse_album(ALBUM_PAGE, "https://noah390.bandcamp.com/album/lacunae").unwrap();
        let i = &a.info;
        assert_eq!((i.title.as_str(), i.artist.as_str()), ("Lacunae", "Noah"));
        assert_eq!(i.release, Some(Release { day: 1, month: 2, year: 2023 })); // current.release_date prioritaire
        assert_eq!(i.tags, vec!["ambient", "drone", "experimental"]);
        assert_eq!(i.about.as_deref(), Some("Un album calme."));
        assert_eq!(i.credits, None);
        assert_eq!(i.art_url.as_deref(), Some("https://f4.bcbits.com/img/a123_10.jpg")); // og:image prioritaire
        assert_eq!(i.track_count, 2); // y compris le morceau non écoutable
        assert_eq!(a.tracks.len(), 1);
        assert_eq!(i.meta_line(), "1er février 2023 · 2 pistes · 19 min");
    }

    #[test]
    fn album_info_degrades_gracefully() {
        // Aucune méta, aucun ld+json, champs de types inattendus : la lecture doit rester possible.
        let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;current&quot;:{&quot;title&quot;:&quot;T&quot;,&quot;release_date&quot;:12345,&quot;about&quot;:[1],&quot;art_id&quot;:&quot;77&quot;},
          &quot;trackinfo&quot;:[{&quot;title&quot;:&quot;x&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;u&quot;}}]}"></script>"#;
        let a = parse_album(html, "").unwrap();
        assert_eq!(a.info.release, None);
        assert_eq!(a.info.about, None);
        assert!(a.info.tags.is_empty());
        assert_eq!(a.info.art_url.as_deref(), Some("https://f4.bcbits.com/img/a77_16.jpg")); // repli sur art_id
        assert_eq!(a.info.meta_line(), "1 piste");
    }

    #[test]
    fn release_parsing() {
        assert_eq!(parse_release("08 Mar 2024 00:00:00 GMT"), Some(Release { day: 8, month: 3, year: 2024 }));
        assert_eq!(parse_release("2021-12-31T00:00:00Z"), Some(Release { day: 31, month: 12, year: 2021 }));
        assert_eq!(parse_release("31 Dec 2021").unwrap().french(), "31 décembre 2021");
        assert_eq!(parse_release("n'importe quoi"), None);
        assert_eq!(parse_release("45 Mar 2024 00:00:00 GMT"), None);
        assert_eq!(parse_release("éé"), None); // pas de panique sur de l'UTF-8
    }

    #[test]
    fn describe_lists_names_only() {
        let d = describe_keys(ALBUM_PAGE);
        assert!(d.contains("release_date") && d.contains("keywords") && d.contains("og:image : oui"));
        assert!(!d.contains("Lacunae") && !d.contains("Noah")); // jamais de valeurs
    }

    #[test]
    fn missing_data_is_an_error() {
        assert!(parse_tracks("<html></html>").is_err());
    }

    #[test]
    fn fan_playlist_parsing() {
        let blob = serde_json::json!({
            "appData": {
                "playlistId": 777,
                "title": "Favoris & co",
                "isPrivate": true,
                "tracklist": {
                    "itemType": "playlist",
                    "itemId": 777,
                    "nextCursor": 2,
                    "tracks": [
                    {"id": 1, "title": "Un", "artistName": "Noah", "duration": 61.5, "artId": 456,
                     "album": {"id": 2, "title": "Lacunae", "url": "https://noah390.bandcamp.com/album/lacunae"}},
                    {"id": 3, "title": "Orpheline", "artistName": "Seule", "duration": 120, "artId": "789", "album": null},
                    {"id": 4, "title": "Piège", "artistName": "X", "duration": 0, "artId": 1,
                     "album": {"id": 5, "title": "Y", "url": "https://evil.com/album/z"}}
                    ]
                }
            }
        })
        .to_string();
        let escaped = blob.replace('&', "&amp;").replace('"', "&quot;");
        let html = format!(
            r#"<html><body><div id="pagedata" data-blob="{{}}"></div><div id="PlaylistPage" data-blob="{}"></div></body></html>"#,
            escaped
        );
        let (page, additional) = parse_fan_playlist(&html).unwrap();
        assert_eq!((page.id, page.title.as_str()), (777, "Favoris & co"));
        assert_eq!(additional, Vec::<i64>::new());
        assert_eq!(page.next_cursor, Some(2));
        assert_eq!(page.tracks.len(), 3);
        let t0 = &page.tracks[0];
        assert_eq!(t0.title, "Un");
        assert_eq!(t0.artist, "Noah");
        assert_eq!(t0.album_title, "Lacunae");
        assert_eq!(t0.album_url.as_deref(), Some("https://noah390.bandcamp.com/album/lacunae"));
        assert_eq!(t0.art_url.as_deref(), Some("https://f4.bcbits.com/img/a456_9.jpg"));
        assert_eq!(page.tracks[1].art_url.as_deref(), Some("https://f4.bcbits.com/img/a789_9.jpg"));
        assert_eq!(page.tracks[1].album_url, None); // piste sans album
        // Hors bandcamp.com : l'URL d'album est écartée (le cookie n'irait pas là-bas,
        // mais une page arbitraire n'est pas jouable non plus).
        assert_eq!(page.tracks[2].album_url, None);
    }

    #[test]
    fn fan_playlist_legacy_parsing() {
        let blob = serde_json::json!({
            "appData": {
                "playlistId": 42,
                "title": "Ancien format",
                "additionalTrackIds": [9],
                "tracks": [
                    {"id": 1, "title": "Un", "artistName": "Noah", "duration": 61.5, "artId": 456,
                     "album": {"id": 2, "title": "Lacunae", "url": "https://noah390.bandcamp.com/album/lacunae"}}
                ]
            }
        })
        .to_string();
        let escaped = blob.replace('&', "&amp;").replace('"', "&quot;");
        let html = format!(
            r#"<html><body><div id="PlaylistPage" data-blob="{}"></div></body></html>"#,
            escaped
        );
        let (page, additional) = parse_fan_playlist(&html).unwrap();
        assert_eq!(page.id, 42);
        assert_eq!(additional, vec![9]);
        assert_eq!(page.next_cursor, None);
        assert_eq!(page.tracks.len(), 1);
    }

    #[test]
    fn fan_playlist_missing_blob_is_an_error() {
        assert!(parse_fan_playlist("<html><div id=\"PlaylistPage\"></div></html>").is_err());
        assert!(parse_fan_playlist("<html></html>").is_err());
    }
}
