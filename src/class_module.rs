//! A library's class module: `[package.metadata.trug] classes`, the file of hand-written
//! `pub const NAME: &str = "class";` items naming the library's classes, and `unstyled`, the
//! classes among them that no rule styles (hooks).
//!
//! The file is read leniently, not parsed: each `pub const` whose type is a `str` and whose
//! value is one string literal is a constant, wherever it sits in the file. Comments, doc
//! comments, attributes (`#[cfg]` included) and every other item are skipped; a `#[cfg(test)]`
//! item is left out.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

/// A library's class module.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClassModule {
    /// The file, as given, joined to the crate root.
    pub path: PathBuf,
    /// The library's crate name, as Rust spells it (`-` as `_`).
    pub crate_name: String,
    /// The module's path inside the crate, from where the file sits under the lib target's
    /// directory: `src/class.rs` is `["class"]`, `src/ui/class/mod.rs` is `["ui", "class"]`.
    /// Empty when the file is the crate root or outside that directory.
    pub module: Vec<String>,
    /// Each constant's name and value, in file order.
    pub consts: Vec<(String, String)>,
    /// `[package.metadata.trug] unstyled`: classes with a constant and no rule.
    pub unstyled: Vec<String>,
}

impl ClassModule {
    /// Every class the module names: the constants' values and `unstyled`.
    pub fn classes(&self) -> BTreeSet<String> {
        self.consts
            .iter()
            .map(|(_, class)| class.clone())
            .chain(self.unstyled.iter().cloned())
            .collect()
    }

    /// How a source names constant `name`: `crate::module::NAME`.
    pub fn path_of(&self, name: &str) -> String {
        let mut path = vec![self.crate_name.as_str()];
        path.extend(self.module.iter().map(String::as_str));
        path.push(name);
        path.join("::")
    }
}

/// The module path of `file` in a crate whose lib target's root is in `lib_dir`.
pub fn module_path(lib_dir: &Path, lib_root: &Path, file: &Path) -> Vec<String> {
    if file == lib_root {
        return Vec::new();
    }
    let Ok(relative) = file.strip_prefix(lib_dir) else {
        return Vec::new();
    };
    let mut parts: Vec<String> = relative
        .components()
        .filter_map(|part| match part {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if let Some(last) = parts.pop() {
        let stem = last.strip_suffix(".rs").unwrap_or(&last);
        if stem != "mod" {
            parts.push(stem.to_owned());
        }
    }
    parts
}

/// The `pub const NAME: &str = "class";` items of `source`, in order.
pub fn consts(source: &str) -> Vec<(String, String)> {
    find_consts(&crate::source::code(source))
        .into_iter()
        .map(|(name, value, _)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// `code`, a class module's as [`crate::source::code`] gives it, without the constants
/// [`consts`] reads: what is left of each is its `pub` and its `;`.
pub(crate) fn without_consts(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut at = 0usize;
    for (_, _, range) in find_consts(code) {
        out.push_str(code.get(at..range.start).unwrap_or_default());
        at = range.end;
    }
    out.push_str(code.get(at..).unwrap_or_default());
    out
}

/// Each constant's name and value, and where it is: from its `const` up to its `;`.
fn find_consts(code: &str) -> Vec<(&str, &str, Range<usize>)> {
    use crate::source::{CLOSE, OPEN};

    let offset = |rest: &str| code.len().saturating_sub(rest.len());
    let mut out = Vec::new();
    let mut rest = code;
    while let Some(at) = find_word(rest, "const") {
        let head = rest.get(..at).unwrap_or_default();
        let start = offset(rest).saturating_add(at);
        rest = rest
            .get(at.saturating_add("const".len())..)
            .unwrap_or_default();
        if !is_pub(head) {
            continue;
        }
        let Some((name, after)) = rest.split_once(':') else {
            break;
        };
        let name = name.trim();
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let Some((ty, after)) = after.split_once('=') else {
            break;
        };
        let ty: String = ty.chars().filter(|c| !c.is_whitespace()).collect();
        if !matches!(ty.as_str(), "&str" | "&'staticstr") {
            continue;
        }
        let after = after.trim_start();
        let Some(body) = after.strip_prefix(OPEN) else {
            continue;
        };
        let Some((value, tail)) = body.split_once(CLOSE) else {
            break;
        };
        if !tail.trim_start().starts_with(';') {
            continue;
        }
        out.push((name, value, start..offset(tail)));
        rest = tail;
    }
    out
}

/// Whether `head`, the code before a `const`, ends in `pub` or `pub(..)`.
fn is_pub(head: &str) -> bool {
    let head = head.trim_end();
    let head = match head.strip_suffix(')') {
        Some(inner) => match inner.rfind('(') {
            Some(at) => inner.get(..at).unwrap_or_default().trim_end(),
            None => return false,
        },
        None => head,
    };
    head.strip_suffix("pub")
        .is_some_and(|before| !before.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
}

/// The first `word` in `code` standing alone, outside literals.
fn find_word(code: &str, word: &str) -> Option<usize> {
    use crate::source::{CLOSE, OPEN};

    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut inside = false;
    let mut last = ' ';
    for (i, c) in code.char_indices() {
        match c {
            OPEN => inside = true,
            CLOSE => inside = false,
            _ if inside => {}
            _ if !ident(last)
                && code.get(i..).is_some_and(|rest| {
                    rest.starts_with(word)
                        && !rest
                            .get(word.len()..)
                            .and_then(|tail| tail.chars().next())
                            .is_some_and(ident)
                }) =>
            {
                return Some(i);
            }
            _ => {}
        }
        last = c;
    }
    None
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    }

    #[test]
    fn reads_pub_consts_leniently() {
        let source = r#"
//! Classes.
use std::fmt;

/// `.sockel-button`
#[doc(alias = "btn")]
pub const BUTTON: &str = "sockel-button";
#[cfg(feature = "table")]
pub const TABLE: &'static str = "sockel-table";
pub(crate) const INNER: & str = "sockel-inner";
const PRIVATE: &str = "sockel-private";
pub const NOT_STR: usize = 3;
pub const JOINED: &str = concat!("a", "b");
pub static STATIC: &str = "sockel-static";
// pub const COMMENTED: &str = "sockel-commented";
/* pub const BLOCK: &str = "x"; */
pub const S: &str = "pub const FAKE: &str = \"x\";";
pub fn f() {}
#[cfg(test)]
mod tests {
    pub const TEST: &str = "sockel-test";
}
pub const LAST:&str="sockel-last";
"#;
        assert_eq!(
            consts(source),
            pairs(&[
                ("BUTTON", "sockel-button"),
                ("TABLE", "sockel-table"),
                ("INNER", "sockel-inner"),
                ("S", "pub const FAKE: &str = \"x\";"),
                ("LAST", "sockel-last"),
            ])
        );
    }

    #[test]
    fn odd_input_does_not_panic() {
        for source in [
            "",
            "pub const",
            "pub const X",
            "pub const X:",
            "pub const X: &str",
            "pub const X: &str =",
            "pub const X: &str = \"",
            "pub const X: &str = \"a\"",
            "pub const é: &str = \"é\";",
            "pub(",
            ")const X: &str = \"a\";",
        ] {
            let _ = consts(source);
        }
        assert_eq!(consts("pub const É: &str = \"é\";"), pairs(&[("É", "é")]));
    }

    #[test]
    fn module_paths() {
        let dir = Path::new("/c/src");
        let root = Path::new("/c/src/lib.rs");
        let path = |p: &str| module_path(dir, root, Path::new(p));
        assert_eq!(path("/c/src/class.rs"), ["class"]);
        assert_eq!(path("/c/src/ui/class/mod.rs"), ["ui", "class"]);
        assert_eq!(path("/c/src/ui/class.rs"), ["ui", "class"]);
        assert!(path("/c/src/lib.rs").is_empty());
        assert!(path("/c/elsewhere/class.rs").is_empty());
    }

    #[test]
    fn paths_of_constants() {
        let module = ClassModule {
            crate_name: "sockel".into(),
            module: vec!["class".into()],
            ..ClassModule::default()
        };
        assert_eq!(module.path_of("BUTTON"), "sockel::class::BUTTON");
    }
}
