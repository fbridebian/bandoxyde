//! Mini HTML tools shared by the parsing of Bandcamp pages (`parse/`) and artist pages (`locations.rs`):
//! entity decoding, reading an attribute, an element's content and a fragment's text. No network access here.

/// Decodes `&quot;`, `&#39;`, `&#x27;`, `&nbsp;`, `&lt;`, `&gt;` and `&amp;` in a single pass (a decoded entity is never
/// decoded again: `&amp;quot;` gives `&quot;`). `data-tralbum` is often several hundred KB.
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

/// Extracts the value of an HTML attribute (between double quotes) and decodes
/// the common entities. Enough for `data-tralbum`, whose JSON is escaped. The name must start the text or follow a
/// whitespace: `src` does not match `data-src`.
pub fn extract_attr(html: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let at = html.match_indices(&needle).map(|(i, _)| i).find(|&i| i == 0 || html.as_bytes()[i - 1].is_ascii_whitespace())?;
    let start = at + needle.len();
    let len = html[start..].find('"')?;
    Some(decode_entities(&html[start..start + len]))
}

/// Like `extract_attr`, but searching after `anchor` (e.g. `id="PlaylistPage"`).
pub fn extract_attr_after(html: &str, anchor: &str, name: &str) -> Option<String> {
    let pos = html.find(anchor)?;
    extract_attr(&html[pos..], name)
}

/// Tags with no content and no closing tag.
const VOID_TAGS: &[&str] = &["br", "hr", "img", "input", "meta", "link", "wbr"];

/// HTML content of an element: from `start` (just after the `>` of its opening tag) up to its
/// closing tag, accounting for nested elements. `None` if it cannot be found (or is too far).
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

/// Text of an HTML fragment: tags removed (each counts as one space), entities decoded, whitespace
/// normalized. `<span>Lille</span>, <span>France</span>` gives `Lille, France`.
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
    fn entities_decoded_in_a_single_pass() {
        assert_eq!(decode_entities("no entity"), "no entity");
        assert_eq!(decode_entities("&quot;a&quot; &lt;b&gt; &#39;c&#39; &amp; d"), "\"a\" <b> 'c' & d");
        assert_eq!(decode_entities("&amp;quot;"), "&quot;"); // no double decoding
        assert_eq!(decode_entities("a & b &unknown; &"), "a & b &unknown; &");
        assert_eq!(decode_entities("é&amp;ü"), "é&ü");
    }

    #[test]
    fn text_entities_decoded() {
        assert_eq!(decode_entities("l&#x27;an&nbsp;2"), "l'an 2");
        assert_eq!(decode_entities("&amp;lt;"), "&lt;"); // the single pass also applies to the text of artist pages
    }

    #[test]
    fn attribute_read_and_decoded() {
        assert_eq!(extract_attr(r#"<a href="x?a=1&amp;b=2">"#, "href").as_deref(), Some("x?a=1&b=2"));
        assert_eq!(extract_attr(r#"<a href="x">"#, "src"), None);
        assert_eq!(extract_attr_after(r#"<i src="no"><img src="yes">"#, "<img", "src").as_deref(), Some("yes"));
    }

    #[test]
    fn attribute_name_must_start_a_word() {
        // `data-src` and `srcset` do not answer for `src`; the real one is found after them.
        assert_eq!(extract_attr(r#"<img data-src="lazy" src="real">"#, "src").as_deref(), Some("real"));
        assert_eq!(extract_attr(r#"<img data-src="lazy">"#, "src"), None);
        assert_eq!(extract_attr("<a\n\thref=\"x\">", "href").as_deref(), Some("x")); // newline or tab before the name
        assert_eq!(extract_attr(r#"src="first""#, "src").as_deref(), Some("first")); // at the very start
        assert_eq!(extract_attr(r#"<a data-href="no">"#, "href"), None);
    }

    #[test]
    fn content_and_text_of_an_element() {
        let html = r#"<p><span>Lille</span>, <span>France</span></p>"#;
        let inner = inner_html(html, 3).unwrap();
        assert_eq!(inner, "<span>Lille</span>, <span>France</span>");
        assert_eq!(text_content(inner), "Lille, France");
        assert_eq!(inner_html("<b>never closed", 3), None);
        assert_eq!(text_content("a<br>b &amp; c<!-- x -->"), "a b & c");
    }
}
