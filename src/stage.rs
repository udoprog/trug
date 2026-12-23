//! What build steps produce, as data, and [`stage`], which writes it into staging and holds
//! every check of one step's files against another's.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::build::{Assets, Error, Output, OutputKind, copy_dir};
use crate::dist::Place;
use crate::modules::step::ModuleRun;

/// A build step; the indexed ones count the style links, `[[module]]` entries and
/// copy-file, copy-dir and icon links in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StepId {
    Hooks,
    Metadata,
    Style(usize),
    Module(usize),
    Static(usize),
    Cargo,
    Bindgen,
    WasmOpt,
    Output,
}

impl StepId {
    /// Where its files go in [`stage`]'s order.
    fn rank(self) -> u8 {
        match self {
            StepId::Hooks | StepId::Metadata => 0,
            StepId::Style(_) => 1,
            StepId::Module(_) => 2,
            StepId::Cargo | StepId::Bindgen | StepId::WasmOpt => 3,
            StepId::Static(_) => 4,
            StepId::Output => 5,
        }
    }
}

/// The contents of one output.
#[derive(Clone, Debug)]
pub(crate) enum Blob {
    Bytes(Arc<[u8]>),
    /// A file or directory in an immutable, content-keyed cache: the wasm-bindgen output.
    Cached(PathBuf),
    /// A copy-file, copy-dir or icon source, copied again when staged.
    Source(PathBuf),
    /// Already in staging, written there by a hook; never reported.
    Staged,
}

/// One file or directory a step puts in dist.
#[derive(Clone, Debug)]
pub(crate) struct File {
    /// Relative to dist.
    pub path: PathBuf,
    pub blob: Blob,
    /// For a directory, the count in [`OutputKind::Assets`] is filled in when it is staged.
    pub kind: OutputKind,
}

/// A value a step hands to later steps or the report.
#[derive(Clone, Debug, Default)]
pub(crate) enum Value {
    #[default]
    None,
    Module(ModuleRun),
    Assets(Assets),
    Style {
        /// The stylesheet's own classes, without the ones its packages' stylesheets name.
        classes: Arc<std::collections::BTreeSet<String>>,
        /// The compiled size of a `rel="scss"` stylesheet, without its source map.
        compiled: Option<u64>,
        /// With `[style] prune`, what it dropped.
        pruned: Option<crate::prune::Pruned>,
    },
}

/// What a step produced: enough to assemble staging without running it again.
#[derive(Clone, Debug, Default)]
pub(crate) struct Outputs {
    pub files: Vec<File>,
    /// The replacement tag of each directive, by its index in the document.
    pub links: Vec<(usize, String)>,
    /// What a module included for the app's build, relative to the include dir.
    pub includes: Vec<(PathBuf, Arc<[u8]>)>,
    pub value: Value,
}

impl Outputs {
    pub fn file(mut self, path: impl Into<PathBuf>, blob: Blob, kind: OutputKind) -> Self {
        self.files.push(File {
            path: path.into(),
            blob,
            kind,
        });
        self
    }

    /// Over the files, links and value: two outputs with the same hash stage the same dist,
    /// as long as the sources and caches they point at are unchanged.
    pub fn hash(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        for file in &self.files {
            hasher.update(file.path.as_os_str().as_encoded_bytes());
            hasher.update([0]);
            hasher.update(format!("{:?}", file.kind));
            match &file.blob {
                Blob::Bytes(bytes) => {
                    hasher.update(b"b");
                    hasher.update(Sha256::digest(bytes));
                }
                Blob::Cached(path) | Blob::Source(path) => {
                    hasher.update(b"p");
                    hasher.update(path.as_os_str().as_encoded_bytes());
                }
                Blob::Staged => hasher.update(b"s"),
            }
            hasher.update([0]);
        }
        for (path, bytes) in &self.includes {
            hasher.update(b"i");
            hasher.update(path.as_os_str().as_encoded_bytes());
            hasher.update([0]);
            hasher.update(Sha256::digest(bytes));
        }
        for (at, link) in &self.links {
            hasher.update(at.to_le_bytes());
            hasher.update(link);
            hasher.update([0]);
        }
        // Debug output is stable within one binary, which is all in-memory records need.
        hasher.update(format!("{:?}", self.value));
        hasher.finalize().into()
    }
}

/// Writes every step's files into `staging`, failing before writing anything when two of them
/// collide. Hook files come first, then styles, modules, the wasm-bindgen files, statics and
/// the html, each kind in the order given:
///
/// - a module writing where an earlier step already wrote, or where another module writes;
/// - a step after the modules writing over a module's file;
/// - a copy-file link writing `index.html`, which the output step writes.
///
/// A path collides with another when either is the other or a directory above it. Any other
/// overlap is written over in order. A copied directory leaves out `dist` and its staging.
/// Returns what was written, for the report.
pub(crate) fn stage(
    steps: &[(StepId, &Outputs)],
    staging: &Path,
    dist: &Path,
) -> Result<Vec<Output>, Error> {
    let dist = Place::new(dist);
    let mut steps = steps.to_vec();
    steps.sort_by_key(|(id, _)| id.rank());
    check(&steps)?;
    let mut out = Vec::new();
    for (_, outputs) in &steps {
        for file in &outputs.files {
            if let Some(output) = in_staging(staging, write(file, staging, &dist))? {
                out.push(output);
            }
        }
    }
    Ok(out)
}

/// `result`, its error replaced by one that says so when `staging` is gone.
pub(crate) fn in_staging<T>(staging: &Path, result: Result<T, Error>) -> Result<T, Error> {
    result.map_err(|error| {
        if staging.is_dir() {
            return error;
        }
        gone(
            staging,
            "the staging directory was removed while the build ran",
        )
    })
}

fn gone(path: &Path, why: &str) -> Error {
    let error = std::io::Error::new(std::io::ErrorKind::NotFound, why);
    Error::Io(path.to_owned(), error)
}

fn check(steps: &[(StepId, &Outputs)]) -> Result<(), Error> {
    let mut written: Vec<(&Path, StepId, &Outputs)> = Vec::new();
    for &(id, outputs) in steps {
        for file in &outputs.files {
            let path = file.path.as_path();
            if let StepId::Static(_) = id
                && path == Path::new("index.html")
            {
                let from = match &file.blob {
                    Blob::Source(from) => from.display().to_string(),
                    _ => path.display().to_string(),
                };
                return Err(Error::Html(format!(
                    "rel=\"copy-file\" {from:?} would replace dist/index.html"
                )));
            }
            let overlap = |other: &Path| path.starts_with(other) || other.starts_with(path);
            if id == StepId::Output
                && path != Path::new("index.html")
                && let Some((other, ..)) = written.iter().find(|(other, ..)| overlap(other))
            {
                return Err(Error::Html(format!(
                    "`[build] not_found` writes {}, which another build step already wrote as {}",
                    path.display(),
                    other.display()
                )));
            }
            if let StepId::Module(_) = id {
                let earlier = written.iter().find(|(other, ..)| overlap(other));
                if let Some((_, other_id, other)) = earlier {
                    let name = module_name(outputs);
                    let message = match (other_id, &other.value) {
                        (StepId::Module(_), Value::Module(run)) => format!(
                            "{name} writes {}, which module {} also writes",
                            path.display(),
                            run.name
                        ),
                        _ => format!(
                            "{name} writes {}, which another build step already wrote",
                            path.display()
                        ),
                    };
                    return Err(modules_error(message));
                }
            } else if let Some((module, ..)) = written.iter().find(|(other, other_id, _)| {
                matches!(other_id, StepId::Module(_)) && overlap(other)
            }) {
                return Err(modules_error(format!(
                    "a module writes {}, which the output step also writes as {}",
                    module.display(),
                    path.display()
                )));
            }
            written.push((path, id, outputs));
        }
    }
    Ok(())
}

/// The include set of every module's outputs, by path, failing when two of them include the
/// same path or one a directory above the other's.
pub(crate) fn include_set<'a>(
    steps: impl IntoIterator<Item = &'a Outputs>,
) -> Result<BTreeMap<PathBuf, Arc<[u8]>>, Error> {
    let mut set = BTreeMap::new();
    let mut by: Vec<(&Path, &Outputs)> = Vec::new();
    for outputs in steps {
        for (path, bytes) in &outputs.includes {
            let overlap = |other: &Path| path.starts_with(other) || other.starts_with(path);
            if let Some((_, other)) = by.iter().find(|(other, _)| overlap(other)) {
                return Err(modules_error(format!(
                    "{} includes {}, which module {} also includes",
                    module_name(outputs),
                    path.display(),
                    module_name(other)
                )));
            }
            by.push((path, outputs));
            set.insert(path.clone(), bytes.clone());
        }
    }
    Ok(set)
}

/// Makes `dir` hold exactly `set`: files whose bytes are unchanged are left alone, so their
/// modification time stays and a build script's `rerun-if-changed` does not fire, and files
/// no longer in the set are removed. Returns the set's hash, for the cargo step's key.
pub(crate) fn stage_includes(
    set: &BTreeMap<PathBuf, Arc<[u8]>>,
    dir: &Path,
) -> Result<[u8; 32], Error> {
    std::fs::create_dir_all(dir).map_err(|e| Error::Io(dir.to_owned(), e))?;
    for stale in files_under(dir)? {
        if !set.contains_key(&stale) {
            let path = dir.join(&stale);
            std::fs::remove_file(&path).map_err(|e| Error::Io(path, e))?;
        }
    }
    let mut hasher = Sha256::new();
    for (path, bytes) in set {
        hasher.update(path.as_os_str().as_encoded_bytes());
        hasher.update([0]);
        hasher.update(Sha256::digest(bytes));
        let to = dir.join(path);
        if std::fs::read(&to).is_ok_and(|old| *old == **bytes) {
            continue;
        }
        if to.is_dir() {
            std::fs::remove_dir_all(&to).map_err(|e| Error::Io(to.clone(), e))?;
        }
        create_parent(&to)?;
        std::fs::write(&to, bytes).map_err(|e| Error::Io(to, e))?;
    }
    Ok(hasher.finalize().into())
}

fn module_name(outputs: &Outputs) -> &str {
    match &outputs.value {
        Value::Module(run) => &run.name,
        _ => "a module",
    }
}

fn modules_error(message: String) -> Error {
    Error::Modules(crate::modules::Error::Config(message))
}

fn write(file: &File, staging: &Path, dist: &Place) -> Result<Option<Output>, Error> {
    let to = staging.join(&file.path);
    let from = match &file.blob {
        Blob::Staged if to.symlink_metadata().is_ok() => return Ok(None),
        Blob::Staged => {
            return Err(gone(&to, "a hook wrote it, but it is no longer in staging"));
        }
        Blob::Bytes(bytes) => {
            create_parent_in(staging, &file.path)?;
            std::fs::write(&to, bytes).map_err(|e| Error::Io(to, e))?;
            return Ok(Some(Output {
                kind: file.kind,
                path: file.path.clone(),
                size: bytes.len() as u64,
            }));
        }
        Blob::Cached(from) | Blob::Source(from) => from,
    };
    let (kind, size) = if let OutputKind::Assets(_) = file.kind {
        create_parent_in(staging, &file.path)?;
        let (count, size) = copy_dir(from, &to, dist)?;
        (OutputKind::Assets(count), size)
    } else {
        create_parent_in(staging, &file.path)?;
        let size = std::fs::copy(from, &to).map_err(|e| Error::Io(from.clone(), e))?;
        (file.kind, size)
    };
    Ok(Some(Output {
        kind,
        path: file.path.clone(),
        size,
    }))
}

/// Creates the directories above `path` below `staging`, never `staging` itself: made again, it
/// would lack what was in it.
pub(crate) fn create_parent_in(staging: &Path, path: &Path) -> Result<(), Error> {
    let mut at = staging.to_owned();
    for name in path.parent().into_iter().flat_map(Path::components) {
        at.push(name);
        create_dir(&at)?;
    }
    Ok(())
}

/// Creates the directory `path` unless it exists, but none above it.
pub(crate) fn create_dir(path: &Path) -> Result<(), Error> {
    match std::fs::create_dir(path) {
        Err(error) if !path.is_dir() => Err(Error::Io(path.to_owned(), error)),
        _ => Ok(()),
    }
}

fn create_parent(to: &Path) -> Result<(), Error> {
    match to.parent() {
        Some(parent) => {
            std::fs::create_dir_all(parent).map_err(|e| Error::Io(parent.to_owned(), e))
        }
        None => Ok(()),
    }
}

/// The paths of the files under `dir`, relative to it, in order.
pub(crate) fn files_under(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut out = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(rel) = pending.pop() {
        let at = dir.join(&rel);
        let entries = std::fs::read_dir(&at).map_err(|e| Error::Io(at.clone(), e))?;
        for entry in entries {
            let entry = entry.map_err(|e| Error::Io(at.clone(), e))?;
            let path = rel.join(entry.file_name());
            if entry.path().is_dir() {
                pending.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(path: &str, kind: OutputKind) -> File {
        File {
            path: path.into(),
            blob: Blob::Bytes(Arc::from(&b"x"[..])),
            kind,
        }
    }

    fn module(name: &str, files: &[&str]) -> Outputs {
        Outputs {
            files: files.iter().map(|f| bytes(f, OutputKind::Module)).collect(),
            value: Value::Module(ModuleRun {
                name: name.into(),
                ..ModuleRun::default()
            }),
            ..Outputs::default()
        }
    }

    fn of(files: Vec<File>) -> Outputs {
        Outputs {
            files,
            ..Outputs::default()
        }
    }

    fn error(steps: &[(StepId, &Outputs)]) -> String {
        check(steps).unwrap_err().to_string()
    }

    #[test]
    fn collisions() {
        let hooks = of(vec![File {
            path: "gen/a.txt".into(),
            blob: Blob::Staged,
            kind: OutputKind::File,
        }]);
        let style = of(vec![bytes("main-1.css", OutputKind::Style)]);
        let a = module("a", &["a/one.json", "shared.json"]);
        let b = module("b", &["shared.json"]);
        let html = of(vec![bytes("index.html", OutputKind::Html)]);
        let snippets = of(vec![File {
            path: "snippets".into(),
            blob: Blob::Cached("/cache/snippets".into()),
            kind: OutputKind::Assets(0),
        }]);

        // Steps that touch nothing of each other's.
        check(&[
            (StepId::Hooks, &hooks),
            (StepId::Style(0), &style),
            (StepId::Module(0), &a),
            (StepId::Output, &html),
        ])
        .unwrap();

        // Module vs module.
        assert_eq!(
            error(&[(StepId::Module(0), &a), (StepId::Module(1), &b)]),
            "[[module]]: b writes shared.json, which module a also writes"
        );
        let nested = module("c", &["a"]);
        assert_eq!(
            error(&[(StepId::Module(0), &a), (StepId::Module(1), &nested)]),
            "[[module]]: c writes a, which module a also writes"
        );

        // A module over an earlier step's file, a hook's included.
        let over_style = module("c", &["main-1.css"]);
        assert_eq!(
            error(&[(StepId::Style(0), &style), (StepId::Module(0), &over_style)]),
            "[[module]]: c writes main-1.css, which another build step already wrote"
        );
        let over_hook = module("c", &["gen"]);
        assert_eq!(
            error(&[(StepId::Hooks, &hooks), (StepId::Module(0), &over_hook)]),
            "[[module]]: c writes gen, which another build step already wrote"
        );

        // A later step over a module's file, a directory above it included.
        let index = module("c", &["index.html"]);
        assert_eq!(
            error(&[(StepId::Module(0), &index), (StepId::Output, &html)]),
            "[[module]]: a module writes index.html, which the output step also writes as index.html"
        );
        let in_snippets = module("c", &["snippets/x.js"]);
        assert_eq!(
            error(&[
                (StepId::Module(0), &in_snippets),
                (StepId::WasmOpt, &snippets)
            ]),
            "[[module]]: a module writes snippets/x.js, which the output step also writes as snippets"
        );

        // copy-file onto index.html, whether or not anything else writes it.
        let copy = of(vec![File {
            path: "index.html".into(),
            blob: Blob::Source("/app/index.html".into()),
            kind: OutputKind::File,
        }]);
        assert_eq!(
            error(&[(StepId::Static(0), &copy)]),
            "rel=\"copy-file\" \"/app/index.html\" would replace dist/index.html"
        );

        // Other overlaps are written over in order, as a static over a hook's file.
        let over = of(vec![File {
            path: "gen/a.txt".into(),
            blob: Blob::Source("/app/a.txt".into()),
            kind: OutputKind::File,
        }]);
        check(&[(StepId::Hooks, &hooks), (StepId::Static(0), &over)]).unwrap();
    }

    #[test]
    fn stages_in_order_and_reports_all_but_hook_files() {
        let tmp = std::env::temp_dir().join(format!("trug-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("src/dir/sub")).unwrap();
        std::fs::create_dir_all(tmp.join("out")).unwrap();
        std::fs::write(tmp.join("src/file.txt"), "file").unwrap();
        std::fs::write(tmp.join("src/dir/a"), "a").unwrap();
        std::fs::write(tmp.join("src/dir/sub/b"), "bb").unwrap();
        std::fs::write(tmp.join("out/hook.txt"), "hook").unwrap();
        let hooks = of(vec![File {
            path: "hook.txt".into(),
            blob: Blob::Staged,
            kind: OutputKind::File,
        }]);
        let statics = of(vec![
            File {
                path: "nested/file.txt".into(),
                blob: Blob::Source(tmp.join("src/file.txt")),
                kind: OutputKind::File,
            },
            File {
                path: "assets".into(),
                blob: Blob::Source(tmp.join("src/dir")),
                kind: OutputKind::Assets(0),
            },
        ]);
        let html = of(vec![bytes("index.html", OutputKind::Html)]);
        let written = stage(
            &[
                (StepId::Hooks, &hooks),
                (StepId::Static(0), &statics),
                (StepId::Output, &html),
            ],
            &tmp.join("out"),
            &tmp.join("dist"),
        )
        .unwrap();
        let kinds: Vec<_> = written.iter().map(|o| (o.kind, o.size)).collect();
        assert_eq!(
            kinds,
            [
                (OutputKind::File, 4),
                (OutputKind::Assets(2), 3),
                (OutputKind::Html, 1)
            ]
        );
        assert_eq!(
            files_under(&tmp.join("out")).unwrap(),
            [
                PathBuf::from("assets/a"),
                "assets/sub/b".into(),
                "hook.txt".into(),
                "index.html".into(),
                "nested/file.txt".into()
            ]
        );
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn staging_removed_under_a_build_is_an_error() {
        let tmp = std::env::temp_dir().join(format!("trug-stage-gone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("src/sub")).unwrap();
        std::fs::write(tmp.join("src/sub/a"), "a").unwrap();
        let out = tmp.join("out");
        let dir = File {
            path: "nested/assets".into(),
            blob: Blob::Source(tmp.join("src")),
            kind: OutputKind::Assets(0),
        };
        let staged = File {
            path: "hook.txt".into(),
            blob: Blob::Staged,
            kind: OutputKind::File,
        };
        for file in [
            bytes("a.css", OutputKind::Style),
            bytes("nested/a.css", OutputKind::Style),
            dir,
            staged.clone(),
        ] {
            let error = stage(&[(StepId::Hooks, &of(vec![file]))], &out, &tmp).unwrap_err();
            let error = error.to_string();
            assert!(error.contains("staging directory was removed"), "{error}");
            assert!(!out.exists());
        }
        // Made again by something else, it lacks what the hook wrote.
        std::fs::create_dir(&out).unwrap();
        let error = stage(&[(StepId::Hooks, &of(vec![staged]))], &out, &tmp).unwrap_err();
        assert!(
            error.to_string().contains("no longer in staging"),
            "{error}"
        );
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn hashes_follow_contents() {
        let a = of(vec![bytes("a.css", OutputKind::Style)]);
        let mut b = a.clone();
        assert_eq!(a.hash(), b.hash());
        b.links.push((0, "<link>".into()));
        assert_ne!(a.hash(), b.hash());
        let c = of(vec![File {
            path: "a.css".into(),
            blob: Blob::Bytes(Arc::from(&b"y"[..])),
            kind: OutputKind::Style,
        }]);
        assert_ne!(a.hash(), c.hash());
    }

    fn includer(name: &str, includes: &[(&str, &str)]) -> Outputs {
        Outputs {
            includes: includes
                .iter()
                .map(|(path, data)| (PathBuf::from(path), Arc::from(data.as_bytes())))
                .collect(),
            ..module(name, &[])
        }
    }

    #[test]
    fn includes_from_two_modules_must_not_collide() {
        let a = includer("a", &[("manual.json", "1"), ("x/y", "2")]);
        let b = includer("b", &[("other.json", "3")]);
        let set = include_set([&a, &b]).unwrap();
        assert_eq!(set.len(), 3);
        for (clash, path) in [
            ("manual.json", "manual.json"),
            ("x", "x"),
            ("x/y/z", "x/y/z"),
        ] {
            let c = includer("c", &[(clash, "4")]);
            assert_eq!(
                include_set([&a, &c]).unwrap_err().to_string(),
                format!("[[module]]: c includes {path}, which module a also includes")
            );
        }
        // An include and a dist file are apart, and the include changes the hash.
        let d = Outputs {
            files: vec![bytes("manual.json", OutputKind::Module)],
            ..module("d", &[])
        };
        assert_eq!(include_set([&a, &d]).unwrap().len(), 2);
        assert_ne!(d.hash(), includer("d", &[("manual.json", "1")]).hash());
        assert_ne!(
            a.hash(),
            includer("a", &[("manual.json", "9"), ("x/y", "2")]).hash()
        );
    }

    #[test]
    fn stages_exactly_the_include_set() {
        let tmp = std::env::temp_dir().join(format!("trug-stage-includes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let dir = tmp.join("include");
        let a = includer("a", &[("manual.json", "1"), ("x/y", "2")]);
        let first = stage_includes(&include_set([&a]).unwrap(), &dir).unwrap();
        assert_eq!(std::fs::read(dir.join("x/y")).unwrap(), b"2");
        let time = std::fs::metadata(dir.join("manual.json"))
            .unwrap()
            .modified()
            .unwrap();

        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(
            stage_includes(&include_set([&a]).unwrap(), &dir).unwrap(),
            first
        );
        assert_eq!(
            std::fs::metadata(dir.join("manual.json"))
                .unwrap()
                .modified()
                .unwrap(),
            time
        );

        let b = includer("a", &[("manual.json", "changed"), ("x", "file now")]);
        let second = stage_includes(&include_set([&b]).unwrap(), &dir).unwrap();
        assert_ne!(first, second);
        assert_eq!(
            files_under(&dir).unwrap(),
            [PathBuf::from("manual.json"), "x".into()]
        );
        assert_eq!(std::fs::read(dir.join("manual.json")).unwrap(), b"changed");

        let empty = stage_includes(&BTreeMap::new(), &dir).unwrap();
        assert_ne!(empty, second);
        assert!(files_under(&dir).unwrap().is_empty());
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
