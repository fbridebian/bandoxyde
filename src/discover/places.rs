//! Recherche de lieux (`geoname_search`) : `Place`, pour filtrer discover par localisation.

use super::text;
use crate::bandcamp;
use anyhow::{anyhow, Context, Result};
use serde_json::Value;

/// Un lieu proposé par `geoname_search` : `id` = GeoNames ID, à passer en `geoname_id` à discover_web.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub id: u64,
    pub name: String,
    /// Nom affiché, avec la région (« Paris, Île-de-France »).
    pub fullname: String,
}

/// Texte envoyé à `geoname_search` : le serveur ne comprend que le nom de la ville (« Lille, France » ou
/// « Lille fr » ne donnent rien) ; on garde donc ce qui précède la première virgule.
fn place_query(q: &str) -> &str {
    q.split(',').next().unwrap_or("").trim()
}

/// Cherche des lieux par leur nom (POST /api/location/1/geoname_search, sans cookie).
pub fn search_places(q: &str, n: u32) -> Result<Vec<Place>> {
    let body = serde_json::json!({ "q": place_query(q), "n": n, "geocoder_fallback": false });
    parse_places(&bandcamp::post_json("https://bandcamp.com/api/location/1/geoname_search", &body.to_string())?)
}

/// Analyse la réponse de `geoname_search` (`results[]` : `id` en texte, `name`, `fullname`).
pub fn parse_places(raw: &str) -> Result<Vec<Place>> {
    let v: Value = serde_json::from_str(raw).context("réponse geoname_search illisible")?;
    if v.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(anyhow!("recherche de lieux en erreur"));
    }
    let arr = v.get("results").and_then(Value::as_array).ok_or_else(|| anyhow!("geoname_search : format de réponse inattendu"))?;
    Ok(arr
        .iter()
        .filter_map(|r| {
            let id = match r.get("id")? {
                Value::String(s) => s.parse::<u64>().ok()?,
                Value::Number(n) => n.as_u64()?,
                _ => return None,
            };
            let name = text(r, "name")?;
            let fullname = text(r, "fullname").filter(|f| !f.is_empty()).unwrap_or_else(|| name.clone());
            Some(Place { id, name, fullname })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_parsing() {
        let raw = r#"{"ok":true,"results":[
            {"id":"2988507","name":"Paris","fullname":"Paris, Île-de-France"},
            {"id":4303602,"name":"Paris","fullname":"Paris, Kentucky"},
            {"id":"x","name":"Cassé","fullname":"Cassé"}],"count":3}"#;
        let v = parse_places(raw).unwrap();
        assert_eq!(v.len(), 2); // l'identifiant illisible est sauté
        assert_eq!(v[0], Place { id: 2988507, name: "Paris".into(), fullname: "Paris, Île-de-France".into() });
        assert_eq!(v[1].id, 4303602);
        assert!(parse_places(r#"{"ok":true,"results":[],"count":0}"#).unwrap().is_empty());
        assert!(parse_places(r#"{"ok":false}"#).is_err());
        assert!(parse_places(r#"{"ok":true}"#).is_err());
        assert_eq!(place_query("Lille, France"), "Lille");
        assert_eq!(place_query("  Paris "), "Paris");
    }
}
