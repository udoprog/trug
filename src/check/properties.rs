//! The **undefined** finding: a custom property a `var()` uses without a fallback that no
//! rule of the compiled stylesheets or of the page's own styles declares and no Rust source
//! writes.
//!
//! The reading is lexical. In CSS, a `--name` (not inside a longer identifier) right after
//! `var(` is a use, one followed by `:` outside parentheses (a style query's) or after
//! `@property` a definition; comments and strings are skipped. In Rust, any `--name` outside a comment defines it: a `style`
//! attribute's `--name: ..` or `set_property("--name", ..)`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::classes::{escape, matches, starts_unquoted, unescape};
use crate::config::Style;

/// A custom property used without a fallback that nothing defines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Undefined {
    /// With its `--`, without its escapes.
    pub name: String,
    /// Where it is used: `file:line` in the Sass, else the stylesheet compiled.
    pub at: Vec<String>,
}

/// The custom properties `css` names.
#[derive(Debug, Default)]
pub(crate) struct Properties {
    /// Declared (`--x: ..`, `@property --x`).
    pub defined: BTreeSet<String>,
    /// Used in a `var()` without a fallback, with the 1-based line of each use.
    pub bare: BTreeMap<String, Vec<usize>>,
}

/// Reads the custom properties of `css`; `line_comments` for Sass's `//` comments.
pub(crate) fn properties(css: &str, line_comments: bool) -> Properties {
    let text = blank(css, line_comments);
    let bytes = text.as_bytes();
    let mut out = Properties::default();
    let mut i = 0usize;
    // The parentheses open at `counted`.
    let mut depth = 0usize;
    let mut counted = 0usize;
    while let Some(rest) = text.get(i..) {
        let Some(found) = rest.find("--") else {
            break;
        };
        let start = i.saturating_add(found);
        let end = ident_end(bytes, start.saturating_add(2));
        i = end.max(start.saturating_add(2));
        if start > 0
            && bytes
                .get(start.wrapping_sub(1))
                .copied()
                .is_some_and(is_ident)
        {
            continue;
        }
        if end <= start.saturating_add(2) {
            continue;
        }
        let Some(name) = text.get(start..end) else {
            continue;
        };
        let name = unescape(name);
        depth = parentheses(text.get(counted..start).unwrap_or_default(), depth);
        counted = start;
        let before = text.get(..start).unwrap_or_default().trim_end();
        let after = text.get(end..).unwrap_or_default().trim_start();
        let is_var = before
            .len()
            .checked_sub(4)
            .and_then(|at| before.get(at..))
            .is_some_and(|tail| tail.eq_ignore_ascii_case("var("));
        if is_var {
            if !after.starts_with(',') {
                let line = text
                    .get(..start)
                    .unwrap_or_default()
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count()
                    .saturating_add(1);
                out.bare.entry(name).or_default().push(line);
            }
        } else if (after.starts_with(':') && depth == 0) || before.ends_with("@property") {
            out.defined.insert(name);
        }
    }
    out
}

/// Whether a byte continues a CSS identifier (non-ASCII bytes do).
fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte >= 0x80
}

/// The end of the identifier `at` is in, its escapes included.
fn ident_end(bytes: &[u8], mut at: usize) -> usize {
    while let Some(byte) = bytes.get(at).copied() {
        let next = at.saturating_add(1);
        if is_ident(byte) {
            at = next;
        } else if byte == b'\\' && bytes.get(next).is_some_and(|b| *b != b'\n') {
            let hex = |at: &usize| bytes.get(*at).is_some_and(u8::is_ascii_hexdigit);
            let digits = (next..next.saturating_add(6)).take_while(hex).count();
            at = next.saturating_add(digits.max(1));
            if digits > 0 && bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
                at = at.saturating_add(1);
            }
        } else {
            break;
        }
    }
    at
}

/// How many parentheses are open after `css`, `depth` being so before it. A block starts and
/// ends with none.
fn parentheses(css: &str, mut depth: usize) -> usize {
    let mut chars = css.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '(' => depth = depth.saturating_add(1),
            ')' => depth = depth.saturating_sub(1),
            '{' | '}' => depth = 0,
            _ => {}
        }
    }
    depth
}

/// `css` with its comments and strings turned to spaces, newlines kept.
fn blank(css: &str, line_comments: bool) -> String {
    let mut out = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    let space = |c: char| if c == '\n' { '\n' } else { ' ' };
    // Whether it is in an unquoted `url(..)`, where `//` starts no comment.
    let mut url = false;
    while let Some(c) = chars.next() {
        match c {
            '(' if out
                .len()
                .checked_sub(3)
                .and_then(|at| out.get(at..))
                .is_some_and(|word| word.eq_ignore_ascii_case("url")) =>
            {
                url = starts_unquoted(chars.clone());
            }
            ')' | '\n' => url = false,
            _ => {}
        }
        match c {
            '\\' => {
                out.push(c);
                out.extend(chars.next());
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                out.push_str("  ");
                let mut last = ' ';
                for c in chars.by_ref() {
                    out.push(space(c));
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            '/' if line_comments && !url && chars.peek() == Some(&'/') => {
                out.push(' ');
                for c in chars.by_ref() {
                    out.push(space(c));
                    if c == '\n' {
                        break;
                    }
                }
            }
            '"' | '\'' => {
                out.push(' ');
                let mut escaped = false;
                for d in chars.by_ref() {
                    out.push(space(d));
                    if escaped {
                        escaped = false;
                    } else if d == '\\' {
                        escaped = true;
                    } else if d == c || d == '\n' {
                        break;
                    }
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Whether `code`, Rust with its comments stripped, writes `name` (`--x`) whole.
fn writes(code: &str, name: &str) -> bool {
    let bytes = code.as_bytes();
    let mut from = 0usize;
    while let Some(found) = code.get(from..).and_then(|rest| rest.find(name)) {
        let start = from.saturating_add(found);
        let end = start.saturating_add(name.len());
        let open = start == 0
            || !bytes
                .get(start.wrapping_sub(1))
                .copied()
                .is_some_and(is_ident);
        if open && !bytes.get(end).copied().is_some_and(is_ident) {
            return true;
        }
        from = start.saturating_add(1);
    }
    false
}

/// The undefined properties, and the `[style] properties` patterns that match no property a
/// `var()` uses without a fallback.
///
/// `css` is each compiled stylesheet (as shown, and its CSS), `sass` each Sass or CSS file
/// they were compiled from, `page` the styles the page writes itself, which are read for
/// definitions only, `code` each Rust source with its comments stripped.
pub(crate) fn undefined(
    css: &[(PathBuf, String)],
    sass: &[(PathBuf, String)],
    page: &[&str],
    code: &[(PathBuf, String)],
    style: &Style,
) -> (Vec<Undefined>, Vec<String>) {
    let mut defined = BTreeSet::new();
    let mut bare = BTreeMap::<String, Vec<&Path>>::new();
    for (path, text) in css {
        let read = properties(text, false);
        defined.extend(read.defined);
        for name in read.bare.into_keys() {
            bare.entry(name).or_default().push(path);
        }
    }
    for text in page {
        defined.extend(properties(text, false).defined);
    }
    let allowed = |name: &str| style.properties.iter().any(|p| matches(p, name));
    let stale = style
        .properties
        .iter()
        .filter(|pattern| !bare.keys().any(|name| matches(pattern, name)))
        .cloned()
        .collect();
    let written = |name: &str| {
        let escaped = escape(name);
        code.iter()
            .any(|(_, code)| writes(code, name) || writes(code, &escaped))
    };
    let missing: Vec<(String, Vec<&Path>)> = bare
        .into_iter()
        .filter(|(name, _)| !defined.contains(name) && !allowed(name) && !written(name))
        .collect();
    if missing.is_empty() {
        return (Vec::new(), stale);
    }
    let sources: Vec<(&Path, Properties)> = sass
        .iter()
        .map(|(path, text)| {
            let sass = path
                .extension()
                .is_some_and(|ext| ext == "scss" || ext == "sass");
            (path.as_path(), properties(text, sass))
        })
        .collect();
    let out = missing
        .into_iter()
        .map(|(name, stylesheets)| {
            let mut at = Vec::new();
            for (path, read) in &sources {
                for line in read.bare.get(&name).into_iter().flatten() {
                    at.push(format!("{}:{line}", path.display()));
                }
            }
            if at.is_empty() {
                at = stylesheets
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect();
                at.dedup();
            }
            Undefined { name, at }
        })
        .collect();
    (out, stale)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(items: &[(&str, &str)]) -> Vec<(PathBuf, String)> {
        items
            .iter()
            .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
            .collect()
    }

    #[test]
    fn reads_definitions_and_bare_uses() {
        let read = properties(
            ".a--b:hover { --x: 1px; color: var(--y); margin: var( --z , 2px) var(--w,var(--v)); }\n\
             /* var(--comment) */ .c { content: \"var(--string)\"; width: VAR(--upper); }\n\
             @property --typed { syntax: '<length>'; inherits: false; }",
            false,
        );
        assert_eq!(
            read.defined.into_iter().collect::<Vec<_>>(),
            ["--typed", "--x"]
        );
        assert_eq!(
            read.bare.keys().collect::<Vec<_>>(),
            ["--upper", "--v", "--y"]
        );
        assert_eq!(read.bare.get("--upper"), Some(&vec![2]));
    }

    #[test]
    fn sass_line_comments_are_skipped() {
        let read = properties("// var(--gone)\na { b: var(--kept) }", true);
        assert_eq!(read.bare.keys().collect::<Vec<_>>(), ["--kept"]);
        for line_comments in [false, true] {
            let read = properties("a { b: url(//x) var(--kept) }", line_comments);
            assert_eq!(read.bare.keys().collect::<Vec<_>>(), ["--kept"]);
        }
        let read = properties("/*/ var(--gone) */ a { b: var(--kept) }", false);
        assert_eq!(read.bare.keys().collect::<Vec<_>>(), ["--kept"]);
    }

    #[test]
    fn names_are_read_without_their_escapes() {
        let read = properties(
            ".a\\\" { --gap-1\\.5: 1; --\\32 x: 2; a: var(--gap-1\\.5) var(--w-1\\/2, 0) var(--\\33 x) }",
            false,
        );
        assert_eq!(
            read.defined.into_iter().collect::<Vec<_>>(),
            ["--2x", "--gap-1.5"]
        );
        assert_eq!(read.bare.keys().collect::<Vec<_>>(), ["--3x", "--gap-1.5"]);

        let css = paths(&[("a.css", "a { b: var(--a\\.1) var(--b\\.1) var(--c\\.1) }")]);
        let code = paths(&[("lib.rs", "set_property(\"--a.1\", v); style=\"--b\\.1: 2\"")]);
        let (undefined, _) = super::undefined(&css, &[], &[], &code, &Style::default());
        let names: Vec<_> = undefined.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["--c.1"]);
    }

    #[test]
    fn a_query_defines_nothing() {
        let read = properties(
            "@container style(--typo: 1) { a { b: calc((1px) * 2); --own: 1 } }\n\
             @supports (--other: 1) { .\\( { --more: 2 } }",
            false,
        );
        assert_eq!(
            read.defined.into_iter().collect::<Vec<_>>(),
            ["--more", "--own"]
        );
    }

    #[test]
    fn flags_undefined_and_stale_allowances() {
        let css = paths(&[(
            "index.scss",
            ".a { --defined: 1; color: var(--defined); }\n\
             .b { color: var(--fallback, red); margin: var(--inline); }\n\
             .c { color: var(--typo); top: var(--popover-max-height); left: var(--rust-x); }",
        )]);
        let sass = paths(&[
            ("index.scss", "@use 'parts';\n"),
            (
                "_parts.scss",
                "// var(--typo)\n.c {\n  color: var(--typo);\n}\n",
            ),
        ]);
        let code = paths(&[(
            "src/lib.rs",
            "fn f() { html! { <b style=\"--inline: 2px\" /> }; el.set_property(\"--rust-x\", v); \
             \"--typos\"; }",
        )]);
        let style = Style {
            properties: vec!["--popover-*".into(), "--gone".into()],
            ..Style::default()
        };
        let (undefined, stale) = super::undefined(&css, &sass, &[], &code, &style);
        assert_eq!(
            undefined,
            [Undefined {
                name: "--typo".into(),
                at: vec!["_parts.scss:3".into()],
            }]
        );
        assert_eq!(stale, ["--gone"]);
    }

    #[test]
    fn without_a_sass_line_names_the_stylesheet() {
        let css = paths(&[("index.scss", ".c { color: var(--made); }")]);
        let sass = paths(&[("index.scss", ".c { color: var(--#{$name}); }")]);
        let (undefined, _) = super::undefined(&css, &sass, &[], &[], &Style::default());
        assert_eq!(
            undefined.first().map(|u| u.at.clone()),
            Some(vec!["index.scss".into()])
        );
    }

    #[test]
    fn the_page_defines_properties_and_uses_none() {
        let css = paths(&[(
            "index.scss",
            ".c { a: var(--root) var(--inline) var(--no); }",
        )]);
        let page = [":root { --root: 1; b: var(--other); }", "--inline: 2"];
        let (undefined, _) = super::undefined(&css, &[], &page, &[], &Style::default());
        let names: Vec<_> = undefined.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["--no"]);
    }

    #[test]
    fn odd_css_does_not_panic() {
        for css in [
            "--",
            "var(--",
            "var(",
            "\"unterminated",
            "/* open",
            "a{--é:1}var(--é)",
            "--:",
            "--\\",
            "--\\é",
            "--\\3",
            "url(",
            "\\",
        ] {
            let _ = properties(css, true);
            let _ = properties(css, false);
        }
    }
}
