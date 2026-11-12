//! Connexion par formulaire Bandcamp (`POST /login_cb`) : obtient un cookie `identity`
//! neuf sans passer par les outils de développement du navigateur.
//!
//! - GET  /login      -> jeton CSRF (`<meta name="csrf-token">`) **et cookies de session**
//!                       (à renvoyer au POST : sans eux, /login_cb répond 400 « oops »)
//! - POST /login_cb   -> form `user.name` / `login.password` / `login.twofactor`…
//!                       + headers `X-CSRF-TOKEN` et `Cookie` ; succès = JSON `{ok:true}`
//!                       + `Set-Cookie: identity=…`
//!
//! Le mot de passe n'est jamais stocké ni journalisé : seul le cookie de session est
//! conservé (par l'appelant, via `secrets::save`). Endpoint non documenté : même
//! niveau de risque que les autres API utilisées, avec gestion d'erreur propre.

use crate::bandcamp;
use anyhow::{bail, Context, Result};
use serde_json::Value;

/// Résultat d'une tentative de connexion par formulaire.
#[derive(Debug, Clone)]
pub struct LoginOutcome {
    /// Cookie `identity` reçu (succès).
    pub identity: Option<String>,
    /// La réponse signale qu'un code 2FA est demandé (`login.twofactor` en erreur).
    pub needs_twofactor: bool,
    /// reCAPTCHA Enterprise exigé (`login.captcha`) : Bandcamp estampille les clients
    /// non-navigateurs ; le jeton demandé ne peut être produit que par un vrai navigateur,
    /// le formulaire est alors bloqué (utiliser le cookie « identity » à la place).
    pub needs_captcha: bool,
    /// Message d'erreur lisible (identifiants invalides…).
    pub error: Option<String>,
}

impl LoginOutcome {
    pub fn ok(identity: String) -> Self {
        Self { identity: Some(identity), needs_twofactor: false, needs_captcha: false, error: None }
    }
}

/// Extrait le jeton CSRF de la page de login (`<meta name="csrf-token" content="…">`).
pub fn csrf_token(login_page_html: &str) -> Option<String> {
    bandcamp::extract_attr_after(login_page_html, "name=\"csrf-token\"", "content")
}

/// Extrait la paire `nom=valeur` d'un header `Set-Cookie` (partie avant le premier `;`).
fn cookie_pair(set_cookie: &str) -> Option<String> {
    let first = set_cookie.split(';').next()?.trim();
    (!first.is_empty()).then(|| first.to_string())
}

/// Extrait la valeur du cookie `identity` d'un header `Set-Cookie`.
pub fn identity_from_set_cookie(set_cookie: &str) -> Option<String> {
    let pair = cookie_pair(set_cookie)?;
    let value = pair.strip_prefix("identity=")?.trim().trim_matches('"');
    (!value.is_empty()).then(|| value.to_string())
}

fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", pct_encode(k), pct_encode(v))).collect::<Vec<_>>().join("&")
}

/// Analyse la réponse JSON de `/login_cb`.
pub fn parse_login_response(raw: &str) -> (bool, bool, bool, Option<String>) {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return (false, false, false, Some("réponse illisible".to_string()));
    };
    let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let mut needs_twofactor = false;
    let mut needs_captcha = false;
    let mut messages = vec![];
    if let Some(errs) = v.get("errors").and_then(Value::as_array) {
        for e in errs {
            let field = e.get("field").and_then(Value::as_str).unwrap_or("");
            let reason = e.get("reason").and_then(Value::as_str).unwrap_or("");
            match field {
                "login.twofactor" => needs_twofactor = true,
                "login.captcha" => needs_captcha = true,
                _ => {}
            }
            if !reason.is_empty() {
                messages.push(format!("{field}: {reason}"));
            }
        }
    }
    let error = if messages.is_empty() { None } else { Some(messages.join(" ; ")) };
    (ok, needs_twofactor, needs_captcha, error)
}

/// Tente une connexion par formulaire. `twofactor` : code 2FA si le compte en a un.
pub fn login_form(username: &str, password: &str, twofactor: Option<&str>) -> Result<LoginOutcome> {
    if username.trim().is_empty() || password.is_empty() {
        bail!("identifiant et mot de passe requis");
    }
    // 1. Page de login -> jeton CSRF + cookies de session. Le POST doit les renvoyer
    //    (vérifié en live : sans le cookie de session, /login_cb répond 400 « oops »).
    let page_resp = bandcamp::call_with_retry(
        || {
            bandcamp::agent()
                .get("https://bandcamp.com/login")
                .set("User-Agent", bandcamp::USER_AGENT)
                .set("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
                .set("Accept-Language", "fr-FR,fr;q=0.9,en;q=0.8")
                .call()
        },
        true,
    )?;
    let cookie_hdr = page_resp
        .all("set-cookie")
        .iter()
        .filter_map(|c| cookie_pair(c))
        .collect::<Vec<_>>()
        .join("; ");
    let page = page_resp.into_string()?;
    let csrf = csrf_token(&page).context("jeton CSRF introuvable sur la page de login (format changé ?)")?;

    // 2. POST /login_cb : champs tels que envoyés par le formulaire web (bundle login_2016),
    //    avec le jeton CSRF en header et les cookies de session du GET.
    let tf = twofactor.unwrap_or("").trim();
    let pairs: Vec<(&str, &str)> = vec![
        ("user.name", username.trim()),
        ("login.password", password),
        ("login.twofactor", tf),
        ("login.twofactor_remember", if tf.is_empty() { "" } else { "on" }),
        ("login.from", ""),
        ("to_band_path", ""),
    ];
    let body = form_encode(&pairs);
    let resp = bandcamp::call_with_retry(
        || {
            bandcamp::agent()
                .post("https://bandcamp.com/login_cb")
                .set("User-Agent", bandcamp::USER_AGENT)
                .set("Accept", "application/json")
                .set("Accept-Language", "fr-FR,fr;q=0.9,en;q=0.8")
                .set("Origin", "https://bandcamp.com")
                .set("Content-Type", "application/x-www-form-urlencoded")
                .set("Referer", "https://bandcamp.com/login")
                .set("X-CSRF-TOKEN", &csrf)
                .set("Cookie", &cookie_hdr)
                .send_string(&body)
        },
        true,
    )?;
    let identity = resp
        .all("set-cookie")
        .iter()
        .find_map(|c| identity_from_set_cookie(c));
    let raw = resp.into_string()?;
    let (ok, needs_twofactor, needs_captcha, error) = parse_login_response(&raw);
    if ok {
        if let Some(id) = &identity {
            return Ok(LoginOutcome::ok(id.clone()));
        }
    }
    Ok(LoginOutcome {
        identity,
        needs_twofactor,
        needs_captcha,
        error: error.or_else(|| if ok { None } else { Some("identifiants refusés".to_string()) }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csrf_extraction() {
        let html = r#"<head><meta name="csrf-token" content="AbC123_x-y" /></head>"#;
        assert_eq!(csrf_token(html).as_deref(), Some("AbC123_x-y"));
        assert_eq!(csrf_token("<html></html>"), None);
    }

    #[test]
    fn cookie_pair_extraction() {
        assert_eq!(
            cookie_pair("csrf_token=abc%3D; domain=.bandcamp.com; path=/; secure; HttpOnly"),
            Some("csrf_token=abc%3D".to_string())
        );
        assert_eq!(cookie_pair("BACKENDID3=flexo-1; path=/; Secure"), Some("BACKENDID3=flexo-1".to_string()));
        assert_eq!(cookie_pair(""), None);
    }

    #[test]
    fn set_cookie_parsing() {
        assert_eq!(
            identity_from_set_cookie("identity=7%09abc123; Path=/; Domain=.bandcamp.com; Secure; HttpOnly"),
            Some("7%09abc123".to_string())
        );
        assert_eq!(identity_from_set_cookie(r#"identity="quoted"; Path=/"#), Some("quoted".to_string()));
        assert_eq!(identity_from_set_cookie("other=x; Path=/"), None);
        assert_eq!(identity_from_set_cookie("identity=; Path=/"), None);
    }

    #[test]
    fn login_response_parsing() {
        let (ok, tf, captcha, err) = parse_login_response(r#"{"ok":true}"#);
        assert!(ok && !tf && !captcha && err.is_none());
        let (ok, tf, captcha, err) =
            parse_login_response(r#"{"ok":false,"errors":[{"field":"login.twofactor","reason":"missing"},{"field":"user.name","reason":"noMatch"}]}"#);
        assert!(!ok && tf && !captcha);
        assert!(err.unwrap().contains("login.twofactor"));
        let (_, _, captcha, _) =
            parse_login_response(r#"{"ok":false,"errors":[{"field":"login.captcha","reason":"missing"}]}"#);
        assert!(captcha);
        let (ok, ..) = parse_login_response("pas du json");
        assert!(!ok);
    }

    #[test]
    fn form_encoding() {
        assert_eq!(form_encode(&[("a", "1"), ("b", "x y&z")]), "a=1&b=x%20y%26z");
    }

    #[test]
    fn live_login_page_has_csrf() {
        // Lancé seulement avec BCPLAYER_LIVE=1 : /login expose le jeton CSRF et pose les
        // cookies de session indispensables au POST /login_cb (sinon celui-ci répond 400).
        if std::env::var_os("BCPLAYER_LIVE").is_none() {
            return;
        }
        let resp = bandcamp::call_with_retry(
            || bandcamp::agent().get("https://bandcamp.com/login").set("User-Agent", bandcamp::USER_AGENT).call(),
            true,
        )
        .unwrap();
        assert!(!resp.all("set-cookie").is_empty());
        let page = resp.into_string().unwrap();
        assert!(csrf_token(&page).is_some());
    }
}
