//! Analyse d'une page Bandcamp (album ou morceau) : extraction de `data-tralbum`, du JSON-LD et des balises `<meta>`,
//! types `Track` / `Album` / `AlbumInfo`. Aucun accès réseau ici (voir `http.rs`).

use super::http::join_location;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub number: u32,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub stream_url: String,
    /// Clé du flux retenu (ex. "mp3-128", "mp3-v0").
    pub quality: String,
    /// Page du morceau (`title_link`), si la page en donne une : permet d'ajouter
    /// juste ce morceau à une playlist locale.
    pub url: Option<String>,
    /// Pochette de la piste (dans une playlist, chaque piste peut avoir la sienne) ;
    /// sinon celle de l'album.
    pub art_url: Option<String>,
    /// Page de l'album d'origine (renseigné pour les pistes de playlist) : permet
    /// d'afficher dans l'en-tête les mêmes infos qu'en lecture d'album direct
    /// (date de sortie, tags, à propos, crédits, lien). `None` pour un album chargé
    /// directement (les infos sont déjà celles de la page).
    pub album_url: Option<String>,
    /// Fichier mp3 local (téléchargement hors ligne) : prioritaire sur `stream_url`.
    #[serde(default)]
    pub local_file: Option<PathBuf>,
}

#[derive(Deserialize)]
struct TrAlbum {
    artist: Option<String>,
    current: Option<Current>,
    /// Sur une page de morceau : URL (souvent relative) de l'album d'origine.
    album_url: Option<String>,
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
    title_link: Option<String>,
    file: Option<HashMap<String, String>>,
}

/// Extrait la valeur d'un attribut HTML (entre guillemets doubles) et décode
/// les entités courantes. Suffisant pour `data-tralbum`, dont le JSON est échappé.
pub fn extract_attr(html: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = html.find(&needle)? + needle.len();
    let len = html[start..].find('"')?;
    Some(decode_entities(&html[start..start + len]))
}

/// Décode `&quot;`, `&#39;`, `&lt;`, `&gt;` et `&amp;` en une seule passe (une entité décodée n'est jamais
/// redécodée : `&amp;quot;` donne `&quot;`). `data-tralbum` pèse souvent plusieurs centaines de Ko.
fn decode_entities(raw: &str) -> String {
    const ENTITIES: [(&str, char); 5] = [("&quot;", '"'), ("&#39;", '\''), ("&lt;", '<'), ("&gt;", '>'), ("&amp;", '&')];
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        match ENTITIES.iter().find(|(e, _)| rest.starts_with(e)) {
            Some((e, c)) => {
                out.push(*c);
                rest = &rest[e.len()..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Comme `extract_attr`, mais en cherchant après `anchor` (ex. `id="PlaylistPage"`).
pub fn extract_attr_after(html: &str, anchor: &str, name: &str) -> Option<String> {
    let pos = html.find(anchor)?;
    extract_attr(&html[pos..], name)
}

/// URL de l'album indiquée à la racine de `data-tralbum` (présente sur les pages
/// de morceau : `album_url` y pointe vers l'album d'origine, souvent en relatif).
pub fn page_album_url(html: &str, page_url: &str) -> Option<String> {
    let raw = extract_attr(html, "data-tralbum")?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    v.get("album_url")
        .and_then(|u| u.as_str())
        .filter(|u| u.starts_with('/') || u.starts_with("http"))
        .map(|u| join_location(page_url, u))
        .filter(|u| u.starts_with("https://"))
}

/// Date de sortie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub day: u32,
    pub month: u32,
    pub year: i32,
}

const MOIS: [&str; 12] =
    ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];

impl Release {
    /// « 8 mars 2024 »
    pub fn french(&self) -> String {
        let day = if self.day == 1 { "1er".to_string() } else { self.day.to_string() };
        // `month` peut venir d'un fichier de cache relu tel quel : jamais d'index direct.
        let month = MOIS.get(self.month.wrapping_sub(1) as usize).copied().unwrap_or("?");
        format!("{day} {month} {}", self.year)
    }
}

/// Lit « 08 Mar 2024 00:00:00 GMT » (format de Bandcamp) ou « 2024-03-08… » (ISO).
pub fn parse_release(s: &str) -> Option<Release> {
    let s = s.trim();
    let parts: Vec<&str> = s.split_whitespace().collect();
    let (day, month, year) = if parts.len() >= 3 && parts[0].chars().all(|c| c.is_ascii_digit()) {
        let month = match parts[1].get(..3)?.to_ascii_lowercase().as_str() {
            "jan" => 1,
            "feb" => 2,
            "mar" => 3,
            "apr" => 4,
            "may" => 5,
            "jun" => 6,
            "jul" => 7,
            "aug" => 8,
            "sep" => 9,
            "oct" => 10,
            "nov" => 11,
            "dec" => 12,
            _ => return None,
        };
        (parts[0].parse::<u32>().ok()?, month, parts[2].parse::<i32>().ok()?)
    } else if s.get(4..5) == Some("-") && s.get(7..8) == Some("-") {
        (s.get(8..10)?.parse().ok()?, s.get(5..7)?.parse().ok()?, s.get(..4)?.parse().ok()?)
    } else {
        return None;
    };
    ((1..=31).contains(&day) && (1..=12).contains(&month) && (1900..=2100).contains(&year)).then_some(Release { day, month, year })
}

/// Infos d'album pour l'affichage. Tout est facultatif : une page peut en omettre une partie.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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
    /// URL de l'album d'origine quand la page est un morceau (`album_url` racine de
    /// data-tralbum, rendue absolue). Sert notamment à indexer les téléchargements.
    #[serde(default)]
    pub page_album_url: Option<String>,
    /// Nombre de pistes de l'album (y compris celles non écoutables en streaming).
    pub track_count: usize,
    pub duration_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Album {
    pub info: AlbumInfo,
    pub tracks: Vec<Track>,
}

fn fmt_total(secs: f64) -> String {
    let mins = (secs / 60.0).round() as u64;
    if mins >= 60 {
        format!("{} h {:02}", mins / 60, mins % 60)
    } else {
        format!("{mins} min")
    }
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

/// Noms des champs reconnus dans la page (jamais les valeurs) : sert au diagnostic (`bandoxyde info`).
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

/// Infos d'album seules (sans exiger de piste écoutable) — utile en lecture de playlist,
/// où l'album d'une piste peut n'être pas écoutable en streaming.
pub fn parse_album_info(html: &str, page_url: &str) -> Result<AlbumInfo> {
    Ok(parse_album_parts(html, page_url)?.0)
}

fn parse_album_parts(html: &str, page_url: &str) -> Result<(AlbumInfo, Vec<Track>)> {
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
        .or_else(|| art_id_of(&cur.art_id).or_else(|| art_id_of(&data.art_id)).map(|id| format!("https://f4.bcbits.com/img/a{id}_16.jpg")));
    let page_album_url = data
        .album_url
        .as_deref()
        .filter(|u| u.starts_with('/') || u.starts_with("http"))
        .map(|u| join_location(page_url, u))
        .filter(|u| u.starts_with("https://"));
    let info = AlbumInfo {
        url: page_url.to_string(),
        title: album.clone(),
        artist: album_artist.clone(),
        release,
        tags: ld.tags.into_iter().take(10).collect(),
        about: text_of(&cur.about),
        credits: text_of(&cur.credits),
        art_url,
        page_album_url,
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
            // Page du morceau (title_link, souvent relatif) rendue absolue.
            let page = t
                .title_link
                .filter(|l| l.starts_with('/') || l.starts_with("http"))
                .map(|l| join_location(page_url, &l))
                .filter(|u| u.starts_with("https://"));
            Some(Track {
                number: t.track_num.unwrap_or(i as u32 + 1),
                title: t.title.unwrap_or_else(|| "(sans titre)".into()),
                artist: t.artist.filter(|a| !a.is_empty()).unwrap_or_else(|| album_artist.clone()),
                album: album.clone(),
                duration_secs: t.duration.unwrap_or(0.0),
                stream_url: url,
                quality,
                url: page,
                art_url: info.art_url.clone(),
                album_url: None, // l'album est déjà affiché en entier
                local_file: None,
            })
        })
        .collect();

    Ok((info, tracks))
}

/// Analyse une page d'album ou de morceau : infos + pistes écoutables.
pub fn parse_album(html: &str, page_url: &str) -> Result<Album> {
    let (info, tracks) = parse_album_parts(html, page_url)?;
    if tracks.is_empty() {
        return Err(anyhow!("aucune piste écoutable trouvée sur cette page"));
    }
    Ok(Album { info, tracks })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_tracks(html: &str) -> Result<Vec<Track>> {
        parse_album(html, "").map(|a| a.tracks)
    }

    #[test]
    fn entites_decodees_en_une_passe() {
        assert_eq!(decode_entities("sans entite"), "sans entite");
        assert_eq!(decode_entities("&quot;a&quot; &lt;b&gt; &#39;c&#39; &amp; d"), "\"a\" <b> 'c' & d");
        assert_eq!(decode_entities("&amp;quot;"), "&quot;"); // pas de double décodage
        assert_eq!(decode_entities("a & b &inconnu; &"), "a & b &inconnu; &");
        assert_eq!(decode_entities("é&amp;ü"), "é&ü");
    }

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
    fn best_quality_preferred() {
        let html = r#"<script data-tralbum="{&quot;artist&quot;:&quot;A&quot;,&quot;trackinfo&quot;:[{&quot;title&quot;:&quot;T&quot;,&quot;file&quot;:{&quot;mp3-128&quot;:&quot;u128&quot;,&quot;mp3-v0&quot;:&quot;uv0&quot;}}]}"></script>"#;
        let t = parse_tracks(html).unwrap();
        assert_eq!((t[0].quality.as_str(), t[0].stream_url.as_str()), ("mp3-v0", "uv0"));
    }

    const ALBUM_PAGE: &str = r#"<html><head>
        <meta property="og:image" content="https://f4.bcbits.com/img/a123_10.jpg">
        <script type="application/ld+json">{"@type":"MusicAlbum","datePublished":"08 Mar 2024 00:00:00 GMT",
          "image":"https://f4.bcbits.com/img/a999_5.jpg","keywords":["ambient","drone"," experimental "]}</script>
        <script data-tralbum="{&quot;artist&quot;:&quot;Noah&quot;,&quot;art_id&quot;:456,&quot;album_url&quot;:&quot;/album/lacunae&quot;,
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
        assert_eq!(i.page_album_url.as_deref(), Some("https://noah390.bandcamp.com/album/lacunae")); // rendu absolu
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
    fn release_french_ne_panique_pas_sur_mois_invalide() {
        // Un cache disque édité à la main ne doit jamais faire planter l'UI.
        assert_eq!(Release { day: 1, month: 0, year: 2024 }.french(), "1er ? 2024");
        assert_eq!(Release { day: 5, month: 13, year: 2024 }.french(), "5 ? 2024");
        assert_eq!(Release { day: 8, month: 3, year: 2024 }.french(), "8 mars 2024");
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
}
