//! Finding `<link data-trug ...>` directives in an index.html and replacing them in place,
//! leaving every other byte of the document as it was.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Directive {
    /// The whole tag, `<` to `>`.
    pub range: Range<usize>,
    pub attrs: Vec<(String, String)>,
}

impl Directive {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// A tag found by [`next_tag`].
struct Tag<'a> {
    /// The tag name, lowercased.
    name: String,
    /// The whole tag, `<` to `>`.
    range: Range<usize>,
    /// The text between the name and the closing `>`.
    attrs: &'a str,
}

/// The next tag at or after `*at` outside comments, scripts and styles, moving `*at` past it.
/// `None` at the end of the document or at a tag that is never closed.
fn next_tag<'a>(html: &'a str, at: &mut usize) -> Option<Tag<'a>> {
    loop {
        let offset = html.get(*at..)?.find('<')?;
        let start = at.checked_add(offset)?;
        let rest = html.get(start..)?;
        if rest.starts_with("<!--") {
            *at = match rest.find("-->") {
                Some(end) => start.checked_add(end)?.checked_add("-->".len())?,
                None => html.len(),
            };
            continue;
        }
        let after = rest.strip_prefix('<')?;
        let name_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        let name = after.get(..name_len)?.to_ascii_lowercase();
        if name == "script" || name == "style" {
            let close = format!("</{name}");
            *at = find_ci(html, start, &close)
                .and_then(|found| found.checked_add(close.len()))
                .unwrap_or(html.len());
            continue;
        }
        let end = tag_end(html.as_bytes(), start)?;
        let attrs_start = start.checked_add(1)?.checked_add(name_len)?;
        let attrs = html.get(attrs_start..end)?;
        *at = end.checked_add(1)?;
        return Some(Tag {
            name,
            range: start..*at,
            attrs,
        });
    }
}

pub fn directives(html: &str) -> Vec<Directive> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(tag) = next_tag(html, &mut at) {
        if tag.name == "link" {
            let attrs = attributes(tag.attrs);
            if attrs.iter().any(|(key, _)| key == "data-trug") {
                found.push(Directive {
                    range: tag.range,
                    attrs,
                });
            }
        }
    }
    found
}

/// The `<base data-trug-public-url>` tag, if the document has one.
pub fn public_url_base(html: &str) -> Option<Directive> {
    let mut at = 0;
    while let Some(tag) = next_tag(html, &mut at) {
        if tag.name == "base" {
            let attrs = attributes(tag.attrs);
            if attrs.iter().any(|(key, _)| key == "data-trug-public-url") {
                return Some(Directive {
                    range: tag.range,
                    attrs,
                });
            }
        }
    }
    None
}

/// `<name attrs...>` with the named attributes dropped and `set` added or replacing its value.
pub fn tag(name: &str, attrs: &[(String, String)], drop: &[&str], set: (&str, &str)) -> String {
    let mut out = format!("<{name}");
    let mut done = false;
    for (key, value) in attrs {
        if drop.contains(&key.as_str()) {
            continue;
        }
        if key == set.0 {
            done = true;
            push_attr(&mut out, key, set.1);
        } else {
            push_attr(&mut out, key, value);
        }
    }
    if !done {
        push_attr(&mut out, set.0, set.1);
    }
    out.push('>');
    out
}

fn push_attr(out: &mut String, key: &str, value: &str) {
    out.push_str(&format!(" {key}=\"{}\"", value.replace('"', "&quot;")));
}

fn find_ci(html: &str, from: usize, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(from);
    }
    html.as_bytes()
        .get(from..)?
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle.as_bytes()))?
        .checked_add(from)
}

fn tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut quote = None;
    for (at, &b) in bytes.iter().enumerate().skip(start) {
        match (quote, b) {
            (None, b'"' | b'\'') => quote = Some(b),
            (Some(q), b) if b == q => quote = None,
            (None, b'>') => return Some(at),
            _ => {}
        }
    }
    None
}

fn attributes(mut text: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    loop {
        text = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        let key_len = text
            .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/')
            .unwrap_or(text.len());
        let Some((key, rest)) = text.split_at_checked(key_len) else {
            break;
        };
        if key.is_empty() {
            break;
        }
        text = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        let mut value = "";
        if let Some(rest) = text.strip_prefix('=') {
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
            let quoted = rest
                .strip_prefix('"')
                .map(|inner| (inner, '"'))
                .or_else(|| rest.strip_prefix('\'').map(|inner| (inner, '\'')));
            if let Some((inner, quote)) = quoted {
                let (inside, after) = inner.split_once(quote).unwrap_or((inner, ""));
                value = inside;
                text = after;
            } else {
                let end = rest
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(rest.len());
                (value, text) = rest.split_at_checked(end).unwrap_or((rest, ""));
            }
        }
        attrs.push((key.to_ascii_lowercase(), value.to_owned()));
    }
    attrs
}

/// Replaces each range with its text; ranges must not overlap, and ranges that do or that fall
/// outside the document are skipped.
pub fn replace(html: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(html.len());
    let mut at = 0;
    for (range, text) in edits {
        let Some(before) = html.get(at..range.start) else {
            continue;
        };
        if html.get(range.clone()).is_none() {
            continue;
        }
        out.push_str(before);
        out.push_str(&text);
        at = range.end;
    }
    out.push_str(html.get(at..).unwrap_or_default());
    out
}

/// What is between `<head>` and `</head>`, trimmed; `None` without a head element.
pub fn head_inner(html: &str) -> Option<&str> {
    let mut at = 0;
    let open = loop {
        let tag = next_tag(html, &mut at)?;
        if tag.name == "head" {
            break tag;
        }
    };
    let close = loop {
        let tag = next_tag(html, &mut at)?;
        let text = html.get(tag.range.clone())?.as_bytes();
        let name = text.get(2..).unwrap_or_default();
        let name_len = name
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        if text.starts_with(b"</") && name.get(..name_len)?.eq_ignore_ascii_case(b"head") {
            break tag;
        }
    };
    Some(html.get(open.range.end..close.range.start)?.trim())
}

/// Where to insert head content when there is no directive to take the place of: before `</head>`.
pub fn head_end(html: &str) -> usize {
    find_ci(html, 0, "</head").unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_data_trug_links() {
        let html = r#"<head><link rel="stylesheet" href="a.css"><link data-trug rel="rust" href="Cargo.toml"/>
<LINK rel='icon' HREF=x.png DATA-TRUG data-target-path="s/i"></head>"#;
        let found = directives(html);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].attr("rel"), Some("rust"));
        assert_eq!(found[0].attr("href"), Some("Cargo.toml"));
        assert_eq!(found[1].attr("rel"), Some("icon"));
        assert_eq!(found[1].attr("href"), Some("x.png"));
        assert_eq!(found[1].attr("data-target-path"), Some("s/i"));
        assert_eq!(
            html.get(found[0].range.clone()),
            Some(r#"<link data-trug rel="rust" href="Cargo.toml"/>"#)
        );
    }

    #[test]
    fn finds_base_and_rebuilds_tags() {
        let html = r#"<!-- <base data-trug-public-url> --><base data-trug-public-url href="/x/" target=_top>"#;
        let base = public_url_base(html).unwrap();
        assert_eq!(base.attr("href"), Some("/x/"));
        assert_eq!(
            tag(
                "base",
                &base.attrs,
                &["data-trug-public-url"],
                ("href", "/y/")
            ),
            r#"<base href="/y/" target="_top">"#
        );
        assert!(public_url_base("<base href=/>").is_none());
    }

    #[test]
    fn skips_comments_and_scripts() {
        let html = r#"<!-- <link data-trug rel="rust"> --><script>var a = "<link data-trug>";</script><link data-trug rel="rust">"#;
        assert_eq!(directives(html).len(), 1);
    }

    #[test]
    fn replace_keeps_everything_else() {
        let html = "a\r\n <link data-trug rel=\"x\"> \tb";
        let found = directives(html);
        let out = replace(html, vec![(found[0].range.clone(), "Z".into())]);
        assert_eq!(out, "a\r\n Z \tb");
    }

    #[test]
    fn quoted_gt_does_not_end_a_tag() {
        let html = r#"<link data-trug rel="x" title="a>b">"#;
        assert_eq!(directives(html)[0].attr("title"), Some("a>b"));
    }

    #[test]
    fn survives_unicode_and_truncated_input() {
        let html = "é<link data-trug rel='ü' href=ä>ö<link data-trug rel=\"x";
        let found = directives(html);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].attr("rel"), Some("ü"));
        assert_eq!(found[0].attr("href"), Some("ä"));
        for end in 0..=html.len() {
            if let Some(prefix) = html.get(..end) {
                directives(prefix);
                public_url_base(prefix);
                head_end(prefix);
            }
        }
        assert_eq!(directives("<").len(), 0);
        assert_eq!(directives("<!--").len(), 0);
        assert_eq!(directives("<script>").len(), 0);
        assert_eq!(
            attributes("a b= c='d"),
            vec![
                ("a".to_owned(), String::new()),
                ("b".to_owned(), "c='d".to_owned()),
            ]
        );
    }

    #[test]
    fn replace_skips_bad_ranges() {
        assert_eq!(
            replace(
                "abc",
                vec![(1..2, "X".into()), (1..3, "Y".into()), (5..6, "Z".into())]
            ),
            "aXc"
        );
    }

    #[test]
    fn head_inner_is_the_head_elements_contents() {
        let html = "<!DOCTYPE html><HTML><Head lang=x>\n<title>a</title>\n<script>'</head>'</script>\n</HEAD><body><header>h</header></body></html>";
        assert_eq!(
            head_inner(html),
            Some("<title>a</title>\n<script>'</head>'</script>")
        );
        assert_eq!(
            head_inner("<html><body><header></header></body></html>"),
            None
        );
        assert_eq!(
            head_inner("<head><a></header></head>"),
            Some("<a></header>")
        );
        assert_eq!(head_inner("<head></head>"), Some(""));
    }
}
