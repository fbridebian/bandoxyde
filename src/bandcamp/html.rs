//! Mini-outils HTML partagés par l'analyse des pages Bandcamp (`parse.rs`) et des pages d'artiste (`locations.rs`) :
//! décodage des entités, lecture d'un attribut, contenu d'un élément et texte d'un fragment. Aucun accès réseau ici.

/// Décode `&quot;`, `&#39;`, `&#x27;`, `&nbsp;`, `&lt;`, `&gt;` et `&amp;` en une seule passe (une entité décodée n'est jamais
/// redécodée : `&amp;quot;` donne `&quot;`). `data-tralbum` pèse souvent plusieurs centaines de Ko.
fn decode_entities(raw: &str) -> String {
    const ENTITIES: [(&str, char); 7] =
        [("&quot;", '"'), ("&#39;", '\''), ("&#x27;", '\''), ("&nbsp;", ' '), ("&lt;", '<'), ("&gt;", '>'), ("&amp;", '&')];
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

/// Extrait la valeur d'un attribut HTML (entre guillemets doubles) et décode
/// les entités courantes. Suffisant pour `data-tralbum`, dont le JSON est échappé.
pub fn extract_attr(html: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = html.find(&needle)? + needle.len();
    let len = html[start..].find('"')?;
    Some(decode_entities(&html[start..start + len]))
}

/// Comme `extract_attr`, mais en cherchant après `anchor` (ex. `id="PlaylistPage"`).
pub fn extract_attr_after(html: &str, anchor: &str, name: &str) -> Option<String> {
    let pos = html.find(anchor)?;
    extract_attr(&html[pos..], name)
}

/// Balises sans contenu ni balise fermante.
const VOID_TAGS: &[&str] = &["br", "hr", "img", "input", "meta", "link", "wbr"];

/// Contenu HTML d'un élément : de `start` (juste après le `>` de sa balise ouvrante) jusqu'à sa balise
/// fermante, en tenant compte des éléments imbriqués. `None` si elle est introuvable (ou trop loin).
pub(crate) fn inner_html(html: &str, start: usize) -> Option<&str> {
    let mut depth = 0_i32;
    let mut i = start;
    while let Some(off) = html[i..].find('<') {
        let lt = i + off;
        if lt - start > 5000 {
            return None;
        }
        let rest = &html[lt + 1..];
        if rest.starts_with("!--") {
            i = lt + 1 + rest.find("-->")? + 3;
            continue;
        }
        let gt = lt + 1 + rest.find('>')?;
        let tag = &html[lt + 1..gt];
        if tag.starts_with('/') {
            if depth == 0 {
                return Some(&html[start..lt]);
            }
            depth -= 1;
        } else {
            let name = tag.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
            if !tag.ends_with('/') && !VOID_TAGS.contains(&name.as_str()) {
                depth += 1;
            }
        }
        i = gt + 1;
    }
    None
}

/// Texte d'un fragment HTML : balises retirées (chacune compte pour une espace), entités décodées,
/// espaces normalisées. `<span>Lille</span>, <span>France</span>` donne `Lille, France`.
pub(crate) fn text_content(inner: &str) -> String {
    let mut out = String::new();
    let mut rest = inner;
    while let Some(p) = rest.find('<') {
        out.push_str(&rest[..p]);
        out.push(' ');
        let after = &rest[p..];
        let end = if after.starts_with("<!--") { after.find("-->").map(|e| e + 3) } else { after.find('>').map(|e| e + 1) };
        match end {
            Some(e) => rest = &after[e..],
            None => return clean(&out),
        }
    }
    out.push_str(rest);
    clean(&out)
}

fn clean(s: &str) -> String {
    decode_entities(s).split_whitespace().collect::<Vec<_>>().join(" ").replace(" ,", ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entites_decodees_en_une_passe() {
        assert_eq!(decode_entities("sans entite"), "sans entite");
        assert_eq!(decode_entities("&quot;a&quot; &lt;b&gt; &#39;c&#39; &amp; d"), "\"a\" <b> 'c' & d");
        assert_eq!(decode_entities("&amp;quot;"), "&quot;"); // pas de double décodage
        assert_eq!(decode_entities("a & b &inconnu; &"), "a & b &inconnu; &");
        assert_eq!(decode_entities("é&amp;ü"), "é&ü");
    }

    #[test]
    fn entites_de_texte_decodees() {
        assert_eq!(decode_entities("l&#x27;an&nbsp;2"), "l'an 2");
        assert_eq!(decode_entities("&amp;lt;"), "&lt;"); // la passe unique vaut aussi pour le texte des pages d'artiste
    }

    #[test]
    fn attribut_lu_et_decode() {
        assert_eq!(extract_attr(r#"<a href="x?a=1&amp;b=2">"#, "href").as_deref(), Some("x?a=1&b=2"));
        assert_eq!(extract_attr(r#"<a href="x">"#, "src"), None);
        assert_eq!(extract_attr_after(r#"<i src="no"><img src="yes">"#, "<img", "src").as_deref(), Some("yes"));
    }

    #[test]
    fn contenu_et_texte_d_un_element() {
        let html = r#"<p><span>Lille</span>, <span>France</span></p>"#;
        let inner = inner_html(html, 3).unwrap();
        assert_eq!(inner, "<span>Lille</span>, <span>France</span>");
        assert_eq!(text_content(inner), "Lille, France");
        assert_eq!(inner_html("<b>jamais fermé", 3), None);
        assert_eq!(text_content("a<br>b &amp; c<!-- x -->"), "a b & c");
    }
}
