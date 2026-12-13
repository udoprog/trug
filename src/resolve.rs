//! Which stylesheet a Sass URL names on the file system, by dart-sass's rules.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::inputs::{Inputs, normalize};

const SASS: &[&str] = &["scss", "sass"];

/// A Sass URL taken relative to a directory.
///
/// Its path is absolute and normalized lexically, so symlinks stay unresolved, and spelled as
/// the directory and the URL spell it: it compares with any other path made from the same
/// directory, on every platform.
#[derive(Debug)]
pub(crate) struct Target {
    path: PathBuf,
    /// How many names at the end of `path` the URL gives; none for one like `..`, which only
    /// names a directory.
    names: usize,
}

impl Target {
    pub(crate) fn new(base: &Path, url: &str) -> Self {
        let joined = base.join(url);
        Self {
            path: if joined.is_absolute() {
                normalize(&joined)
            } else {
                crate::inputs::absolute(&joined)
            },
            names: normalize(Path::new(url))
                .components()
                .filter(|component| matches!(component, Component::Normal(_)))
                .count(),
        }
    }

    /// Adds the directories [`Target::find`] looks in to `inputs`: where a new file could
    /// change what it finds.
    pub(crate) fn add_inputs(&self, inputs: &mut Inputs) {
        if self.path.is_dir() {
            inputs.dirs.insert(self.path.clone());
        }
        if let Some(dir) = self.path.parent() {
            inputs.dirs.insert(dir.to_owned());
        }
    }

    /// The stylesheet this names: the first of these there is, each with or without a leading
    /// `_`, where two at the same step are ambiguous.
    ///
    /// 1. `name.scss` or `name.sass`;
    /// 2. `name.css`;
    /// 3. `name/index.scss` or `name/index.sass`.
    ///
    /// A URL with one of these extensions names only files with it, and no index file.
    /// `from_import`, which is for `@import`, looks for `name.import.scss` before `name.scss`,
    /// and so on for `.sass` and index files.
    ///
    /// The names the URL gives match case exactly, also where the file system ignores it, so a
    /// URL finds the same file everywhere; files that differ only in case are skipped and added
    /// to `miscased`.
    pub(crate) fn find(
        &self,
        from_import: bool,
        miscased: &mut Vec<Miscased>,
    ) -> Result<Option<PathBuf>, Ambiguous> {
        let name = self.path.file_name().and_then(|name| name.to_str());
        let name = name.filter(|_| self.names > 0);
        let explicit = ["css", "scss", "sass"]
            .into_iter()
            .find_map(|ext| Some((name?.strip_suffix(ext)?.strip_suffix('.')?, ext)));
        let suffixes: &[&str] = if from_import { &[".import", ""] } else { &[""] };
        let mut steps = Vec::new();
        if let Some((stem, extension)) = explicit {
            let suffixes = if extension == "css" { &[""] } else { suffixes };
            steps.extend(suffixes.iter().map(|s| (false, stem, *s, vec![extension])));
        } else {
            if let Some(name) = name {
                steps.extend(suffixes.iter().map(|s| (false, name, *s, SASS.to_vec())));
                steps.push((false, name, "", vec!["css"]));
            }
            steps.extend(suffixes.iter().map(|s| (true, "index", *s, SASS.to_vec())));
        }
        for (index, stem, suffix, extensions) in steps {
            let (dir, names) = match self.path.parent() {
                Some(dir) if !index => (dir, self.names),
                _ => (self.path.as_path(), self.names.saturating_add(1)),
            };
            let mut found = Vec::new();
            for extension in extensions {
                for partial in ["_", ""] {
                    let path = dir.join(format!("{partial}{stem}{suffix}.{extension}"));
                    if !path.is_file() {
                        continue;
                    }
                    match on_disk(&path, names) {
                        actual if actual == path => found.push(path),
                        actual => miscased.push(Miscased(actual)),
                    }
                }
            }
            if found.len() > 1 {
                return Err(Ambiguous(found));
            }
            if let Some(found) = found.pop() {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
}

/// `path`, which exists, with its last `names` names spelled as their directories list them.
/// A name listed neither as it is nor in another case (a Windows short name, say, or one in a
/// directory that cannot be read) is left alone.
fn on_disk(path: &Path, names: usize) -> PathBuf {
    let given = path.components().count().saturating_sub(names);
    let mut actual = PathBuf::new();
    for (n, component) in path.components().enumerate() {
        let name = component.as_os_str();
        let listed = (n >= given).then(|| listed(&actual, name)).flatten();
        actual.push(listed.as_deref().unwrap_or(name));
    }
    actual
}

/// The entry of `dir` that is `name` in another case; none when `name` itself is listed.
fn listed(dir: &Path, name: &OsStr) -> Option<OsString> {
    let folded = name.to_string_lossy().to_lowercase();
    let mut other = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let entry = entry.file_name();
        if entry == name {
            return None;
        }
        if entry.to_string_lossy().to_lowercase() == folded {
            other = Some(entry);
        }
    }
    other
}

/// A file a URL would name if its case matched, spelled as it is on disk.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Miscased(PathBuf);

impl fmt::Display for Miscased {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "no such stylesheet, but there is {}: upper and lower case must match",
            self.0.display()
        )
    }
}

/// The files a URL names equally well.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ambiguous(Vec<PathBuf>);

impl fmt::Display for Ambiguous {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "It's not clear which file to import. Found:")?;
        for path in &self.0 {
            write!(f, "\n  {}", path.display())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use sasso::{CanonicalUrl, CanonicalizeContext, FsImporter, Importer};

    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trug-resolve-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    /// Every set of up to three of `files`.
    fn layouts<'a>(files: &[&'a str]) -> Vec<Vec<&'a str>> {
        let mut out = vec![vec![]];
        for file in files {
            for n in 0..out.len() {
                if out[n].len() < 3 {
                    let mut with = out[n].clone();
                    with.push(*file);
                    out.push(with);
                }
            }
        }
        out
    }

    /// The rules are sasso's own: `FsImporter` finds the same file, whichever files there are.
    /// It lowercases what it finds on Windows, and finds nothing where a URL is ambiguous.
    #[test]
    fn finds_what_sasso_finds() {
        let root = temp("sasso");
        let style = root.join("Style");
        let containing = CanonicalUrl::new(style.join("app.scss").to_string_lossy());
        let absolute = style.join("Part").to_string_lossy().into_owned();
        let urls = [
            "Part",
            "_Part",
            "./Part",
            "x/../Part",
            "../Style/Part",
            "Part/",
            "Part/.",
            "Part/x/..",
            "Part.scss",
            "_Part.scss",
            "Part.sass",
            "Part.css",
            "Part.import",
            "Part/index",
            "Part/_index.scss",
            ".",
            "..",
            "Part/..",
            "Missing",
            &absolute,
        ];
        let layouts = layouts(&[
            "Part.scss",
            "_Part.scss",
            "Part.sass",
            "_Part.sass",
            "Part.css",
            "_Part.css",
            "Part.import.scss",
            "Part.import.css",
            "_Part.import.sass",
            "Part/index.scss",
            "Part/_index.scss",
            "Part/_index.sass",
            "Part/index.import.scss",
            "Part/index.css",
            "_index.scss",
            "../_index.scss",
            "../_Style.scss",
        ]);
        let sasso = FsImporter::new(Vec::new());
        let mut found = 0;
        for files in layouts {
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&style).unwrap();
            for file in &files {
                write(&normalize(&style.join(file)));
            }
            for url in urls {
                for from_import in [false, true] {
                    let ctx = CanonicalizeContext {
                        from_import,
                        containing_url: Some(&containing),
                    };
                    let theirs = sasso.canonicalize(url, &ctx).unwrap();
                    let theirs = theirs.as_ref().map(CanonicalUrl::as_str);
                    let ours = Target::new(&style, url)
                        .find(from_import, &mut Vec::new())
                        .ok()
                        .flatten();
                    let ours = ours.map(|path| path.to_string_lossy().into_owned());
                    let folded = ours.as_ref().map(|path| match cfg!(windows) {
                        true => path.to_lowercase(),
                        false => path.clone(),
                    });
                    assert_eq!(
                        folded.as_deref(),
                        theirs,
                        "{url}, from_import: {from_import}, with {files:?}"
                    );
                    found += usize::from(ours.is_some());
                }
            }
        }
        assert!(found > 1000, "{found}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_files_at_one_step_are_ambiguous() {
        let dir = temp("ambiguous");
        write(&dir.join("_a.scss"));
        write(&dir.join("a.sass"));
        let error = Target::new(&dir, "a")
            .find(false, &mut Vec::new())
            .unwrap_err();
        assert_eq!(
            error,
            Ambiguous(vec![dir.join("_a.scss"), dir.join("a.sass")])
        );
        let message = error.to_string();
        assert!(
            message.contains("_a.scss") && message.contains("a.sass"),
            "{message}"
        );
        // An extension tells them apart.
        let found = Target::new(&dir, "a.sass")
            .find(false, &mut Vec::new())
            .unwrap();
        assert_eq!(found, Some(dir.join("a.sass")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn looks_in_the_parent_and_the_directory_named() {
        let dir = temp("inputs");
        let mut inputs = Inputs::new();
        Target::new(&dir, "a/b").add_inputs(&mut inputs);
        assert_eq!(inputs.dirs, [dir.join("a")].into());
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        Target::new(&dir, "a/b").add_inputs(&mut inputs);
        assert_eq!(inputs.dirs, [dir.join("a"), dir.join("a").join("b")].into());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whether the file system ignores case shows only in `miscased`.
    #[test]
    fn case_matches_exactly() {
        let root = temp("Case");
        let dir = root.join("Style");
        write(&dir.join("Parts/_Button.scss"));
        write(&dir.join("Parts/_index.scss"));
        let ignores_case = dir.join("parts").is_dir();
        let find = |base: &Path, url: &str| {
            let mut miscased = Vec::new();
            let found = Target::new(base, url).find(false, &mut miscased).unwrap();
            (found, miscased)
        };
        let button = dir.join("Parts").join("_Button.scss");
        let index = dir.join("Parts").join("_index.scss");
        for (url, path) in [
            ("Parts/Button", &button),
            ("../Style/Parts/_Button.scss", &button),
            ("Parts", &index),
        ] {
            assert_eq!(find(&dir, url), (Some(path.clone()), vec![]), "{url}");
        }
        for (url, path) in [
            ("Parts/button", &button),
            ("parts/Button", &button),
            ("../style/Parts/_Button.scss", &button),
            ("PARTS", &index),
        ] {
            let miscased = ignores_case.then(|| Miscased(path.clone()));
            assert_eq!(
                find(&dir, url),
                (None, miscased.into_iter().collect()),
                "{url}"
            );
        }
        // Only what the URL gives: how the directory is spelled is not the stylesheet's doing.
        if ignores_case {
            let dir = root.join("sTYLE");
            let button = dir.join("Parts").join("_Button.scss");
            assert_eq!(find(&dir, "Parts/Button"), (Some(button), vec![]));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names_are_spelled_as_listed() {
        let root = temp("Listed");
        write(&root.join("Parts/_Button.scss"));
        let actual = root.join("Parts").join("_Button.scss");
        assert_eq!(on_disk(&actual, 2), actual);
        assert_eq!(on_disk(&root.join("parts/_BUTTON.scss"), 2), actual);
        // Only the last names are looked up, and one not listed stays as it is.
        let path = root.join("Parts").join("_button.scss");
        assert_eq!(on_disk(&path, 0), path);
        let path = root.join("Parts").join("_other.scss");
        assert_eq!(on_disk(&path, 2), path);
        let _ = std::fs::remove_dir_all(&root);
    }
}
