//! Rust sources read lexically, no further than `[style] prune` and `trug check` need: what a
//! file names and writes, its items, and the files its `mod name;` items lead to.
//!
//! A `code` here is what [`code`] gives, or what [`strip`] does, with the test code left in.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use terrarium_core::Filesystem;

use crate::class_module::ClassModule;
use crate::inputs::Inputs;

/// A Rust source which has been read.
#[derive(Debug, Default)]
pub(crate) struct Source {
    /// Its [`code`].
    pub code: String,
    /// The identifiers it names outside its literals, with the times it does.
    pub idents: BTreeMap<String, usize>,
    /// The words it writes in its literals (see [`words`]), with the times it does.
    pub words: BTreeMap<String, usize>,
    /// See [`Source::names`].
    paths: OnceLock<BTreeSet<String>>,
    /// The files each of its `mod name;` items may name, and those of the ones not for tests.
    modules: Vec<Vec<PathBuf>>,
    live: Vec<Vec<PathBuf>>,
}

impl Source {
    /// Reads `text`, the contents of `file`.
    pub fn new(file: &Path, text: &str) -> Self {
        let stripped = strip(text);
        let code = without_tests(&stripped);
        Self {
            modules: modules(file, &stripped),
            live: modules(file, &code),
            idents: identifiers(&code),
            words: words(&code),
            paths: OnceLock::new(),
            code,
        }
    }

    /// One writing `classes`, and nothing else.
    pub fn writing(classes: &[String]) -> Self {
        let code = format!("{OPEN}{}{CLOSE}", classes.join(" "));
        Self {
            words: words(&code),
            code,
            ..Self::default()
        }
    }

    /// Whether it names the item at `path`, `crate::module::NAME`, whole or from a longer path,
    /// through its `use` items too.
    pub fn names(&self, path: &str) -> bool {
        let name = path.rsplit("::").next().unwrap_or(path);
        if !self.idents.contains_key(name) {
            return false;
        }
        let paths = self.paths.get_or_init(|| {
            let paths = rust_paths(&self.code).into_iter();
            paths.map(|path| path.join("::")).collect()
        });
        paths.iter().any(|named| {
            named
                .strip_suffix(path)
                .is_some_and(|before| before.is_empty() || before.ends_with("::"))
        })
    }
}

/// A file or directory which could not be read.
#[derive(Debug)]
pub(crate) struct ReadError(pub PathBuf, pub std::io::Error);

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.0.display(), self.1)
    }
}

/// The Rust sources read so far, each once.
#[derive(Debug, Default)]
pub(crate) struct Sources {
    read: BTreeMap<PathBuf, Arc<Source>>,
    /// The files read and the directories listed.
    pub inputs: Inputs,
}

impl Sources {
    /// The source at `path`, a canonical one.
    pub fn file(&mut self, fs: &Filesystem, path: &Path) -> Result<Arc<Source>, ReadError> {
        if let Some(source) = self.read.get(path) {
            return Ok(source.clone());
        }
        self.inputs.files.insert(path.to_owned());
        let text = fs
            .read_to_string(path)
            .map_err(|e| ReadError(path.to_owned(), e))?;
        let source = Arc::new(Source::new(path, &text));
        self.read.insert(path.to_owned(), source.clone());
        Ok(source)
    }

    /// The `.rs` files at or under each of `roots`, by canonical path, but those which are only
    /// test code. A missing root is an error.
    pub fn under(
        &mut self,
        fs: &Filesystem,
        roots: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Arc<Source>>, ReadError> {
        let mut files = BTreeSet::new();
        for root in roots {
            rust_files(fs, root, &mut files, &mut self.inputs)?;
        }
        let mut sources = BTreeMap::new();
        for file in files {
            let source = self.file(fs, &file)?;
            sources.insert(file, source);
        }
        let tests = test_files(&sources);
        sources.retain(|file, _| !tests.contains(file));
        Ok(sources)
    }
}

/// Adds the `.rs` files at or under `path`, canonical, and records the directories listed.
fn rust_files(
    fs: &Filesystem,
    path: &Path,
    files: &mut BTreeSet<PathBuf>,
    inputs: &mut Inputs,
) -> Result<(), ReadError> {
    let error = |path: &Path| {
        let path = path.to_owned();
        |e: std::io::Error| ReadError(path, e)
    };
    if fs.metadata(path).map_err(error(path))?.is_file() {
        files.insert(canonical(fs, path));
        return Ok(());
    }
    let mut stack = vec![path.to_owned()];
    while let Some(dir) = stack.pop() {
        inputs.dirs.insert(crate::inputs::absolute(&dir));
        for entry in fs.read_dir(&dir).map_err(error(&dir))? {
            let entry = entry.map_err(error(&dir))?;
            let path = entry.path();
            if entry.file_type().map_err(error(&path))?.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") && fs.is_file(&path) {
                files.insert(canonical(fs, &path));
            }
        }
    }
    Ok(())
}

pub(crate) fn canonical(fs: &Filesystem, path: &Path) -> PathBuf {
    fs.canonicalize(path)
        .unwrap_or_else(|_| crate::inputs::absolute(path))
}

/// The files of `modules`, canonical.
pub(crate) fn class_module_files(fs: &Filesystem, modules: &[&ClassModule]) -> BTreeSet<PathBuf> {
    modules
        .iter()
        .map(|module| canonical(fs, &module.path))
        .collect()
}

/// An item of a file: at its top level, or in an inline module, an `extern` block or the
/// braces of a macro call there. What a `fn`, `impl` or other item holds is not read.
#[derive(Debug)]
pub(crate) struct Item<'a> {
    /// Where it sits, from its attributes through its `;` or block. An inline module's ends
    /// at its `{`: the items in it follow on their own.
    pub range: Range<usize>,
    /// `pub`, in any form, or a `macro_rules!`.
    pub public: bool,
    /// Its keyword: `fn`, `struct`, `mod`, `macro_rules`, ...
    pub kind: &'a str,
    /// Empty for an `impl` or a `use`.
    pub name: &'a str,
    /// All of it before its `;` or block.
    pub head: &'a str,
    /// The names of the inline modules around it.
    pub modules: Vec<&'a str>,
}

/// The items of `code`, in order.
pub(crate) fn items(code: &str) -> Vec<Item<'_>> {
    let mut out = Vec::new();
    // For each block read into, its name when it is an inline module.
    let mut blocks: Vec<Option<&str>> = Vec::new();
    let mut start = 0usize;
    while let Some((at, stop)) = boundary(code, start) {
        let after = at.saturating_add(1);
        let head = code.get(start..at).unwrap_or_default();
        if stop == '}' {
            blocks.pop();
            start = after;
            continue;
        }
        let (public, kind, name) = declaration(head);
        let mut end = after;
        let mut inline = false;
        if stop == '{' {
            match kind {
                "" | "mod" => inline = true,
                "const" | "static" | "type" | "use" => end = statement_end(code, at),
                _ => end = closing(code, at),
            }
        }
        if !kind.is_empty() {
            out.push(Item {
                range: start..end,
                public,
                kind,
                name,
                head,
                modules: blocks.iter().copied().flatten().collect(),
            });
        }
        if inline {
            blocks.push((kind == "mod").then_some(name));
        }
        start = end;
    }
    out
}

/// `code`'s characters outside its literals.
fn plain(code: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    let mut inside = false;
    code.char_indices().filter(move |(_, c)| match *c {
        OPEN => {
            inside = true;
            false
        }
        CLOSE => {
            inside = false;
            false
        }
        _ => !inside,
    })
}

/// The first `;`, `{` or `}` from `from` outside parentheses and brackets.
fn boundary(code: &str, from: usize) -> Option<(usize, char)> {
    let mut depth = 0usize;
    for (i, c) in plain(code.get(from..)?) {
        match c {
            '(' | '[' => depth = depth.saturating_add(1),
            ')' | ']' => depth = depth.saturating_sub(1),
            ';' | '{' | '}' if depth == 0 => return Some((from.saturating_add(i), c)),
            _ => {}
        }
    }
    None
}

/// The index after the bracket closing the one at `open`, or the end.
fn closing(code: &str, open: usize) -> usize {
    let mut depth = 0usize;
    for (i, c) in plain(code.get(open..).unwrap_or_default()) {
        match c {
            '(' | '[' | '{' => depth = depth.saturating_add(1),
            ')' | ']' | '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return open.saturating_add(i).saturating_add(1);
                }
            }
            _ => {}
        }
    }
    code.len()
}

/// The index after the `;` ending the statement with a block at `open`.
fn statement_end(code: &str, open: usize) -> usize {
    let mut at = closing(code, open);
    loop {
        match boundary(code, at) {
            Some((open, '{')) => at = closing(code, open),
            Some((end, ';')) => return end.saturating_add(1),
            Some((end, _)) => return end,
            None => return code.len(),
        }
    }
}

/// The identifier `text` starts with.
pub(crate) fn leading(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    text.get(..end).unwrap_or_default()
}

/// `text` after the identifier it starts with.
fn after_leading(text: &str) -> &str {
    text.get(leading(text).len()..)
        .unwrap_or_default()
        .trim_start()
}

/// The contents of each attribute `head` starts with, and the rest.
pub(crate) fn attributes(head: &str) -> (Vec<&str>, &str) {
    let mut out = Vec::new();
    let mut rest = head.trim_start();
    while let Some(after) = rest.strip_prefix('#') {
        let after = after.trim_start();
        let after = after.strip_prefix('!').unwrap_or(after).trim_start();
        if !after.starts_with('[') {
            break;
        }
        let end = closing(after, 0);
        let inner = after.get(1..end.saturating_sub(1)).unwrap_or_default();
        out.push(inner.trim());
        rest = after.get(end..).unwrap_or_default().trim_start();
    }
    (out, rest)
}

/// An attribute of a source.
#[derive(Debug)]
struct Attribute<'a> {
    /// What its brackets hold.
    pub contents: &'a str,
    /// `#![..]`.
    pub inner: bool,
    /// The index after it.
    pub end: usize,
}

/// The first attribute from `from`, and where it starts.
fn next_attribute(code: &str, from: usize) -> Option<(usize, Attribute<'_>)> {
    for (i, c) in plain(code.get(from..)?) {
        if c != '#' {
            continue;
        }
        let at = from.saturating_add(i);
        let after = code.get(at.saturating_add(1)..)?.trim_start();
        let inner = after.starts_with('!');
        let after = after.strip_prefix('!').unwrap_or(after).trim_start();
        if !after.starts_with('[') {
            continue;
        }
        let open = code.len().saturating_sub(after.len());
        let end = closing(code, open);
        let contents = open.saturating_add(1)..end.saturating_sub(1);
        let attribute = Attribute {
            contents: code.get(contents).unwrap_or_default().trim(),
            inner,
            end,
        };
        return Some((at, attribute));
    }
    None
}

/// `text` split at its commas outside brackets and literals.
fn arguments(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, c) in plain(text) {
        match c {
            '(' | '[' | '{' => depth = depth.saturating_add(1),
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.extend(text.get(start..i));
                start = i.saturating_add(1);
            }
            _ => {}
        }
    }
    out.extend(text.get(start..));
    out
}

/// The end of the block, or the file, `at` is in: the index of its `}`.
fn block_end(code: &str, at: usize) -> usize {
    let mut depth = 0usize;
    for (i, c) in plain(code.get(at..).unwrap_or_default()) {
        match c {
            '{' => depth = depth.saturating_add(1),
            '}' if depth == 0 => return at.saturating_add(i),
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    code.len()
}

/// The end of what the attribute before `from` marks: an item or statement, through its `;` or
/// block, or a field, variant, argument or arm, through its `,` or up to the bracket closing
/// the group it is in.
fn item_end(code: &str, from: usize) -> usize {
    let marked = code.get(from..).unwrap_or_default();
    let item = attributes(marked).1;
    let (_, kind, _) = declaration(item);
    let statement = matches!(kind, "const" | "static" | "type" | "use") || leading(item) == "let";
    let mut at = code.len().saturating_sub(item.len());
    while let Some((i, c)) = plain(code.get(at..).unwrap_or_default()).next() {
        let i = at.saturating_add(i);
        at = i.saturating_add(c.len_utf8());
        match c {
            ')' | ']' | '}' => return i,
            ';' => return at,
            ',' if kind.is_empty() && !statement => return at,
            '(' | '[' => at = closing(code, i),
            '{' if statement => return statement_end(code, i),
            '{' => {
                at = closing(code, i);
                // An arm's struct pattern.
                let after = code.get(at..).unwrap_or_default().trim_start();
                if !kind.is_empty() || !after.starts_with("=>") {
                    return at;
                }
            }
            _ => {}
        }
    }
    code.len()
}

/// Whether the item starting with `head` is public, its keyword and its name; an empty keyword
/// for what is no item.
fn declaration(head: &str) -> (bool, &str, &str) {
    let mut rest = attributes(head).1;
    let mut public = false;
    if leading(rest) == "pub" {
        public = true;
        rest = after_leading(rest);
        if let Some(path) = rest.strip_prefix('(') {
            rest = path
                .split_once(')')
                .map_or("", |(_, after)| after)
                .trim_start();
        }
    }
    loop {
        let word = leading(rest);
        let after = after_leading(rest);
        match word {
            "async" | "auto" | "default" | "safe" | "unsafe" => rest = after,
            "extern" => {
                rest = match after.strip_prefix(OPEN) {
                    Some(abi) => abi.split_once(CLOSE).map_or("", |(_, after)| after),
                    None => after,
                }
                .trim_start();
            }
            "const" if matches!(leading(after), "async" | "extern" | "fn" | "unsafe") => {
                rest = after;
            }
            "static" if matches!(leading(after), "mut" | "ref") => {
                return (public, word, leading(after_leading(after)));
            }
            "macro_rules" => {
                let name = after.strip_prefix('!').unwrap_or_default().trim_start();
                return (true, word, leading(name));
            }
            "impl" | "use" => return (public, word, ""),
            "const" | "enum" | "fn" | "mod" | "static" | "struct" | "trait" | "type" | "union" => {
                return (public, word, leading(after));
            }
            _ => return (public, "", ""),
        }
    }
}

/// The parts of an `impl`'s header, its generics and `where` left out: the trait it implements,
/// when it does, and the type it is for.
pub(crate) fn impl_header(head: &str) -> (Option<&str>, &str) {
    let rest = attributes(head).1;
    let Some((_, header)) = rest.split_once("impl") else {
        return (None, "");
    };
    let mut depth = 0usize;
    let mut last = ' ';
    let mut start = 0usize;
    let mut split = None;
    let mut end = header.len();
    let generic = header.trim_start().starts_with('<');
    let mut generics = generic;
    for (i, c) in plain(header) {
        match c {
            '<' => depth = depth.saturating_add(1),
            '>' if last != '-' && last != '=' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && generics {
                    generics = false;
                    start = i.saturating_add(1);
                }
            }
            _ if depth == 0 && !(last.is_alphanumeric() || last == '_') => {
                let word = header.get(i..).unwrap_or_default();
                match leading(word) {
                    // Not the `for<'a>` of a bound.
                    "for" if split.is_none() && !after_leading(word).starts_with('<') => {
                        split = Some(i);
                    }
                    "where" => {
                        end = i;
                        break;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        last = c;
    }
    match split {
        Some(at) => (
            header.get(start..at),
            header
                .get(at.saturating_add("for".len())..end)
                .unwrap_or_default(),
        ),
        None => (None, header.get(start..end).unwrap_or_default()),
    }
}

/// For each `mod name;` of `code`, the source of `file`, the files it may name, the likeliest
/// first.
fn modules(file: &Path, code: &str) -> Vec<Vec<PathBuf>> {
    let parent = file.parent().unwrap_or(Path::new(""));
    let stem = file.file_stem().unwrap_or_default();
    let mut dirs = vec![parent.to_owned()];
    if !["lib", "main", "mod"].iter().any(|name| stem == *name) {
        // The root of a target may have any name, and looks beside itself.
        dirs.insert(0, parent.join(stem));
    }
    let mut out = Vec::new();
    for item in items(code) {
        if item.kind != "mod" || !code.get(item.range).is_some_and(|text| text.ends_with(';')) {
            continue;
        }
        let inside = |dir: &Path| {
            item.modules
                .iter()
                .fold(dir.to_owned(), |dir, name| dir.join(name))
        };
        let path = attributes(item.head).0.into_iter().find_map(|attribute| {
            let value = attribute.strip_prefix("path")?.trim_start();
            let value = value.strip_prefix('=')?.trim_start();
            value.strip_prefix(OPEN)?.strip_suffix(CLOSE)
        });
        let mut files = Vec::new();
        if let Some(path) = path {
            let dir = match item.modules.is_empty() {
                true => parent.to_owned(),
                false => dirs.first().map(|dir| inside(dir)).unwrap_or_default(),
            };
            files.push(crate::inputs::normalize(&dir.join(path)));
        } else {
            for dir in &dirs {
                let dir = inside(dir);
                files.push(dir.join(format!("{}.rs", item.name)));
                files.push(dir.join(item.name).join("mod.rs"));
            }
        }
        out.push(files);
    }
    out
}

/// Those of `sources` that are test code only: the ones a `mod name;` for tests names, and the
/// ones they lead to in turn.
fn test_files(sources: &BTreeMap<PathBuf, Arc<Source>>) -> BTreeSet<PathBuf> {
    // The files each file leads to, for tests and without them.
    let mut leads = BTreeMap::new();
    let mut tests = BTreeSet::new();
    for (file, source) in sources {
        let all = existing(&source.modules, sources);
        let live = existing(&source.live, sources);
        tests.extend(all.difference(&live).cloned());
        leads.insert(file, (all, live));
    }
    let mut queue: Vec<PathBuf> = tests.iter().cloned().collect();
    while let Some(file) = queue.pop() {
        for file in leads.get(&file).into_iter().flat_map(|(all, _)| all) {
            if tests.insert(file.clone()) {
                queue.push(file.clone());
            }
        }
    }
    // One other code leads to as well is not for tests only.
    loop {
        let live: Vec<PathBuf> = leads
            .iter()
            .filter(|(file, _)| !tests.contains(**file))
            .flat_map(|(_, (_, live))| live)
            .filter(|file| tests.contains(*file))
            .cloned()
            .collect();
        if live.is_empty() {
            return tests;
        }
        for file in live {
            tests.remove(&file);
        }
    }
}

/// For each of `modules`, the first of the files it may name that is in `sources`.
fn existing(
    modules: &[Vec<PathBuf>],
    sources: &BTreeMap<PathBuf, Arc<Source>>,
) -> BTreeSet<PathBuf> {
    modules
        .iter()
        .filter_map(|files| files.iter().find(|file| sources.contains_key(*file)))
        .cloned()
        .collect()
}

/// Those of `sources` that `root` leads to through `mod name;`, itself included.
pub(crate) fn module_tree(
    root: &Path,
    sources: &BTreeMap<PathBuf, Arc<Source>>,
) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut queue = vec![root.to_owned()];
    while let Some(file) = queue.pop() {
        if let Some(source) = sources.get(&file)
            && found.insert(file)
        {
            queue.extend(existing(&source.live, sources));
        }
    }
    found
}

/// Literal markers in [`code`]'s output.
pub(crate) const OPEN: char = '\u{1}';
pub(crate) const CLOSE: char = '\u{2}';

/// The identifiers `code` names outside its literals, with the times it does.
pub(crate) fn identifiers(code: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for (i, part) in code.split([OPEN, CLOSE]).enumerate() {
        // Every other part is a literal.
        if i.is_multiple_of(2) {
            for word in part.split(|c: char| !is_ident(c)) {
                count(&mut out, word);
            }
        }
    }
    out
}

/// The words of `code`'s literals, with the times it writes each: punctuation but `-` and `_`
/// splits them, `{x}` included, and those between spaces that holds count whole as well, as
/// classes such as `sm:p-4` and `w-1/2`.
pub(crate) fn words(code: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    let splits = |c: char| !(is_ident(c) || c == '-');
    for (i, literal) in code.split([OPEN, CLOSE]).enumerate() {
        if i.is_multiple_of(2) {
            continue;
        }
        for word in literal.split(splits) {
            count(&mut out, word);
        }
        for word in literal
            .split_whitespace()
            .filter(|word| word.contains(splits))
        {
            count(&mut out, word);
        }
    }
    out
}

fn count(counts: &mut BTreeMap<String, usize>, word: &str) {
    if word.is_empty() {
        return;
    }
    match counts.get_mut(word) {
        Some(count) => *count = count.saturating_add(1),
        None => {
            counts.insert(word.to_owned(), 1);
        }
    }
}

/// The source without comments and without its test code, string literals kept as
/// `\u{1}contents\u{2}`.
pub(crate) fn code(source: &str) -> String {
    without_tests(&strip(source))
}

/// `code` without its test code: each item under a `#[cfg(..)]` which requires `test`, and
/// what follows a `#![cfg(..)]` which does in its block or file. Its lines stay, empty.
fn without_tests(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut copied = 0usize;
    let mut from = 0usize;
    while let Some((at, attribute)) = next_attribute(code, from) {
        from = attribute.end;
        let predicate = attribute
            .contents
            .strip_prefix("cfg")
            .and_then(|rest| rest.trim_start().strip_prefix('('))
            .and_then(|rest| rest.strip_suffix(')'));
        if !predicate.is_some_and(|predicate| requires_test(predicate, 0)) {
            continue;
        }
        let end = if attribute.inner {
            block_end(code, attribute.end)
        } else {
            item_end(code, attribute.end)
        };
        out.push_str(code.get(copied..at).unwrap_or_default());
        let gone = code.get(at..end).unwrap_or_default();
        out.extend(gone.chars().filter(|&c| c == '\n'));
        copied = end;
        from = end;
    }
    out.push_str(code.get(copied..).unwrap_or_default());
    out
}

/// Whether the `cfg` predicate holds only with `test` on.
fn requires_test(predicate: &str, depth: usize) -> bool {
    let predicate = predicate.trim();
    if predicate == "test" {
        return true;
    }
    let name = leading(predicate);
    let Some(inner) = predicate
        .get(name.len()..)
        .and_then(|rest| rest.trim_start().strip_prefix('('))
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return false;
    };
    if depth > 16 {
        return false;
    }
    let mut parts = arguments(inner)
        .into_iter()
        .filter(|part| !part.trim().is_empty())
        .peekable();
    let requires = |part: &str| requires_test(part, depth.saturating_add(1));
    match name {
        "all" => parts.any(requires),
        "any" => parts.peek().is_some() && parts.all(requires),
        _ => false,
    }
}

pub(crate) fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The source without comments, string literals (raw, byte and C ones too) kept as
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
            'b' | 'c' if next == Some('"') && !is_ident(prev) => {
                i = string(&chars, i.saturating_add(2), &mut out);
                prev = '"';
                continue;
            }
            'r' | 'b' | 'c' if !is_ident(prev) => {
                let r = if c == 'r' { i } else { i.saturating_add(1) };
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token<'a> {
    Ident(&'a str),
    /// `::`
    Sep,
    Open,
    Close,
    Comma,
    Star,
    Other,
}

/// [`code`] as the tokens a path is made of; every literal is one [`Token::Other`].
fn tokens(code: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut start = None;
    let mut colon = false;
    for (i, c) in code.char_indices() {
        if let Some(at) = start
            && (inside || !is_ident(c))
        {
            out.extend(code.get(at..i).map(Token::Ident));
            start = None;
        }
        if inside {
            inside = c != CLOSE;
            continue;
        }
        let was_colon = std::mem::take(&mut colon);
        match c {
            OPEN => {
                inside = true;
                out.push(Token::Other);
            }
            _ if is_ident(c) => {
                if start.is_none() {
                    start = Some(i);
                }
            }
            ':' if was_colon => {
                if out.last() == Some(&Token::Other) {
                    out.pop();
                }
                out.push(Token::Sep);
            }
            ':' => {
                colon = true;
                out.push(Token::Other);
            }
            '{' => out.push(Token::Open),
            '}' => out.push(Token::Close),
            ',' => out.push(Token::Comma),
            '*' => out.push(Token::Star),
            _ if c.is_whitespace() => {}
            _ => out.push(Token::Other),
        }
    }
    if let Some(at) = start {
        out.extend(code.get(at..).map(Token::Ident));
    }
    out
}

/// Every path [`code`] names (`a::b::c`, a lone identifier too), each `use` item among them
/// with its group expanded (`use a::{b, c::d}` is `a::b` and `a::c::d`). A path starting
/// with a name a `use` brought in (or its `as` rename) starts with what that `use` named.
pub(crate) fn rust_paths(code: &str) -> Vec<Vec<String>> {
    let tokens = tokens(code);
    let mut uses = Vec::new();
    let mut plain = Vec::new();
    let mut i = 0usize;
    while let Some(token) = tokens.get(i) {
        match token {
            Token::Ident("use") => i = use_tree(&tokens, i.saturating_add(1), &[], 0, &mut uses),
            Token::Ident(_) | Token::Sep => {
                let mut path = Vec::new();
                while let Some(token) = tokens.get(i) {
                    match token {
                        Token::Sep => {}
                        Token::Ident(word)
                            if tokens.get(i.saturating_sub(1)) == Some(&Token::Sep)
                                || path.is_empty() =>
                        {
                            path.push(*word)
                        }
                        _ => break,
                    }
                    i = i.saturating_add(1);
                }
                if !path.is_empty() {
                    plain.push(path);
                }
            }
            _ => i = i.saturating_add(1),
        }
    }
    let aliases: BTreeMap<&str, &Vec<&str>> =
        uses.iter().map(|(alias, path)| (*alias, path)).collect();
    let mut out: Vec<Vec<String>> = uses
        .iter()
        .map(|(_, path)| path.iter().map(|s| (*s).to_owned()).collect())
        .collect();
    for path in plain {
        let mut full: Vec<String> = Vec::new();
        let mut rest = path.as_slice();
        if let Some((first, tail)) = path.split_first()
            && let Some(target) = aliases.get(first)
        {
            full.extend(target.iter().map(|s| (*s).to_owned()));
            rest = tail;
        }
        full.extend(rest.iter().map(|s| (*s).to_owned()));
        out.push(full);
    }
    out
}

/// The names `item`, the [`code`] of a `use` item, brings in, each with its path.
pub(crate) fn imports(item: &str) -> Vec<(&str, Vec<&str>)> {
    let tokens = tokens(item);
    let mut out = Vec::new();
    if let Some(at) = tokens
        .iter()
        .position(|token| *token == Token::Ident("use"))
    {
        use_tree(&tokens, at.saturating_add(1), &[], 0, &mut out);
    }
    out
}

/// Reads the use tree at `i` under `prefix` into `out` as (the name it brings in, its path);
/// returns the index after it. A glob brings in nothing.
fn use_tree<'a>(
    tokens: &[Token<'a>],
    mut i: usize,
    prefix: &[&'a str],
    depth: usize,
    out: &mut Vec<(&'a str, Vec<&'a str>)>,
) -> usize {
    let mut path = prefix.to_vec();
    loop {
        match tokens.get(i) {
            Some(Token::Sep) => i = i.saturating_add(1),
            Some(Token::Ident(word)) if *word != "as" => {
                path.push(word);
                i = i.saturating_add(1);
                if tokens.get(i) != Some(&Token::Sep) {
                    break;
                }
            }
            Some(Token::Open) if depth < 16 => {
                i = i.saturating_add(1);
                loop {
                    i = use_tree(tokens, i, &path, depth.saturating_add(1), out);
                    match tokens.get(i) {
                        Some(Token::Comma) => i = i.saturating_add(1),
                        Some(Token::Close) => return i.saturating_add(1),
                        _ => return i,
                    }
                }
            }
            Some(Token::Star) => return i.saturating_add(1),
            _ => break,
        }
    }
    if path.last() == Some(&"self") {
        path.pop();
    }
    let alias = match (tokens.get(i), tokens.get(i.saturating_add(1))) {
        (Some(Token::Ident("as")), Some(Token::Ident(alias))) => {
            i = i.saturating_add(2);
            Some(*alias)
        }
        _ => path.last().copied(),
    };
    if let Some(alias) = alias
        && alias != "_"
    {
        out.push((alias, path));
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources(files: &[(&str, &str)]) -> BTreeMap<PathBuf, Arc<Source>> {
        files
            .iter()
            .map(|(path, text)| {
                let source = Source::new(Path::new(path), text);
                (PathBuf::from(path), Arc::new(source))
            })
            .collect()
    }

    fn read(source: &str) -> Vec<String> {
        let code = code(source);
        items(&code)
            .iter()
            .map(|item| {
                let mut path = item.modules.clone();
                path.push(item.name);
                let public = if item.public { "pub " } else { "" };
                format!("{public}{} {}", item.kind, path.join("::"))
            })
            .collect()
    }

    #[test]
    fn reads_items_through_modules_and_macros() {
        let source = "//! Docs.\n#![allow(dead_code)]\n\
                      #[derive(Debug)]\npub struct A { pub b: u8 }\n\
                      pub(super) const fn f(x: [u8; 2]) { struct Hidden; }\n\
                      pub(in crate::x) unsafe extern \"C\" fn g() {}\n\
                      const T: S = S { a: 1 };\npub static mut U: u8 = { 1 };\n\
                      pub mod ui { pub enum E { X } mod deep { pub fn h() {} } }\n\
                      impl<T: Into<A>> From<T> for A { fn from() {} }\n\
                      macro_rules! m { () => { pub struct No; } }\n\
                      cfg_if! { if #[cfg(x)] { pub struct Yes; } }\n\
                      pub use a::{b, c};\nmod last;\n";
        assert_eq!(
            read(source),
            [
                "pub struct A",
                "pub fn f",
                "pub fn g",
                "const T",
                "pub static U",
                "pub mod ui",
                "pub enum ui::E",
                "mod ui::deep",
                "pub fn ui::deep::h",
                "impl ",
                "pub macro_rules m",
                "pub struct Yes",
                "pub use ",
                "mod last",
            ]
        );
    }

    #[test]
    fn impl_headers() {
        let parts = |head: &str| {
            let (of, on) = impl_header(head);
            (of.map(|of| of.trim().to_owned()), on.trim().to_owned())
        };
        let own = |of: Option<&str>, on: &str| (of.map(str::to_owned), on.to_owned());
        assert_eq!(parts("impl Card "), own(None, "Card"));
        assert_eq!(
            parts("impl<T: Fn(u8) -> A> View<T> for ui::Card<T> where T: B "),
            own(Some("View<T>"), "ui::Card<T>")
        );
        assert_eq!(
            parts("unsafe impl X for Box<dyn for<'a> Y<'a>>"),
            own(Some("X"), "Box<dyn for<'a> Y<'a>>")
        );
    }

    #[test]
    fn follows_the_module_tree() {
        let codes = sources(&[
            (
                "/c/lib.rs",
                "mod a; mod b { mod c; } #[path = \"odd/d.rs\"] mod d; mod gone;",
            ),
            ("/c/a.rs", "mod e;"),
            ("/c/a/e.rs", ""),
            ("/c/b/c/mod.rs", "mod f;"),
            ("/c/b/c/f.rs", ""),
            ("/c/odd/d.rs", ""),
            ("/c/loose.rs", ""),
        ]);
        let mut expected: BTreeSet<PathBuf> = codes.keys().cloned().collect();
        expected.remove(Path::new("/c/loose.rs"));
        assert_eq!(module_tree(Path::new("/c/lib.rs"), &codes), expected);
    }

    #[test]
    fn finds_the_files_of_tests() {
        let texts = sources(&[
            (
                "/c/lib.rs",
                "mod a; #[cfg(test)] mod tests; #[cfg(all(test, unix))] #[path = \"t.rs\"] mod t;\n\
                 #[cfg(test)] mod both; #[cfg(not(test))] mod both; mod inner;",
            ),
            ("/c/a.rs", "#[cfg(test)]\nmod tests;"),
            ("/c/a/tests.rs", "mod util;"),
            ("/c/a/tests/util.rs", ""),
            (
                "/c/tests/mod.rs",
                "mod util; #[path = \"../a.rs\"] mod again;",
            ),
            ("/c/tests/util.rs", ""),
            ("/c/t.rs", ""),
            ("/c/both.rs", ""),
            ("/c/inner.rs", "#![cfg(test)]\nmod deep;"),
            ("/c/inner/deep.rs", ""),
        ]);
        let tests = [
            "/c/a/tests/util.rs",
            "/c/a/tests.rs",
            "/c/inner/deep.rs",
            "/c/t.rs",
            "/c/tests/mod.rs",
            "/c/tests/util.rs",
        ];
        assert_eq!(test_files(&texts), tests.map(PathBuf::from).into());
    }

    #[test]
    fn odd_sources_do_not_panic() {
        for source in [
            "",
            "}",
            "{",
            "{{{",
            "pub",
            "pub(",
            "pub(crate",
            "#",
            "#[",
            "#![x",
            "impl",
            "impl<",
            "impl for",
            "const X",
            "const X: Y = {",
            "static mut",
            "macro_rules!",
            "mod",
            "mod ;",
            "extern \"",
            "use {",
            "é{}",
            "impl<é",
            "#[path = \"\"] mod x;",
            "};pub fn é() {}",
        ] {
            let code = code(source);
            for item in items(&code) {
                let _ = impl_header(item.head);
            }
            let _ = modules(Path::new("a.rs"), &code);
            let _ = next_attribute(&code, 0);
            let _ = item_end(&code, 0);
            let _ = block_end(&code, 1);
        }
    }
}
