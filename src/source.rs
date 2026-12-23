//! Rust sources read lexically, no further than `[style] prune` and `trug check` need: the
//! items of a file, and the files its `mod name;` items lead to.
//!
//! Every `code` here is what [`crate::check::code`] gives, or what
//! [`strip`](crate::check::strip) does, with the test code left in.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::check::{CLOSE, OPEN};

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
pub(crate) fn plain(code: &str) -> impl Iterator<Item = (usize, char)> + '_ {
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
pub(crate) fn closing(code: &str, open: usize) -> usize {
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
pub(crate) struct Attribute<'a> {
    /// What its brackets hold.
    pub contents: &'a str,
    /// `#![..]`.
    pub inner: bool,
    /// The index after it.
    pub end: usize,
}

/// The first attribute from `from`, and where it starts.
pub(crate) fn next_attribute(code: &str, from: usize) -> Option<(usize, Attribute<'_>)> {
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
pub(crate) fn arguments(text: &str) -> Vec<&str> {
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
pub(crate) fn block_end(code: &str, at: usize) -> usize {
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
pub(crate) fn item_end(code: &str, from: usize) -> usize {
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

/// Those of `texts` (each file's source) that are test code only: the ones a `mod name;` for
/// tests names, and the ones they lead to in turn.
pub(crate) fn test_files(texts: &BTreeMap<PathBuf, String>) -> BTreeSet<PathBuf> {
    let found = |file: &Path, code: &str| -> BTreeSet<PathBuf> {
        modules(file, code)
            .into_iter()
            .filter_map(|files| files.into_iter().find(|file| texts.contains_key(file)))
            .collect()
    };
    // The files each file leads to, for tests and without them.
    let mut leads = BTreeMap::new();
    let mut tests = BTreeSet::new();
    for (file, text) in texts {
        let all = found(file, &crate::check::strip(text));
        let live = found(file, &crate::check::code(text));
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

/// Those of `codes` (each file's code) that `root` leads to through `mod name;`, itself
/// included.
pub(crate) fn module_tree(root: &Path, codes: &BTreeMap<PathBuf, String>) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut queue = vec![root.to_owned()];
    while let Some(file) = queue.pop() {
        let Some(code) = codes.get(&file) else {
            continue;
        };
        for files in modules(&file, code) {
            queue.extend(
                files
                    .into_iter()
                    .find(|file| codes.contains_key(file))
                    .filter(|file| !found.contains(file)),
            );
        }
        found.insert(file);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::code;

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
        let codes: BTreeMap<PathBuf, String> = [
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
        ]
        .iter()
        .map(|(path, text)| (PathBuf::from(path), code(text)))
        .collect();
        let mut expected: BTreeSet<PathBuf> = codes.keys().cloned().collect();
        expected.remove(Path::new("/c/loose.rs"));
        assert_eq!(module_tree(Path::new("/c/lib.rs"), &codes), expected);
    }

    #[test]
    fn finds_the_files_of_tests() {
        let texts: BTreeMap<PathBuf, String> = [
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
        ]
        .iter()
        .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
        .collect();
        let found: Vec<String> = test_files(&texts)
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        assert_eq!(
            found,
            [
                "/c/a/tests/util.rs",
                "/c/a/tests.rs",
                "/c/inner/deep.rs",
                "/c/t.rs",
                "/c/tests/mod.rs",
                "/c/tests/util.rs",
            ]
        );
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
