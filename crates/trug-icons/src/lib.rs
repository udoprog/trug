//! [<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
//! [<img alt="crates.io" src="https://img.shields.io/crates/v/trug-icons.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug-icons)
//! [<img alt="site" src="https://img.shields.io/badge/site-trug--icons-e78ac3?style=for-the-badge" height="20">](https://udoprog.github.io/trug/)
//! [<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug--icons-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug-icons)
//!
//! Name your SVG icons in Rust and ship them as hashed files.
//!
//! `trug-icons` is a [trug](https://crates.io/crates/trug) build module that
//! bundles a project's SVG icons into `dist` under content-hashed names and
//! adds a typed `Icon` enum to the app's generated style module
//! (`src/style.rs`), so an icon is named in Rust and fetched by the browser.
//! It ships a prebuilt wasm, so an app needs no `wasm32-unknown-unknown`
//! target to use it. The trug manual's
//! [Icons](https://udoprog.github.io/trug/#/manual/icons) chapter is the
//! guide.
//!
//! ```toml
//! [[module]]
//! package = "trug-icons"
//! version = "0.2"
//! read = ["icons/*.svg", "pkg:sockel-style/icons/*.svg"]
//!
//! [module.config]
//! dir = "icons"           # the project's icon folder; "icons" by default
//! out = "icons"           # where they go in dist, below the entry's `dir`
//! dynamic = ["flag-*"]    # icons the app looks up by name at runtime
//! sets = { sockel-style = ["x-mark", "chevron-*"] }  # icons taken from other crates
//! ```
//!
//! A crate ships a set by naming its icon folder in its `Cargo.toml`, and
//! more sets, such as brand logos kept apart from its icons, by name:
//!
//! ```toml
//! [package.metadata.trug]
//! icons = "icons"
//!
//! [package.metadata.trug.icon-sets]
//! github = "brands/github"
//! ```
//!
//! The app keys `sets` by the crate's name for its `icons` set, and by
//! `"<crate>:<set>"` for a named one, such as
//! `sets = { sockel-style = ["x-mark"], "sockel-style:github" = ["github-*"] }`. A set is
//! read through a `pkg:<crate>/<folder>/*.svg` read grant on the crate as the
//! app's dependency graph has it, only the `.svg` files directly in its folder,
//! and only the stems its filter matches are bundled. A crate the graph lacks
//! (an optional dependency turned off) drops its set with an info line, while
//! a set the crate does not ship fails the build listing those it does, and a
//! set whose folder does not exist fails naming it; a filter or `dynamic`
//! pattern that matches nothing is a warning.
//!
//! Each `<name>.svg` in `dir` becomes `<out>/<name>-<hash>.svg` in `dist` and
//! one variant of
//!
//! ```text
//! pub(crate) enum Icon { XMark, .. }
//!
//! impl Icon {
//!     /// The icon's URL, relative to the app's public URL.
//!     pub(crate) const fn url(self) -> &'static str;
//!     /// Only when `dynamic` is set: the icons it matches, by file stem.
//!     pub(crate) fn from_name(name: &str) -> Option<Self>;
//! }
//! ```
//!
//! Every icon in `dir` is bundled; the enum is `pub(crate)` so rustc warns of
//! the variants the app never constructs. The app renders an icon as an
//! element whose `--icon` custom property is `url(<url>)`, styled by a rule it
//! owns, such as:
//!
//! ```scss
//! .icon {
//!     display: inline-block;
//!     height: 1em;
//!     aspect-ratio: 1;
//!     mask: var(--icon) center / contain no-repeat;
//!     background-color: currentColor;
//! }
//! ```
//!
//! The URL is relative, so the public URL never ends up in the committed
//! `style.rs`. Browsers resolve a relative `url()` held in a custom property
//! against the stylesheet whose `var(--icon)` uses it (Chrome 155 and Firefox
//! 161, measured on a nested route under a public URL prefix, with and without
//! `<base>`), so the rule belongs in a stylesheet trug compiles into the root
//! of `dist`. An app that sets `mask-image: url(..)` inline instead resolves
//! against the document and needs `<base data-trug-public-url href="/">`.
//!
//! Variant names are the file stem in UpperCamelCase, split at `-` and `_`:
//! `x-mark.svg` is `XMark`. A stem that gives no Rust identifier, or two files
//! giving the same variant (within the project's folder, or between it and a
//! set), fail the build naming the files.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use sha2::{Digest, Sha256};

mod module;

/// One SVG file found for the enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Svg {
    /// The set it came from: `None` for the project's own folder, else its
    /// key under `sets`: the crate's name for its default set, or
    /// `<crate>:<set>` for a named one.
    pub set: Option<String>,
    /// The file's name without `.svg`.
    pub stem: String,
    /// The path it was read from, as errors and doc comments name it.
    pub path: String,
    pub bytes: Vec<u8>,
}

/// What a run produces: the files for `dist` and the style section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// Paths relative to the module's `dir` in `dist`, with their bytes.
    pub files: Vec<(String, Vec<u8>)>,
    /// The Rust items for the app's generated style module.
    pub section: String,
}

/// How the enum is laid out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options<'a> {
    /// The `[[module]]` entry's `dir` in `dist`, as trug passes it: `.` for
    /// the root.
    pub dir: &'a str,
    /// Where the files go below `dir`; `icons` by default.
    pub out: &'a str,
    /// Patterns (`*` matches any run of characters) of the stems that get a
    /// `from_name` arm.
    pub dynamic: &'a [String],
}

/// A key of `sets`, `<crate>` or `<crate>:<set>`, split into the crate's name
/// as trug keys packages (`_` written `-`) and the named set, `None` for the
/// crate's default `icons` set.
pub fn set_key(key: &str) -> Result<(String, Option<&str>), String> {
    let (krate, set) = match key.split_once(':') {
        Some((krate, set)) => (krate, Some(set)),
        None => (key, None),
    };
    if krate.is_empty() || set.is_some_and(str::is_empty) {
        return Err(format!(
            "set {key}: name a crate's default set as \"<crate>\" or a named one as \"<crate>:<set>\""
        ));
    }
    Ok((krate.replace('_', "-"), set))
}

/// The folder, relative to the crate's root (`""` for the root itself), of the
/// set `key` names, from the crate's `[package.metadata.trug]` `icons` and
/// `icon-sets`. `krate` and `set` are what [`set_key`] gives for `key`.
pub fn set_folder(
    key: &str,
    krate: &str,
    set: Option<&str>,
    icons: Option<&str>,
    icon_sets: &BTreeMap<String, String>,
) -> Result<String, String> {
    let shipped = || {
        let mut sets: Vec<String> = icons.map(|_| krate.to_owned()).into_iter().collect();
        sets.extend(icon_sets.keys().map(|name| format!("{krate}:{name}")));
        if sets.is_empty() {
            "it ships none".to_owned()
        } else {
            format!("it ships {}", sets.join(", "))
        }
    };
    let folder = match set {
        None => icons.ok_or_else(|| {
            format!(
                "set {key}: the crate's [package.metadata.trug] has no `icons` folder; {}",
                shipped()
            )
        })?,
        Some(name) => icon_sets.get(name).map(String::as_str).ok_or_else(|| {
            format!(
                "set {key}: the crate's [package.metadata.trug.icon-sets] has no set {name:?}; {}",
                shipped()
            )
        })?,
    };
    Ok(folder_path(folder))
}

/// A folder as trug's context takes it: without `.` or empty segments, so `""` for `.`.
fn folder_path(folder: &str) -> String {
    let parts: Vec<&str> = folder
        .split('/')
        .filter(|part| !matches!(*part, "" | "."))
        .collect();
    parts.join("/")
}

/// The path of `name` in `folder`, which may be `""`.
fn in_folder(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

/// `stem` in UpperCamelCase, split at `-` and `_`: `x-mark` is `XMark`.
pub fn variant_name(stem: &str) -> Result<String, String> {
    let bad = || {
        "has no Rust variant name: use ASCII letters, digits, `-` and `_`, \
             starting with a letter"
            .to_owned()
    };
    let mut name = String::with_capacity(stem.len());
    for part in stem.split(['-', '_']) {
        let mut chars = part.chars();
        let Some(first) = chars.next() else {
            continue;
        };
        if !part.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(bad());
        }
        name.push(first.to_ascii_uppercase());
        name.extend(chars);
    }
    match name.chars().next() {
        Some(first) if first.is_ascii_alphabetic() && name != "Self" => Ok(name),
        _ => Err(bad()),
    }
}

/// `stem-<the first 16 hex digits of the sha256 of contents>.svg`, as trug
/// names its own hashed assets.
pub fn hashed_name(stem: &str, contents: &[u8]) -> String {
    let digest = Sha256::digest(contents);
    let mut hex = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        let _ = write!(hex, "{byte:02x}");
    }
    format!("{stem}-{hex}.svg")
}

/// Whether `pattern`, where `*` matches any run of characters, matches all of
/// `text`.
pub fn matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(first) = parts.next() else {
        return pattern == text;
    };
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => {
                rest = rest
                    .get(at.saturating_add(part.len())..)
                    .unwrap_or_default()
            }
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// The patterns of `patterns` that match none of `stems`, so a typo is not
/// silently an empty match.
pub fn unmatched<'a>(patterns: &'a [String], stems: &[&str]) -> Vec<&'a str> {
    patterns
        .iter()
        .filter(|pattern| !stems.iter().any(|stem| matches(pattern, stem)))
        .map(String::as_str)
        .collect()
}

/// The files and the style section for `svgs`.
pub fn plan(svgs: Vec<Svg>, options: &Options<'_>) -> Result<Planned, String> {
    let out = folder_path(options.out);
    let mut variants: BTreeMap<String, (Svg, String)> = BTreeMap::new();
    for svg in svgs {
        let name = variant_name(&svg.stem).map_err(|e| format!("{}: {e}", svg.path))?;
        if let Some((other, _)) = variants.get(&name) {
            return Err(format!(
                "{} and {} both give the variant Icon::{name}; rename one{}",
                other.path,
                svg.path,
                if other.set.is_some() || svg.set.is_some() {
                    " or leave it out of the set's filter"
                } else {
                    ""
                }
            ));
        }
        let file = in_folder(&out, &hashed_name(&svg.stem, &svg.bytes));
        variants.insert(name, (svg, file));
    }

    let prefix = match options.dir.trim_matches('/') {
        "" | "." => String::new(),
        dir => format!("{dir}/"),
    };

    let mut section = String::new();
    section.push_str(
        "/// The project's icons, each a file in `dist`: render one as an element whose\n\
         /// `--icon` custom property is `url(<url>)`.\n",
    );
    section.push_str("#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]\n");
    // Without icons, the empty enum and match are `{}`, as rustfmt writes them.
    section.push_str("pub(crate) enum Icon {");
    if !variants.is_empty() {
        section.push('\n');
    }
    for (name, (svg, _)) in &variants {
        let _ = writeln!(section, "    /// `{}`", svg.path);
        let _ = writeln!(section, "    {name},");
    }
    section.push_str("}\n\nimpl Icon {\n");
    section.push_str("    /// The icon's URL, relative to the app's public URL.\n");
    section.push_str("    pub(crate) const fn url(self) -> &'static str {\n");
    section.push_str("        match self {");
    if !variants.is_empty() {
        section.push('\n');
    }
    for (name, (_, file)) in &variants {
        arm(
            &mut section,
            &format!("Self::{name}"),
            &format!("{:?}", format!("{prefix}{file}")),
            None,
        );
    }
    section.push_str(if variants.is_empty() {
        "}\n    }\n"
    } else {
        "        }\n    }\n"
    });

    let dynamic: Vec<_> = variants
        .iter()
        .filter(|(_, (svg, _))| options.dynamic.iter().any(|p| matches(p, &svg.stem)))
        .collect();
    if !options.dynamic.is_empty() {
        section.push_str(
            "\n    /// The icon whose file stem is `name`, among those listed in `dynamic`.\n",
        );
        section.push_str("    pub(crate) fn from_name(name: &str) -> Option<Self> {\n");
        section.push_str("        match name {\n");
        for (name, (svg, _)) in &dynamic {
            arm(
                &mut section,
                &format!("{:?}", svg.stem),
                &format!("Some(Self::{name})"),
                Some(("Some(", &format!("Self::{name}"))),
            );
        }
        section.push_str("            _ => None,\n        }\n    }\n");
    }
    section.push_str("}\n");

    let files = variants
        .into_values()
        .map(|(svg, file)| (file, svg.bytes))
        .collect();
    Ok(Planned { files, section })
}

/// The widest line rustfmt's default config lays out.
const MAX_WIDTH: usize = 100;

/// Appends the match arm `pattern => body,`, indented 12 columns, as rustfmt (default config)
/// lays it out, so the generated module is stable under `cargo fmt`: on one line when it fits
/// in [`MAX_WIDTH`], else with the body in a block on the next line. `call`, a body of the form
/// `<callee>(<argument>)`, instead keeps the call on the arm's line with its argument on the
/// next when even the block's line would not fit, as rustfmt does. Arms rustfmt cannot fit at
/// all make it leave the whole match as written.
fn arm(section: &mut String, pattern: &str, body: &str, call: Option<(&str, &str)>) {
    const INDENT: &str = "            ";
    const INNER: &str = "                ";
    let width = |parts: &[&str]| parts.iter().map(|part| part.chars().count()).sum::<usize>();
    if width(&[INDENT, pattern, " => ", body, ","]) <= MAX_WIDTH {
        let _ = writeln!(section, "{INDENT}{pattern} => {body},");
    } else if let Some((callee, argument)) = call
        && width(&[INNER, body]) > MAX_WIDTH
    {
        let _ = writeln!(
            section,
            "{INDENT}{pattern} => {callee}\n{INNER}{argument},\n{INDENT}),"
        );
    } else {
        let _ = writeln!(
            section,
            "{INDENT}{pattern} => {{\n{INNER}{body}\n{INDENT}}}"
        );
    }
}

#[cfg(test)]
mod tests;
