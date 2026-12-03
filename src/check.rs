//! `trug check`: the app's classes against its Rust.
//!
//! The page's stylesheets are compiled as a build compiles them (no cargo, no wasm), and the
//! app's own classes (see [`crate::classes`]) are looked for in its Rust sources. A source
//! writes a class by its constant's name (`style::SIDE_BAR`) or by the class in a string
//! literal. Comments, and each item marked `#[cfg(test)]` (a test module, function or `use`),
//! are not read.
//!
//! The reading is lexical, not a parse: see [`code`] and [`class_position`] for its limits.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use cargo_metadata::{Metadata, Package, Target, TargetKind};

use crate::build::BuildRequest;
use crate::classes::{const_name, matches};
use crate::config::Style;

#[derive(Debug)]
pub enum Error {
    Build(crate::build::Error),
    Io(PathBuf, std::io::Error),
    /// `[style]` names something that is not there.
    Config(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Build(error) => error.fmt(f),
            Error::Io(path, error) => write!(f, "{}: {error}", path.display()),
            Error::Config(message) => message.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<crate::build::Error> for Error {
    fn from(error: crate::build::Error) -> Self {
        Error::Build(error)
    }
}

/// What the sources write of the app's classes, and the findings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    /// Each of the app's classes with the number of times the sources write it.
    pub uses: BTreeMap<String, usize>,
    /// The Rust files read, as shown in findings.
    pub files: Vec<PathBuf>,
    /// Classes no source writes, and no `[style] dynamic` or `foreign` pattern allows.
    pub dead: Vec<String>,
    /// Words with `[style] prefix` written as a class that no stylesheet styles, with the files
    /// writing them.
    pub unknown: BTreeMap<String, Vec<PathBuf>>,
    /// Words written as a class without the prefix their class has, with the files writing
    /// them.
    pub unprefixed: BTreeMap<String, Vec<PathBuf>>,
    /// With `[style] prefix`, the app's classes without it that are not foreign.
    pub without_prefix: Vec<String>,
    /// `[style]` patterns (the key, then the pattern) that match nothing.
    pub stale: Vec<(&'static str, String)>,
    /// The `[style] classes` file, when it is out of date with the stylesheets.
    pub stale_file: Option<PathBuf>,
    /// The `rel="scss"` stylesheets over `[style] budget`, as findings.
    pub over_budget: Vec<String>,
    /// `[style] prefix`.
    pub prefix: Option<String>,
}

impl Report {
    /// Whether there are no findings.
    pub fn is_clean(&self) -> bool {
        self.findings().is_empty()
    }

    /// One line per finding.
    pub fn findings(&self) -> Vec<String> {
        let mut out = Vec::new();
        for class in &self.dead {
            out.push(format!(
                "dead: .{class} is styled and written by no source; remove it, or allow it \
                 with [style] dynamic or foreign"
            ));
        }
        for (word, files) in &self.unknown {
            out.push(format!(
                "unknown: \"{word}\" is written as a class ({}) and no stylesheet styles it",
                paths(files)
            ));
        }
        for (word, files) in &self.unprefixed {
            out.push(format!(
                "unprefixed: \"{word}\" is written as a class without its prefix ({}); name \
                 the class, or allow the word with [style] unprefixed",
                paths(files)
            ));
        }
        let prefix = self.prefix.as_deref().unwrap_or_default();
        for class in &self.without_prefix {
            out.push(format!(
                "prefix: .{class} does not start with [style] prefix `{prefix}`; rename it, or \
                 list it in [style] foreign"
            ));
        }
        for (key, pattern) in &self.stale {
            out.push(format!(
                "stale: [style] {key} `{pattern}` matches no {}",
                if *key == "unprefixed" {
                    "prefixed class's stem"
                } else {
                    "class"
                }
            ));
        }
        if let Some(path) = &self.stale_file {
            out.push(format!(
                "stale: {} is out of date with the stylesheets; run trug build and commit it",
                path.display()
            ));
        }
        for over in &self.over_budget {
            out.push(format!("budget: {over}"));
        }
        out
    }

    /// The classes written once.
    pub fn single_use(&self) -> Vec<&str> {
        self.uses
            .iter()
            .filter(|(_, uses)| **uses == 1)
            .map(|(class, _)| class.as_str())
            .collect()
    }

    /// `class<TAB>uses` lines, sorted by class.
    pub fn inventory(&self) -> String {
        self.uses
            .iter()
            .map(|(class, uses)| format!("{class}\t{uses}\n"))
            .collect()
    }
}

fn paths(files: &[PathBuf]) -> String {
    files
        .iter()
        .map(|file| file.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Compiles the page's stylesheets as `trug build` would and checks the app's classes against
/// its Rust sources.
pub fn check(request: &BuildRequest) -> Result<Report, Error> {
    let scanned = crate::build::scan_styles(request)?;
    let style = &request.config.style;

    let mut roots: Vec<PathBuf> = Vec::new();
    if let (Some(manifest), Some(metadata)) = (&scanned.manifest, &scanned.metadata) {
        let package = package_of(metadata, manifest).ok_or_else(|| {
            Error::Config(format!(
                "{}: not a package in `cargo metadata`",
                manifest.display()
            ))
        })?;
        roots.extend(
            package
                .targets
                .iter()
                .filter(|target| is_lib(target) || target.is_kind(TargetKind::Bin))
                .filter_map(|target| target.src_path.parent())
                .map(|dir| dir.as_std_path().to_owned()),
        );
    }
    roots.extend(style.sources.iter().map(|path| request.root.join(path)));
    for name in &style.crates {
        let metadata = scanned.metadata.as_deref().ok_or_else(|| {
            Error::Config(format!(
                "[style] crates: `{name}` needs a Cargo project, and the page has none"
            ))
        })?;
        let dirs = crate_dirs(metadata, name);
        if dirs.is_empty() {
            return Err(Error::Config(format!(
                "[style] crates: `{name}` is no library in the app's dependency graph"
            )));
        }
        roots.extend(dirs);
    }
    if roots.is_empty() {
        return Err(Error::Config(
            "trug check has no Rust to read: the page has no rel=\"rust\" app; list the \
             sources in [style] sources"
                .into(),
        ));
    }

    // The generated file names every class; it writes none of them.
    let generated = match (style.classes_path(), &scanned.manifest) {
        (Some(path), Some(manifest)) => Some(manifest.parent().unwrap_or(Path::new("")).join(path)),
        _ => None,
    };
    let skip = generated.as_deref().map(canonical);
    let mut found = BTreeSet::new();
    for root in &roots {
        rust_files(root, &mut found)?;
    }
    let mut files = Vec::new();
    for file in found {
        if skip.as_ref() == Some(&file) {
            continue;
        }
        let text = std::fs::read_to_string(&file).map_err(|e| Error::Io(file.clone(), e))?;
        let shown = file
            .strip_prefix(canonical(&request.root))
            .map(Path::to_owned)
            .unwrap_or(file);
        files.push((shown, text));
    }

    let mut report = analyze(&scanned.classes, &files, style);
    if let Some(budget) = style.budget {
        report.over_budget = scanned
            .stylesheets
            .iter()
            .filter_map(|stylesheet| stylesheet.over_budget(budget))
            .collect();
    }
    if let (Some(path), Some(generated)) = (style.classes_path(), generated) {
        let naming = crate::classes::Naming {
            prefix: style.prefix.as_deref(),
            foreign: &style.foreign,
        };
        // A class it cannot name is the build's error, and `without_prefix` here.
        if let Ok(contents) =
            crate::classes::render(scanned.classes.iter().map(String::as_str), &naming)
            && !crate::classes::is_fresh(&generated, &contents)
        {
            report.stale_file = Some(path.to_owned());
        }
    }
    Ok(report)
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| crate::inputs::absolute(path))
}

fn is_lib(target: &Target) -> bool {
    target.kind.iter().any(|kind| {
        matches!(
            kind,
            TargetKind::Lib
                | TargetKind::RLib
                | TargetKind::DyLib
                | TargetKind::CDyLib
                | TargetKind::StaticLib
                | TargetKind::ProcMacro
        )
    })
}

fn package_of<'m>(metadata: &'m Metadata, manifest: &Path) -> Option<&'m Package> {
    let manifest = canonical(manifest);
    metadata
        .packages
        .iter()
        .find(|p| canonical(p.manifest_path.as_std_path()) == manifest)
}

/// The directory of each library root of every package named `name` (`-` and `_` alike).
fn crate_dirs(metadata: &Metadata, name: &str) -> Vec<PathBuf> {
    let name = name.replace('-', "_");
    let mut dirs = Vec::new();
    for package in &metadata.packages {
        if package.name.replace('-', "_") != name {
            continue;
        }
        for target in package.targets.iter().filter(|target| is_lib(target)) {
            if let Some(dir) = target.src_path.parent() {
                let dir = dir.as_std_path().to_owned();
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
    }
    dirs
}

/// Adds the `.rs` files at or under `path`, canonical. A missing path is an error.
fn rust_files(path: &Path, files: &mut BTreeSet<PathBuf>) -> Result<(), Error> {
    let meta = std::fs::metadata(path).map_err(|e| Error::Io(path.to_owned(), e))?;
    if meta.is_file() {
        files.insert(canonical(path));
        return Ok(());
    }
    let mut stack = vec![path.to_owned()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| Error::Io(dir.clone(), e))?;
        for entry in entries {
            let entry = entry.map_err(|e| Error::Io(dir.clone(), e))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| Error::Io(path.clone(), e))?;
            if kind.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") && path.is_file() {
                files.insert(canonical(&path));
            }
        }
    }
    Ok(())
}

/// Checks `classes`, the app's, against `files` (path as shown, and contents) under `style`.
/// Everything but the stale classes file.
pub(crate) fn analyze(
    classes: &BTreeSet<String>,
    files: &[(PathBuf, String)],
    style: &Style,
) -> Report {
    let prefix = style.prefix.as_deref().filter(|p| !p.is_empty());
    let any = |patterns: &[String], text: &str| patterns.iter().any(|p| matches(p, text));
    let allowed = |class: &str| any(&style.dynamic, class) || any(&style.foreign, class);
    let stem_of = |class: &'_ str| -> Option<String> {
        let prefix = prefix?;
        class
            .strip_prefix(prefix)
            .filter(|rest| !rest.is_empty())
            .map(str::to_owned)
    };
    let stems: BTreeSet<String> = classes.iter().filter_map(|c| stem_of(c)).collect();
    // The stems a bare word must not be: unless allowed, or a class in its own right.
    let guarded: BTreeSet<&str> = stems
        .iter()
        .map(String::as_str)
        .filter(|stem| {
            !any(&style.unprefixed, stem)
                && prefix.is_none_or(|p| !any(&style.dynamic, &format!("{p}{stem}")))
                && !classes.contains(*stem)
        })
        .collect();

    let codes: Vec<(&Path, String)> = files
        .iter()
        .map(|(path, text)| (path.as_path(), code(text)))
        .collect();
    let mut known = Helpers::new();
    for (_, code) in &codes {
        helpers(code, &mut known);
    }
    let mut unprefixed = BTreeMap::<String, BTreeSet<PathBuf>>::new();
    let mut unknown = BTreeMap::<String, BTreeSet<PathBuf>>::new();
    let mut idents = BTreeMap::new();
    let mut words = BTreeMap::new();
    for (path, code) in &codes {
        for word in bare_words(code, &known) {
            if guarded.contains(word) {
                unprefixed
                    .entry(word.to_owned())
                    .or_default()
                    .insert(path.to_path_buf());
            }
            if let Some(p) = prefix
                && word.len() > p.len()
                && word.starts_with(p)
                && !word.ends_with('-')
                && !classes.contains(word)
            {
                unknown
                    .entry(word.to_owned())
                    .or_default()
                    .insert(path.to_path_buf());
            }
        }
        count_into(&mut idents, &identifiers(code));
        count_into(&mut words, &literals(code));
    }

    let mut uses = BTreeMap::new();
    for class in classes {
        let stem = stem_of(class).unwrap_or_else(|| class.clone());
        let named = const_name(&stem)
            .ok()
            .and_then(|name| idents.get(name.as_str()).copied())
            .unwrap_or(0usize);
        let written = words.get(class.as_str()).copied().unwrap_or(0usize);
        uses.insert(class.clone(), named.saturating_add(written));
    }
    let dead = uses
        .iter()
        .filter(|(class, count)| **count == 0 && !allowed(class))
        .map(|(class, _)| class.clone())
        .collect();
    let without_prefix = match prefix {
        Some(_) => classes
            .iter()
            .filter(|class| stem_of(class).is_none() && !any(&style.foreign, class))
            .cloned()
            .collect(),
        None => Vec::new(),
    };
    let mut stale = Vec::new();
    for (key, patterns) in [("dynamic", &style.dynamic), ("foreign", &style.foreign)] {
        for pattern in patterns {
            if !classes.iter().any(|class| matches(pattern, class)) {
                stale.push((key, pattern.clone()));
            }
        }
    }
    for pattern in &style.unprefixed {
        if !stems.iter().any(|stem| matches(pattern, stem)) {
            stale.push(("unprefixed", pattern.clone()));
        }
    }
    let collect = |map: BTreeMap<String, BTreeSet<PathBuf>>| {
        map.into_iter()
            .map(|(word, files)| (word, files.into_iter().collect()))
            .collect()
    };
    Report {
        uses,
        files: files.iter().map(|(path, _)| path.clone()).collect(),
        dead,
        unknown: collect(unknown),
        unprefixed: collect(unprefixed),
        without_prefix,
        stale,
        stale_file: None,
        over_budget: Vec::new(),
        prefix: prefix.map(str::to_owned),
    }
}

/// Literal markers in [`code`]'s output.
const OPEN: char = '\u{1}';
const CLOSE: char = '\u{2}';

fn count_into<'a>(counts: &mut BTreeMap<&'a str, usize>, words: &[&'a str]) {
    for word in words {
        let count = counts.entry(word).or_insert(0);
        *count = count.saturating_add(1);
    }
}

/// The identifiers [`code`] names outside its string literals.
fn identifiers(code: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut start = None;
    for (i, c) in code.char_indices() {
        let ident = !inside && (c.is_alphanumeric() || c == '_');
        match (ident, start) {
            (true, None) => start = Some(i),
            (false, Some(at)) => {
                out.extend(code.get(at..i));
                start = None;
            }
            _ => {}
        }
        match c {
            OPEN => inside = true,
            CLOSE => inside = false,
            _ => {}
        }
    }
    if let Some(at) = start {
        out.extend(code.get(at..));
    }
    out
}

/// The words inside [`code`]'s string literals, `{x}` and other punctuation but `-` and `_`
/// splitting them.
fn literals(code: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut start = None;
    for (i, c) in code.char_indices() {
        let word = inside && (c.is_alphanumeric() || c == '-' || c == '_');
        match (word, start) {
            (true, None) => start = Some(i),
            (false, Some(at)) => {
                out.extend(code.get(at..i));
                start = None;
            }
            _ => {}
        }
        match c {
            OPEN => inside = true,
            CLOSE => inside = false,
            _ => {}
        }
    }
    out
}

/// The source without comments and without its test code, string literals kept as
/// `\u{1}contents\u{2}`.
fn code(source: &str) -> String {
    without_tests(&strip(source))
}

/// `code` without each `#[cfg(test)]` and the item it marks: up to the item's `;`, or through
/// its first `{ ... }` block. Its lines stay, empty.
fn without_tests(code: &str) -> String {
    const MARK: &str = "#[cfg(test)]";
    let mut out = String::new();
    let mut rest = code;
    while let Some(at) = find_outside_literals(rest, MARK) {
        out.push_str(rest.get(..at).unwrap_or_default());
        let item = rest
            .get(at.saturating_add(MARK.len())..)
            .unwrap_or_default();
        let mut depth = 0usize;
        let mut inside = false;
        let mut end = item.len();
        for (i, c) in item.char_indices() {
            match c {
                OPEN => inside = true,
                CLOSE => inside = false,
                _ if inside => {}
                ';' if depth == 0 => {
                    end = i.saturating_add(1);
                    break;
                }
                '{' => depth = depth.saturating_add(1),
                '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        end = i.saturating_add(1);
                        break;
                    }
                }
                _ => {}
            }
        }
        out.extend(
            item.get(..end)
                .unwrap_or_default()
                .chars()
                .filter(|&c| c == '\n'),
        );
        rest = item.get(end..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

fn find_outside_literals(code: &str, needle: &str) -> Option<usize> {
    let mut inside = false;
    for (i, c) in code.char_indices() {
        match c {
            OPEN => inside = true,
            CLOSE => inside = false,
            _ if !inside && code.get(i..).is_some_and(|rest| rest.starts_with(needle)) => {
                return Some(i);
            }
            _ => {}
        }
    }
    None
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The source without comments, string literals (raw and byte ones too) kept as
/// `\u{1}contents\u{2}`, and character literals dropped. An escape in a string is kept as the
/// character for `\"`, `\'` and `\\`, else as a space.
fn strip(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let at = |i: usize| chars.get(i).copied();
    let mut out = String::with_capacity(source.len());
    let mut i = 0usize;
    // The last character outside a literal, to tell `r"..."` from `bar"`.
    let mut prev = ' ';
    while let Some(c) = at(i) {
        let next = at(i.saturating_add(1));
        match c {
            '/' if next == Some('/') => {
                i = i.saturating_add(2);
                while let Some(c) = at(i) {
                    i = i.saturating_add(1);
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
                prev = '\n';
                continue;
            }
            '/' if next == Some('*') => {
                // Rust's block comments nest.
                i = i.saturating_add(2);
                let mut depth = 1usize;
                while let Some(c) = at(i) {
                    let next = at(i.saturating_add(1));
                    if c == '/' && next == Some('*') {
                        depth = depth.saturating_add(1);
                        i = i.saturating_add(2);
                    } else if c == '*' && next == Some('/') {
                        depth = depth.saturating_sub(1);
                        i = i.saturating_add(2);
                        if depth == 0 {
                            break;
                        }
                    } else {
                        if c == '\n' {
                            out.push('\n');
                        }
                        i = i.saturating_add(1);
                    }
                }
                out.push(' ');
                prev = ' ';
                continue;
            }
            '"' => {
                i = string(&chars, i.saturating_add(1), &mut out);
                prev = '"';
                continue;
            }
            'b' if next == Some('"') && !is_ident(prev) => {
                i = string(&chars, i.saturating_add(2), &mut out);
                prev = '"';
                continue;
            }
            'r' | 'b' if !is_ident(prev) => {
                let r = if c == 'b' { i.saturating_add(1) } else { i };
                if at(r) == Some('r') {
                    let mut hashes = 0usize;
                    while at(r.saturating_add(1).saturating_add(hashes)) == Some('#') {
                        hashes = hashes.saturating_add(1);
                    }
                    let quote = r.saturating_add(1).saturating_add(hashes);
                    if at(quote) == Some('"') {
                        i = raw_string(&chars, quote.saturating_add(1), hashes, &mut out);
                        prev = '"';
                        continue;
                    }
                }
            }
            '\'' => {
                // A character literal (`'x'`, `'\n'`, `'\u{1F600}'`), else a lifetime.
                let end = if next == Some('\\') {
                    (i.saturating_add(3)..i.saturating_add(12)).find(|&j| at(j) == Some('\''))
                } else if at(i.saturating_add(2)) == Some('\'') {
                    Some(i.saturating_add(2))
                } else {
                    None
                };
                if let Some(end) = end {
                    out.push(' ');
                    prev = ' ';
                    i = end.saturating_add(1);
                    continue;
                }
            }
            _ => {}
        }
        out.push(c);
        prev = c;
        i = i.saturating_add(1);
    }
    out
}

/// Copies the string whose contents start at `i` into `out` as a literal; returns the index
/// after its closing quote.
fn string(chars: &[char], mut i: usize, out: &mut String) -> usize {
    out.push(OPEN);
    let mut escaped = false;
    while let Some(&c) = chars.get(i) {
        i = i.saturating_add(1);
        match c {
            _ if escaped => {
                escaped = false;
                out.push(if matches!(c, '"' | '\'' | '\\') {
                    c
                } else {
                    ' '
                });
            }
            '\\' => escaped = true,
            '"' => break,
            _ => out.push(c),
        }
    }
    out.push(CLOSE);
    i
}

/// Copies the raw string whose contents start at `i`, closed by `"` and `hashes` `#`s, into
/// `out` as a literal; returns the index after it.
fn raw_string(chars: &[char], mut i: usize, hashes: usize, out: &mut String) -> usize {
    out.push(OPEN);
    while let Some(&c) = chars.get(i) {
        i = i.saturating_add(1);
        if c == '"' {
            let closes = (0..hashes).all(|n| chars.get(i.saturating_add(n)) == Some(&'#'));
            if closes {
                i = i.saturating_add(hashes);
                break;
            }
        }
        out.push(c);
    }
    out.push(CLOSE);
    i
}

/// The words of [`code`]'s class-like literals in a [class position](class_position):
/// lowercase words and `{}` placeholders only, not an attribute's value (`type="button"`), a
/// match pattern or a comparison. A literal with a word holding a placeholder is left out.
fn bare_words<'a>(code: &'a str, helpers: &Helpers) -> Vec<&'a str> {
    let mut words = Vec::new();
    let mut offset = 0usize;
    while let Some(start) = code.get(offset..).and_then(|rest| rest.find(OPEN)) {
        let open = offset.saturating_add(start);
        let before = code.get(..open).unwrap_or_default();
        let body = open.saturating_add(OPEN.len_utf8());
        let Some(end) = code.get(body..).and_then(|rest| rest.find(CLOSE)) else {
            break;
        };
        let literal = code.get(body..body.saturating_add(end)).unwrap_or_default();
        offset = body.saturating_add(end).saturating_add(CLOSE.len_utf8());
        let after = code.get(offset..).unwrap_or_default();
        if !class_position(before, after, helpers) {
            continue;
        }
        let parts: Vec<&str> = literal.split(' ').collect();
        let class_like = |part: &&str| {
            part.starts_with(|c: char| c.is_ascii_lowercase())
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        };
        let placeholder = |part: &&str| part.starts_with('{') && part.ends_with('}');
        if parts
            .iter()
            .all(|part| class_like(part) || placeholder(part))
        {
            words.extend(parts.into_iter().filter(class_like));
        }
    }
    words
}

/// For each `fn` in the sources (a method's name led by `.`), which of its parameters past
/// `self` are named for a class.
type Helpers = BTreeMap<String, Vec<bool>>;

fn helpers(code: &str, helpers: &mut Helpers) {
    let mut rest = code;
    while let Some(at) = rest.find("fn ") {
        let before_ok = rest
            .get(..at)
            .and_then(|head| head.chars().next_back())
            .is_none_or(|c| !is_ident(c));
        rest = rest.get(at.saturating_add(3)..).unwrap_or_default();
        let name_end = rest.find(|c: char| !is_ident(c)).unwrap_or(rest.len());
        let name = rest.get(..name_end).unwrap_or_default();
        let Some(open) = rest.find('(') else {
            break;
        };
        let between = rest.get(name_end..open).unwrap_or_default();
        if !before_ok || name.is_empty() || between.contains([';', '{']) {
            continue;
        }
        let mut depth = 0usize;
        let mut params = Vec::new();
        let mut start = open.saturating_add(1);
        for (i, c) in rest.get(open..).unwrap_or_default().char_indices() {
            let i = open.saturating_add(i);
            match c {
                '(' | '[' | '<' => depth = depth.saturating_add(1),
                '>' if rest.get(..i).is_some_and(|head| head.ends_with('-')) => {}
                ')' | ']' | '>' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        params.extend(rest.get(start..i));
                        break;
                    }
                }
                ',' if depth == 1 => {
                    params.extend(rest.get(start..i));
                    start = i.saturating_add(1);
                }
                _ => {}
            }
        }
        let is_self = |param: &str| {
            param
                .split(':')
                .next()
                .unwrap_or("")
                .split(|c: char| !is_ident(c))
                .any(|word| word == "self")
        };
        let method = params.first().is_some_and(|param| is_self(param));
        let flags: Vec<bool> = params
            .iter()
            .map(|param| param.trim())
            .filter(|param| !param.is_empty() && !is_self(param))
            .map(|param| names_class(param.split(':').next().unwrap_or("")))
            .collect();
        let key = if method {
            format!(".{name}")
        } else {
            name.to_owned()
        };
        let known = helpers.entry(key).or_default();
        known.resize(known.len().max(flags.len()), false);
        for (known, flag) in known.iter_mut().zip(flags) {
            *known |= flag;
        }
    }
}

/// The identifier (or kebab word) `head` ends with, past any trailing space and `!`.
fn ident_before(head: &str) -> &str {
    let head = head.trim_end().trim_end_matches('!');
    let at = head
        .char_indices()
        .rev()
        .find(|(_, c)| !(is_ident(*c) || *c == '-'))
        .map_or(0, |(at, c)| at.saturating_add(c.len_utf8()));
    head.get(at..).unwrap_or_default()
}

fn names_class(name: &str) -> bool {
    name.to_ascii_lowercase().contains("class")
}

/// Whether the literal ending `before` sits in a class. Walking out of the groups around it,
/// through `Some(..)`, tuples, slices and the arms of a `match` or `if`, it reaches an
/// attribute, field, binding or macro named for a class, or a parameter of a source's own
/// `fn` named for one. A tuple's element counts only when bound by a tuple pattern naming it.
fn class_position(before: &str, after: &str, helpers: &Helpers) -> bool {
    let after = after.trim_start();
    if after.starts_with("=>") || after.starts_with("==") || after.starts_with("!=") {
        return false;
    }
    let mut depth = 0usize;
    let mut commas = 0usize;
    let mut element = None;
    let mut inside = false;
    // Every character matched on is ASCII (or a marker), so `i` and `i + 1` are boundaries.
    for (i, c) in before.char_indices().rev() {
        let head = before.get(..i).unwrap_or_default();
        match c {
            CLOSE => inside = true,
            OPEN => inside = false,
            _ if inside => {}
            ')' | ']' | '}' => depth = depth.saturating_add(1),
            '(' | '[' | '{' if depth > 0 => depth = depth.saturating_sub(1),
            ',' if depth == 0 => commas = commas.saturating_add(1),
            '(' | '[' => {
                let head = head.trim_end();
                let name = ident_before(head);
                if c == '(' && name.is_empty() && element.is_none() {
                    element = Some(commas);
                }
                let params = (c == '(' && !name.is_empty() && !head.ends_with('!'))
                    .then(|| {
                        let callee = name.rsplit("::").next().unwrap_or(name);
                        let method = head
                            .get(..head.len().saturating_sub(name.len()))
                            .unwrap_or_default()
                            .trim_end()
                            .ends_with('.');
                        helpers.get(&if method {
                            format!(".{callee}")
                        } else {
                            callee.to_owned()
                        })
                    })
                    .flatten();
                match params {
                    Some(params) => return params.get(commas).copied().unwrap_or(false),
                    None if names_class(name) => return true,
                    None => {}
                }
                commas = 0;
            }
            '{' => {
                let head = head.trim_end();
                let statement = statement_of(head);
                let branch = statement.trim() == "else"
                    || statement
                        .split(|c: char| !is_ident(c))
                        .any(|word| word == "match" || word == "if");
                if !branch && (!head.ends_with('=') || head.ends_with("==")) {
                    return false;
                }
                commas = 0;
            }
            ';' if depth == 0 => return false,
            '=' | ':' if depth == 0 => {
                let next = before.get(i.saturating_add(1)..).unwrap_or_default();
                if c == ':' && (head.ends_with(':') || next.starts_with(':')) {
                    continue;
                }
                if c == '=' && next.starts_with('>') {
                    continue;
                }
                if c == '=' && (head.ends_with(['=', '!', '<', '>']) || next.starts_with('=')) {
                    return false;
                }
                if c == ':' && commas > 0 {
                    return false;
                }
                if names_class(ident_before(head)) {
                    return true;
                }
                if c == ':' {
                    return false;
                }
                let statement = statement_of(head);
                let pattern = statement.split(':').next().unwrap_or(statement).trim();
                let Some(pattern) = ["let", "const", "static"].iter().find_map(|word| {
                    let rest = pattern
                        .trim_start_matches("pub(crate)")
                        .trim_start_matches("pub")
                        .trim_start();
                    rest.strip_prefix(word)
                        .filter(|rest| rest.starts_with([' ', '(']))
                }) else {
                    return false;
                };
                let pattern = pattern.trim_start();
                let pattern = pattern.strip_prefix("mut ").unwrap_or(pattern);
                return match (pattern.strip_prefix('('), element) {
                    (Some(tuple), Some(at)) => tuple
                        .trim_end_matches(')')
                        .split(',')
                        .nth(at)
                        .is_some_and(names_class),
                    (None, Some(_)) => false,
                    _ => names_class(pattern),
                };
            }
            _ => {}
        }
    }
    false
}

/// The statement `head` ends in: after its last `;`, `{` or `}`.
fn statement_of(head: &str) -> &str {
    match head.rfind([';', '{', '}']) {
        Some(at) => head.get(at.saturating_add(1)..).unwrap_or_default(),
        None => head,
    }
}

#[cfg(test)]
mod tests;
