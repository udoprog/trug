//! Finding `<link data-trug ...>` directives in an index.html and replacing them in place,
//! leaving every other byte of the document as it was.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Directive {
    /// The whole tag, `<` to `>`.
    pub range: Range<usize>,
    /// Names, lowercased, and values as the document writes them.
    pub attrs: Vec<(String, String)>,
}

impl Directive {
    /// The attribute as the document writes it, character references and all.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// The attribute's value, with its character references decoded.
    pub fn value(&self, name: &str) -> Option<String> {
        self.attr(name).map(decode)
    }
}

/// A tag found by [`next_tag`].
struct Tag {
    /// The tag name, lowercased.
    name: String,
    /// Whether it is an end tag, `</name>`.
    end: bool,
    /// The whole tag, `<` to `>`.
    range: Range<usize>,
    attrs: Vec<(String, String)>,
}

/// Elements whose contents are text, in which `<` starts no other tag.
const TEXT_ELEMENTS: &[&str] = &[
    "iframe", "noembed", "noframes", "script", "style", "textarea", "title", "xmp",
];

/// The next tag at or after `*at` outside comments and [`TEXT_ELEMENTS`], moving `*at` past it,
/// and past the text when it opens such an element. Follows how browsers read a document: `<`
/// starts a tag only before a letter, or `/` and a letter. `None` at the end of the document or
/// at a tag that is never closed.
fn next_tag(html: &str, at: &mut usize) -> Option<Tag> {
    loop {
        let offset = html.get(*at..)?.find('<')?;
        let start = at.checked_add(offset)?;
        let rest = html.get(start..)?;
        let after = rest.strip_prefix('<')?;
        let (end, named) = match after.strip_prefix('/') {
            Some(named) => (true, named),
            None => (false, after),
        };
        if !named.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let skipped = if after.starts_with("!--") {
                comment_len(rest)
            } else if after.starts_with(['!', '?']) || (end && !named.is_empty()) {
                // A doctype, or what is read as a comment.
                rest.find('>').and_then(|len| len.checked_add(1))
            } else {
                Some(1)
            };
            *at = skipped
                .and_then(|len| start.checked_add(len))
                .unwrap_or(html.len());
            continue;
        }
        let name_len = named
            .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .unwrap_or(named.len());
        let (name, inside) = named.split_at_checked(name_len)?;
        let name = name.to_ascii_lowercase();
        let (attrs, after) = attributes(inside)?;
        let tag_end = html.len().checked_sub(after.len())?;
        *at = if !end && TEXT_ELEMENTS.contains(&name.as_str()) {
            text_end(html, tag_end, &name)
        } else {
            tag_end
        };
        return Some(Tag {
            name,
            end,
            range: start..tag_end,
            attrs,
        });
    }
}

/// The length of the comment `text` starts with, `None` when it is never closed.
fn comment_len(text: &str) -> Option<usize> {
    // `<!-->` and `<!--->` are whole comments, so the dashes that open one may also close it.
    let body = text.get(2..)?;
    [("-->", 0), ("--!>", 2)]
        .into_iter()
        .filter_map(|(close, from)| {
            let found = body.get(from..)?.find(close)?;
            found.checked_add(from)?.checked_add(close.len())
        })
        .min()?
        .checked_add(2)
}

/// Where the text of the element `name` ends, from `from`: at its end tag.
fn text_end(html: &str, from: usize, name: &str) -> usize {
    let close = format!("</{name}");
    let mut at = from;
    while let Some(found) = find_ci(html, at, &close) {
        let Some(after) = found.checked_add(close.len()) else {
            break;
        };
        match html.as_bytes().get(after) {
            Some(b) if b.is_ascii_whitespace() || matches!(b, b'/' | b'>') => return found,
            _ => at = after,
        }
    }
    html.len()
}

/// What a page itself writes of classes and styles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Written {
    /// The words of its `class` attributes.
    pub classes: Vec<String>,
    /// The contents of its `<style>` elements.
    pub styles: Vec<String>,
    /// Its `style` attributes.
    pub inline: Vec<String>,
}

pub(crate) fn written(html: &str) -> Written {
    let mut out = Written::default();
    let mut at = 0;
    while let Some(tag) = next_tag(html, &mut at) {
        if tag.end {
            continue;
        }
        if tag.name == "style" {
            let contents = html.get(tag.range.end..at).unwrap_or_default();
            out.styles.push(contents.to_owned());
        }
        for (key, value) in &tag.attrs {
            match key.as_str() {
                "class" => out
                    .classes
                    .extend(decode(value).split_whitespace().map(str::to_owned)),
                "style" => out.inline.push(decode(value)),
                _ => {}
            }
        }
    }
    out
}

pub fn directives(html: &str) -> Vec<Directive> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(tag) = next_tag(html, &mut at) {
        if is_directive(&tag) {
            found.push(Directive {
                range: tag.range,
                attrs: tag.attrs,
            });
        }
    }
    found
}

fn is_directive(tag: &Tag) -> bool {
    tag.name == "link" && !tag.end && tag.attrs.iter().any(|(key, _)| key == "data-trug")
}

/// The line of the first `<link data-trug>` that [`directives`] does not find, since a browser
/// would not see a link there either: in the text of an element such as `<title>`, perhaps one
/// never closed, or itself never closed. Those in comments, and in scripts and styles that end, are
/// left out by choice.
pub fn missed_directive(html: &str) -> Option<usize> {
    let mut at = 0;
    let mut from = 0;
    let found = loop {
        let tag = next_tag(html, &mut at);
        // What the tag before left unread: text, but for comments.
        let (text, chosen) = match &tag {
            Some(tag) => {
                let chosen = matches!(tag.name.as_str(), "script" | "style") && at < html.len();
                (tag.range.end..at, chosen)
            }
            None => (from..html.len(), false),
        };
        if !chosen && let Some(found) = raw_directive(html, text) {
            break found;
        }
        from = at;
        tag?;
    };
    let before = html.get(..found)?;
    before.matches('\n').count().checked_add(1)
}

/// Where a `<link` with a `data-trug` attribute, closed or not, starts in `range`, outside
/// comments.
fn raw_directive(html: &str, range: Range<usize>) -> Option<usize> {
    let mut at = range.start;
    while at < range.end {
        let start = at.checked_add(html.get(at..range.end)?.find('<')?)?;
        let rest = html.get(start..range.end)?;
        if rest.starts_with("<!--") {
            at = start.checked_add(comment_len(rest)?)?;
            continue;
        }
        at = start.checked_add(1)?;
        let is_link = rest
            .get(..5)
            .is_some_and(|name| name.eq_ignore_ascii_case("<link"));
        let inside = rest.get(5..).unwrap_or_default();
        let inside = inside.split(['<', '>']).next().unwrap_or_default();
        if is_link
            && inside.starts_with(|c: char| c.is_ascii_whitespace())
            && inside
                .split(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '/'))
                .any(|word| word.eq_ignore_ascii_case("data-trug"))
        {
            return Some(start);
        }
    }
    None
}

/// The `<base data-trug-public-url>` tag, if the document has one.
pub fn public_url_base(html: &str) -> Option<Directive> {
    let mut at = 0;
    while let Some(tag) = next_tag(html, &mut at) {
        if tag.name == "base"
            && !tag.end
            && tag
                .attrs
                .iter()
                .any(|(key, _)| key == "data-trug-public-url")
        {
            return Some(Directive {
                range: tag.range,
                attrs: tag.attrs,
            });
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

/// The attributes of a tag, given what follows its name, and what follows its `>`; `None` when
/// it is never closed. A quote is only one where a value starts. Of attributes with the same
/// name the first counts.
fn attributes(mut text: &str) -> Option<(Vec<(String, String)>, &str)> {
    let space = |c: char| c.is_ascii_whitespace();
    let mut attrs: Vec<(String, String)> = Vec::new();
    loop {
        text = text.trim_start_matches(|c: char| space(c) || c == '/');
        if let Some(after) = text.strip_prefix('>') {
            return Some((attrs, after));
        }
        // A `=` where a name starts is part of it.
        let key_len = text
            .char_indices()
            .find(|&(at, c)| space(c) || matches!(c, '/' | '>') || (c == '=' && at > 0))?
            .0;
        let (key, rest) = text.split_at_checked(key_len)?;
        text = rest.trim_start_matches(space);
        let mut value = "";
        if let Some(rest) = text.strip_prefix('=') {
            let rest = rest.trim_start_matches(space);
            (value, text) = if let Some(inner) = rest.strip_prefix('"') {
                inner.split_once('"')?
            } else if let Some(inner) = rest.strip_prefix('\'') {
                inner.split_once('\'')?
            } else {
                rest.split_at_checked(rest.find(|c: char| space(c) || c == '>')?)?
            };
        }
        let key = key.to_ascii_lowercase();
        if !attrs.iter().any(|(other, _)| *other == key) {
            attrs.push((key, value.to_owned()));
        }
    }
}

/// `text` with its numeric character references and those of HTML's own syntax (`&amp;`, `&lt;`,
/// `&gt;`, `&quot;` and `&apos;`) decoded. Any other `&` stands for itself.
fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let decoded = after
            .split_once(';')
            .and_then(|(name, after)| Some((reference(name)?, after)));
        match decoded {
            Some((c, after)) => {
                out.push(c);
                rest = after;
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The character `&name;` stands for.
fn reference(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        return char::from_u32(code.ok()?).filter(|c| *c != '\0');
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => return None,
    })
}

/// The file name `name` as a URL's path segment, percent-encoded so that it also needs no escape
/// in an attribute or a script's string.
pub fn encode_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~@+".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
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
    let mut next = |end: bool| loop {
        let tag = next_tag(html, &mut at)?;
        if tag.name == "head" && tag.end == end {
            break Some(tag.range);
        }
    };
    let open = next(false)?;
    let close = next(true)?;
    Some(html.get(open.end..close.start)?.trim())
}

/// Elements a head holds. Any other tag ends a head without a `</head>`, and starts the body.
const HEAD_ELEMENTS: &[&str] = &[
    "base", "basefont", "bgsound", "head", "html", "link", "meta", "noframes", "noscript",
    "script", "style", "template", "title",
];

/// Where to insert head content when there is no directive to take the place of: before
/// `</head>`, else where the head ends without one.
pub fn head_end(html: &str) -> usize {
    let mut at = 0;
    // What is in these is not part of the page, or only without scripts.
    let mut inert = 0usize;
    let mut body = None;
    while let Some(tag) = next_tag(html, &mut at) {
        let name = tag.name.as_str();
        if matches!(name, "template" | "noscript") {
            inert = if tag.end {
                inert.saturating_sub(1)
            } else {
                inert.saturating_add(1)
            };
        } else if inert > 0 {
            continue;
        } else if name == "head" && tag.end {
            return tag.range.start;
        } else if body.is_none() && (!HEAD_ELEMENTS.contains(&name) || (name == "html" && tag.end))
        {
            body = Some(tag.range.start);
        }
    }
    body.unwrap_or(html.len())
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
    fn reads_the_classes_and_styles_a_page_writes() {
        let html = "<body class=\"app-body  wide\" style='--x: 1'><!-- <b class=no> -->\
                    <STYLE media=\"a>b\">.a { b: c }</STYLE><script>'<b class=no>'</script>\
                    <noscript><b CLASS=late&#45;2></b></noscript></body class=no><style>.open {";
        let written = written(html);
        assert_eq!(written.classes, ["app-body", "wide", "late-2"]);
        assert_eq!(written.styles, [".a { b: c }", ".open {"]);
        assert_eq!(written.inline, ["--x: 1"]);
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
                written(prefix);
                head_end(prefix);
            }
        }
        assert_eq!(directives("<").len(), 0);
        assert_eq!(directives("<!--").len(), 0);
        assert_eq!(directives("<script>").len(), 0);
        assert_eq!(written("<style"), Written::default());
        let attr = |key: &str, value: &str| (key.to_owned(), value.to_owned());
        assert_eq!(
            attributes(" a b= c='d x'y =z /=w a=2/>rest"),
            Some((
                vec![
                    attr("a", ""),
                    attr("b", "c='d"),
                    attr("x'y", "z"),
                    attr("=w", ""),
                ],
                "rest"
            ))
        );
        for open in ["", " a", " a=", " a=\"b>", " a='b>", " a=b"] {
            assert_eq!(attributes(open), None, "{open:?}");
        }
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

    #[test]
    fn text_with_a_less_than_hides_no_directive() {
        let link = "<link data-trug rel=\"css\" href=\"a.css\">";
        for before in [
            "<title>a < b, don't</title>",
            "<title>\"<link data-trug>\" isn't one</title>",
            "<TEXTAREA rows='</textarea>'>it's <b </TextArea >",
            "a < b, don't ",
            "a <3 \"b",
            "<!doctype html public \"it's>",
            "<?xml don't ?>",
            "</ don't>",
            "</>'",
            "<!-->'<!--->\"<!-- <b --!>",
            "<p don't class=x'y>",
            "<script>'</scripty>'</script>",
            "<link-card title=\"a>b\">",
        ] {
            let html = format!("{before}{link}</head>");
            let found = directives(&html);
            assert_eq!(found.len(), 1, "{html}");
            assert_eq!(html.get(found[0].range.clone()), Some(link), "{html}");
        }
        assert!(directives("<link-card data-trug></link data-trug>").is_empty());
    }

    #[test]
    fn directives_no_browser_would_see_are_told() {
        for (html, line) in [
            ("<title>a\n<title>\n<link data-trug rel=css>", Some(3)),
            ("<textarea><LINK rel=x data-trug></textarea>", Some(1)),
            ("<p>\n\n<link rel=\"css\" data-trug href=\"a.css>", Some(3)),
            ("<link data-trug rel=css><title>x</title>", None),
            (
                "<!-- <link data-trug> --><script>'<link data-trug>'</script>",
                None,
            ),
            ("<style>/* <link data-trug> */</style>", None),
            ("<script src=a.js>\n<link data-trug rel=css>", Some(2)),
            (
                "<title><link data-trugs> <link rel=data-trugged></title>",
                None,
            ),
            ("<p>&lt;link data-trug></p> < link data-trug", None),
            ("<!-- <link data-trug>", None),
        ] {
            assert_eq!(missed_directive(html), line, "{html}");
        }
    }

    #[test]
    fn the_head_ends_at_its_end_tag_or_where_the_body_starts() {
        for (head, rest) in [
            ("<!doctype html><head><title>x</title>", "</HEAD><body>"),
            // Not in a comment, a script or a template.
            (
                "<head><!-- </head> --><script>'</head>'</script><template><p></head></template>",
                "</head>",
            ),
            // `</header>` is no end of the head.
            (
                "<!doctype html>\n<title>x</title>\n",
                "<body><header></header></body>",
            ),
            ("<!doctype html><meta charset=utf-8>", "<p>x"),
            ("<html><head><noscript><p></noscript>", "<div></div></html>"),
            ("<!doctype html><title>x</title>", "</html>"),
            ("<!doctype html><title>x</title>", ""),
        ] {
            assert_eq!(head_end(&format!("{head}{rest}")), head.len(), "{head}");
        }
    }

    #[test]
    fn values_are_decoded_and_names_encoded() {
        let html = "<link data-trug href=\"a&amp;b&#32;&#x26;&lt;&copy;&c.css\">";
        let found = directives(html);
        assert_eq!(
            found[0].value("href").as_deref(),
            Some("a&b &<&copy;&c.css")
        );
        // Kept as written for the output.
        assert!(found[0].attr("href").is_some_and(|v| v.contains("&amp;b")));
        assert_eq!(decode("&#0;&#x110000;&#;&"), "&#0;&#x110000;&#;&");
        assert_eq!(encode_name("a#b c-1.css"), "a%23b%20c-1.css");
        assert_eq!(encode_name("i%.png"), "i%25.png");
        assert_eq!(encode_name("é'\"&@2x.png"), "%C3%A9%27%22%26@2x.png");
        assert_eq!(encode_name("app_bg-0f.wasm"), "app_bg-0f.wasm");
    }
}
