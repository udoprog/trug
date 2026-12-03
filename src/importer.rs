//! A sasso importer that adds `pkg:<crate>` URLs to the file system's.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

use sasso::{
    CanonicalUrl, CanonicalizeContext, FsImporter, Importer, ImporterError, ImporterResult, Syntax,
};

use crate::inputs::Inputs;
use crate::packages::{StylePackage, normalize};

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
/// Package files are keyed by their path, so a file reached both as
/// `pkg:<crate>/x` and relatively from inside the package loads once. A file
/// gated on a feature this build leaves off loads as an empty stylesheet,
/// whichever route reaches it.
///
/// It records what it read and the directories it resolved URLs in; see
/// [`PackageImporter::inputs`].
pub struct PackageImporter {
    packages: BTreeMap<String, StylePackage>,
    gated_off: HashSet<String>,
    load_paths: Vec<PathBuf>,
    fs: FsImporter,
    inputs: RefCell<Inputs>,
    /// Whether there is a Cargo project; without one a `pkg:` URL is an error saying so.
    cargo: bool,
}

impl PackageImporter {
    pub fn new(packages: impl IntoIterator<Item = StylePackage>, load_paths: Vec<PathBuf>) -> Self {
        let packages: BTreeMap<_, _> = packages
            .into_iter()
            .map(|package| (package.name.clone(), package))
            .collect();
        let gated_off = packages
            .values()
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
        }
    }

    /// An importer for a page without a Cargo project: plain files only.
    pub fn without_cargo(load_paths: Vec<PathBuf>) -> Self {
        Self {
            cargo: false,
            ..Self::new([], load_paths)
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
                let done = found_in.as_ref() == Some(&dir);
                inputs.dirs.insert(dir);
                if done {
                    break;
                }
            }
        }
        Ok(found)
    }

    fn package(&self, name: &str) -> Result<&StylePackage, ImporterError> {
        if !self.cargo {
            return Err(ImporterError {
                message: format!(
                    "{SCHEME}{name}: there is no Cargo.toml, so {SCHEME} URLs are unavailable"
                ),
            });
        }
        self.packages.get(&normalize(name)).ok_or_else(|| {
            let known = self.packages.keys().cloned().collect::<Vec<_>>();
            ImporterError {
                message: if known.is_empty() {
                    format!("no package named {name} ships styles (none in this build does)")
                } else {
                    format!(
                        "no package named {name} ships styles; these do: {}",
                        known.join(", ")
                    )
                },
            }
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
        let package = self.package(name)?;
        match path {
            None => self.in_package(&package.entry, ctx),
            Some(FEATURES) => Ok(Some(CanonicalUrl::new(format!(
                "{SCHEME}{}/{FEATURES}",
                package.name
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
            return Ok(Some(ImporterResult {
                contents: String::new(),
                syntax: Syntax::Scss,
                source_map_url: None,
            }));
        }
        let Some(rest) = canonical.as_str().strip_prefix(SCHEME) else {
            self.inputs
                .borrow_mut()
                .files
                .insert(PathBuf::from(canonical.as_str()));
            return self.fs.load(canonical);
        };
        let Some((name, FEATURES)) = rest.split_once('/') else {
            return Ok(None);
        };
        Ok(Some(ImporterResult {
            contents: features_module(self.package(name)?),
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
