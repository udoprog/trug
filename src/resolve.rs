//! Which stylesheet a Sass URL names on the file system, by dart-sass's rules.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Component, Path, PathBuf};

use terrarium_core::Filesystem;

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
    pub(crate) fn add_inputs(&self, fs: &Filesystem, inputs: &mut Inputs) {
        if fs.is_dir(&self.path) {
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
        fs: &Filesystem,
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
                    if !fs.is_file(&path) {
                        continue;
                    }
                    match on_disk(fs, &path, names) {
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
fn on_disk(fs: &Filesystem, path: &Path, names: usize) -> PathBuf {
    let given = path.components().count().saturating_sub(names);
    let mut actual = PathBuf::new();
    for (n, component) in path.components().enumerate() {
        let name = component.as_os_str();
        let listed = (n >= given).then(|| listed(fs, &actual, name)).flatten();
        actual.push(listed.as_deref().unwrap_or(name));
    }
    actual
}

/// The entry of `dir` that is `name` in another case; none when `name` itself is listed.
fn listed(fs: &Filesystem, dir: &Path, name: &OsStr) -> Option<OsString> {
    let folded = name.to_string_lossy().to_lowercase();
    let mut other = None;
    for entry in fs.read_dir(dir).ok()?.flatten() {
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

    fn temp(fs: &Filesystem, name: &str) -> PathBuf {
        crate::testing::temp(fs, name)
    }

    fn write(fs: &Filesystem, path: &Path) {
        fs.create_dir_all(path.parent().unwrap()).unwrap();
        fs.write(path, "").unwrap();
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
    /// It spells the whole path as Windows lists it, where a temporary directory may be given
    /// by its short name, and finds nothing where a URL is ambiguous.
    #[test]
    fn finds_what_sasso_finds() {
        // Sasso only knows this machine's files.
        let fs = &Filesystem::from(terrarium::Real::new());
        let root = std::env::temp_dir().join(format!("trug-resolve-{}", std::process::id()));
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
        let listed = |path: &str| match cfg!(windows) {
            true => fs.canonicalize(path).unwrap().display().to_string(),
            false => path.to_owned(),
        };
        let mut found = 0;
        for files in layouts {
            let _ = fs.remove_dir_all(&root);
            fs.create_dir_all(&style).unwrap();
            for file in &files {
                write(fs, &normalize(&style.join(file)));
            }
            for url in urls {
                for from_import in [false, true] {
                    let ctx = CanonicalizeContext {
                        from_import,
                        containing_url: Some(&containing),
                    };
                    let theirs = sasso.canonicalize(url, &ctx).unwrap();
                    let theirs = theirs.map(|url| listed(url.as_str()));
                    let ours = Target::new(&style, url)
                        .find(fs, from_import, &mut Vec::new())
                        .ok()
                        .flatten()
                        .map(|path| listed(&path.to_string_lossy()));
                    assert_eq!(
                        ours, theirs,
                        "{url}, from_import: {from_import}, with {files:?}"
                    );
                    found += usize::from(ours.is_some());
                }
            }
        }
        fs.remove_dir_all(&root).unwrap();
        assert!(found > 1000, "{found}");
    }

    #[test]
    fn two_files_at_one_step_are_ambiguous() {
        let fs = &crate::testing::memory();
        let dir = temp(fs, "ambiguous");
        write(fs, &dir.join("_a.scss"));
        write(fs, &dir.join("a.sass"));
        let error = Target::new(&dir, "a")
            .find(fs, false, &mut Vec::new())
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
            .find(fs, false, &mut Vec::new())
            .unwrap();
        assert_eq!(found, Some(dir.join("a.sass")));
    }

    #[test]
    fn looks_in_the_parent_and_the_directory_named() {
        let fs = &crate::testing::memory();
        let dir = temp(fs, "inputs");
        let mut inputs = Inputs::new();
        Target::new(&dir, "a/b").add_inputs(fs, &mut inputs);
        assert_eq!(inputs.dirs, [dir.join("a")].into());
        fs.create_dir_all(dir.join("a/b")).unwrap();
        Target::new(&dir, "a/b").add_inputs(fs, &mut inputs);
        assert_eq!(inputs.dirs, [dir.join("a"), dir.join("a").join("b")].into());
    }

    /// Whether the file system ignores case shows only in `miscased`.
    #[test]
    fn case_matches_exactly() {
        crate::testing::on_each("Case", matches_case);
    }

    fn matches_case(fs: &Filesystem, root: PathBuf) {
        let dir = root.join("Style");
        write(fs, &dir.join("Parts/_Button.scss"));
        write(fs, &dir.join("Parts/_index.scss"));
        let ignores_case = fs.is_dir(dir.join("parts"));
        let find = |base: &Path, url: &str| {
            let mut miscased = Vec::new();
            let found = Target::new(base, url)
                .find(fs, false, &mut miscased)
                .unwrap();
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
    }

    #[test]
    fn names_are_spelled_as_listed() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "Listed");
        write(fs, &root.join("Parts/_Button.scss"));
        let actual = root.join("Parts").join("_Button.scss");
        assert_eq!(on_disk(fs, &actual, 2), actual);
        assert_eq!(on_disk(fs, &root.join("parts/_BUTTON.scss"), 2), actual);
        // Only the last names are looked up, and one not listed stays as it is.
        let path = root.join("Parts").join("_button.scss");
        assert_eq!(on_disk(fs, &path, 0), path);
        let path = root.join("Parts").join("_other.scss");
        assert_eq!(on_disk(fs, &path, 2), path);
    }
}
