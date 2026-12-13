//! A sasso importer that adds `pkg:<crate>` URLs to the file system's.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

use sasso::{
    CanonicalUrl, CanonicalizeContext, FsImporter, Importer, ImporterError, ImporterResult, Syntax,
};

use crate::inputs::Inputs;
use crate::packages::{Packages, StylePackage, Unresolved};

const SCHEME: &str = "pkg:";
const FEATURES: &str = "features";

/// Resolves, in order:
///
/// - `pkg:<crate>`: the package's entry stylesheet;
/// - `pkg:<crate>/features`: a generated module with the package's enabled
///   features (`$features`, `enabled($name)`), its `$name` and `$version`;
/// - `pkg:<crate>/<path>`: a stylesheet in the package's style directory,
///   resolved as Sass resolves files (partials, index files);
/// - anything else: relative to the containing file, then the load paths.
///
/// `<crate>` names the package [`Packages::resolve`] picks for the containing file: from
/// inside a package, the version it depends on.
///
/// Package files are keyed by their path, so a file reached both as
/// `pkg:<crate>/x` and relatively from inside the package loads once. A file
/// gated on a feature this build leaves off loads as an empty stylesheet,
/// whichever route reaches it.
///
/// It records what it read and the directories it resolved URLs in; see
/// [`PackageImporter::inputs`].
pub struct PackageImporter {
    packages: Packages,
    gated_off: HashSet<String>,
    load_paths: Vec<PathBuf>,
    fs: FsImporter,
    inputs: RefCell<Inputs>,
    /// Whether there is a Cargo project; without one a `pkg:` URL is an error saying so.
    cargo: bool,
    /// The app's package id, whose stylesheets are not a library's.
    app: Option<String>,
    /// The classes the libraries' stylesheets loaded so far spell out.
    library_classes: RefCell<BTreeSet<String>>,
    /// The classes the other stylesheets loaded so far spell out.
    app_classes: RefCell<BTreeSet<String>>,
}

impl PackageImporter {
    pub fn new(packages: Packages, load_paths: Vec<PathBuf>) -> Self {
        let gated_off = packages
            .iter()
            .flat_map(|package| {
                package
                    .gate
                    .iter()
                    .filter(|(_, feature)| !package.features.contains(*feature))
                    .map(|(path, _)| path.to_string_lossy().into_owned())
            })
            .collect();
        Self {
            packages,
            gated_off,
            fs: FsImporter::new(load_paths.clone()),
            load_paths,
            inputs: RefCell::new(Inputs::new()),
            cargo: true,
            app: None,
            library_classes: RefCell::new(BTreeSet::new()),
            app_classes: RefCell::new(BTreeSet::new()),
        }
    }

    /// Counts the stylesheets of the package with id `app` as the app's own in
    /// [`PackageImporter::library_classes`]. By id, so another version of the app's crate
    /// in the graph still counts as a library.
    pub fn with_app(mut self, app: Option<&str>) -> Self {
        self.app = app.map(str::to_owned);
        self
    }

    /// The library classes of the stylesheets loaded so far from a package's style directory,
    /// the app's own package excepted: a package's class module when it declares one (see
    /// [`crate::class_module`]), else the classes its loaded stylesheets spell out as `.name`
    /// (see [`crate::classes::sass_classes`]).
    pub fn library_classes(&self) -> BTreeSet<String> {
        self.library_classes.borrow().clone()
    }

    /// The classes the stylesheets loaded so far that are no library's spell out as `.name`
    /// (see [`crate::classes::sass_classes`]); the entry file, which the compiler reads
    /// itself, is not among them.
    pub fn app_classes(&self) -> BTreeSet<String> {
        self.app_classes.borrow().clone()
    }

    /// The package other than the app whose style directory holds `path`.
    fn library(&self, path: &Path) -> Option<&StylePackage> {
        self.packages
            .containing(path)
            .filter(|package| Some(&package.id) != self.app.as_ref())
    }

    /// Adds the classes of `path`, read as `text` (`None` to read it), to the library classes
    /// when it is a library's stylesheet, else to the app's.
    fn add_library_classes(&self, path: &Path, text: Option<&str>) {
        let Some(package) = self.library(path) else {
            if let Some(text) = text {
                crate::classes::sass_classes(text, &mut self.app_classes.borrow_mut());
            }
            return;
        };
        let mut classes = self.library_classes.borrow_mut();
        if let Some(module) = &package.classes {
            classes.extend(module.classes());
            return;
        }
        match text {
            Some(text) => crate::classes::sass_classes(text, &mut classes),
            None => {
                if let Ok(text) = std::fs::read_to_string(path) {
                    crate::classes::sass_classes(&text, &mut classes);
                }
            }
        }
    }

    /// An importer for a page without a Cargo project: plain files only.
    pub fn without_cargo(load_paths: Vec<PathBuf>) -> Self {
        Self {
            cargo: false,
            ..Self::new(Packages::default(), load_paths)
        }
    }

    /// Every file loaded so far, and every directory a URL was resolved in: where a new file
    /// could change what a URL resolves to. The entry file, which the compiler reads itself,
    /// is not among them.
    pub fn inputs(&self) -> Inputs {
        self.inputs.borrow().clone()
    }

    /// Resolves `url` on the file system, recording the directories tried: the containing
    /// file's, then each load path's, up to the one that has it.
    fn fs_canonicalize(
        &self,
        url: &str,
        ctx: &CanonicalizeContext<'_>,
    ) -> Result<Option<CanonicalUrl>, ImporterError> {
        let found = self.fs.canonicalize(url, ctx)?;
        let containing = ctx
            .containing_url
            .and_then(|c| Path::new(c.as_str()).parent())
            .map(Path::to_owned)
            .unwrap_or_default();
        let found_in = found
            .as_ref()
            .and_then(|f| Path::new(f.as_str()).parent())
            .map(Path::to_owned);
        let mut inputs = self.inputs.borrow_mut();
        for base in std::iter::once(&containing).chain(&self.load_paths) {
            let Ok(path) = std::path::absolute(base.join(url)) else {
                continue;
            };
            let path = crate::inputs::normalize(&path);
            // A URL names a file in its parent, or a directory with an index file.
            let dir = path.parent().map(Path::to_owned);
            if path.is_dir() {
                inputs.dirs.insert(path);
            }
            if let Some(dir) = dir {
                let done = found_in
                    .as_ref()
                    .is_some_and(|found| crate::inputs::path_eq(found, &dir));
                inputs.dirs.insert(dir);
                if done {
                    break;
                }
            }
        }
        Ok(found)
    }

    /// The package `pkg:<name>` names in the file at `containing`.
    fn package(
        &self,
        name: &str,
        containing: Option<&CanonicalUrl>,
    ) -> Result<&StylePackage, ImporterError> {
        if !self.cargo {
            return Err(ImporterError {
                message: format!(
                    "{SCHEME}{name}: there is no Cargo.toml, so {SCHEME} URLs are unavailable"
                ),
            });
        }
        let from = containing.and_then(|url| self.packages.containing(Path::new(url.as_str())));
        self.packages
            .resolve(name, from)
            .map_err(|error| ImporterError {
                message: match error {
                    Unresolved::Missing(_) => {
                        let known = self.packages.names().collect::<Vec<_>>();
                        if known.is_empty() {
                            format!(
                                "no package named {name} ships styles (none in this build does)"
                            )
                        } else {
                            format!(
                                "no package named {name} ships styles; these do: {}",
                                known.join(", ")
                            )
                        }
                    }
                    error @ Unresolved::Ambiguous { .. } => error.to_string(),
                },
            })
    }

    fn in_package(
        &self,
        path: &Path,
        ctx: &CanonicalizeContext<'_>,
    ) -> Result<Option<CanonicalUrl>, ImporterError> {
        let ctx = CanonicalizeContext {
            from_import: ctx.from_import,
            containing_url: None,
        };
        self.fs_canonicalize(&path.to_string_lossy(), &ctx)
    }
}

impl Importer for PackageImporter {
    fn canonicalize(
        &self,
        url: &str,
        ctx: &CanonicalizeContext<'_>,
    ) -> Result<Option<CanonicalUrl>, ImporterError> {
        let Some(rest) = url.strip_prefix(SCHEME) else {
            return self.fs_canonicalize(url, ctx);
        };
        let (name, path) = match rest.split_once('/') {
            Some((name, path)) => (name, Some(path)),
            None => (rest, None),
        };
        let package = self.package(name, ctx.containing_url)?;
        match path {
            None => self.in_package(&package.entry, ctx),
            Some(FEATURES) => Ok(Some(CanonicalUrl::new(format!(
                "{SCHEME}{}@{}/{FEATURES}",
                package.name, package.version
            )))),
            Some(path) if path.starts_with('/') || path.split('/').any(|part| part == "..") => {
                Err(ImporterError {
                    message: format!("{url}: a package path stays inside the package"),
                })
            }
            Some(path) => match self.in_package(&package.dir.join(path), ctx)? {
                Some(found) => Ok(Some(found)),
                None => Err(ImporterError {
                    message: format!("{url}: no such stylesheet in {}", package.dir.display()),
                }),
            },
        }
    }

    fn load(&self, canonical: &CanonicalUrl) -> Result<Option<ImporterResult>, ImporterError> {
        if self.gated_off.contains(canonical.as_str()) {
            // Its classes are still a library's, should the app style them itself.
            let path = Path::new(canonical.as_str());
            if self.library(path).is_some() {
                self.inputs.borrow_mut().files.insert(path.to_owned());
                self.add_library_classes(path, None);
            }
            return Ok(Some(ImporterResult {
                contents: String::new(),
                syntax: Syntax::Scss,
                source_map_url: None,
            }));
        }
        let Some(rest) = canonical.as_str().strip_prefix(SCHEME) else {
            let path = PathBuf::from(canonical.as_str());
            self.inputs.borrow_mut().files.insert(path.clone());
            let loaded = self.fs.load(canonical)?;
            if let Some(loaded) = &loaded {
                self.add_library_classes(&path, Some(&loaded.contents));
            }
            return Ok(loaded);
        };
        let Some((name, FEATURES)) = rest.split_once('/') else {
            return Ok(None);
        };
        let Some(package) = name
            .split_once('@')
            .and_then(|(name, version)| self.packages.find(name, version))
        else {
            return Ok(None);
        };
        Ok(Some(ImporterResult {
            contents: features_module(package),
            syntax: Syntax::Scss,
            source_map_url: None,
        }))
    }
}

/// The `pkg:<crate>/features` module.
pub fn features_module(package: &StylePackage) -> String {
    let mut out = String::from("@use \"sass:map\";\n");
    let _ = writeln!(out, "$name: {};", quote(&package.name));
    let _ = writeln!(out, "$version: {};", quote(&package.version));
    let entries = package
        .features
        .iter()
        .map(|feature| format!("{}: true", quote(feature)))
        .collect::<Vec<_>>();
    let _ = writeln!(out, "$features: ({});", entries.join(", "));
    out.push_str("@function enabled($feature) {\n  @return map.has-key($features, $feature);\n}\n");
    out
}

fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len().saturating_add(2));
    out.push('"');
    for c in value.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
