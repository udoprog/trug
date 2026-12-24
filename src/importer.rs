//! A sasso importer that adds `pkg:<crate>` URLs to the file system's.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

use sasso::{CanonicalUrl, CanonicalizeContext, Importer, ImporterError, ImporterResult, Syntax};

use terrarium::{Filesystem, Real};

use crate::inputs::Inputs;
use crate::packages::{Packages, StylePackage, Unresolved};
use crate::resolve::Target;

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
/// Upper and lower case match exactly, also where the file system ignores case.
///
/// Files are keyed by their path, so one reached both as `pkg:<crate>/x` and
/// relatively from inside the package loads once. The path is spelled as the URLs
/// leading to it spell it, on every platform, so it compares with the paths cargo
/// and the rest of trug use. A file gated on a feature this build leaves off loads
/// as an empty stylesheet, whichever route reaches it.
///
/// It records what it read and the directories it resolved URLs in; see
/// [`PackageImporter::inputs`].
pub struct PackageImporter {
    pub(crate) fs: Filesystem,
    packages: Packages,
    gated_off: HashSet<String>,
    load_paths: Vec<PathBuf>,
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
            fs: Real.into(),
            packages,
            gated_off,
            load_paths,
            inputs: RefCell::new(Inputs::new()),
            cargo: true,
            app: None,
            library_classes: RefCell::new(BTreeSet::new()),
            app_classes: RefCell::new(BTreeSet::new()),
        }
    }

    /// Loads stylesheets from `fs` instead of the machine's own filesystem.
    pub fn with_filesystem(mut self, fs: &Filesystem) -> Self {
        self.fs = fs.clone();
        self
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
    /// [`crate::class_module`]), else the classes its loaded stylesheets spell out (see
    /// [`crate::classes::sass_classes`]).
    pub fn library_classes(&self) -> BTreeSet<String> {
        self.library_classes.borrow().clone()
    }

    /// The classes the stylesheets loaded so far that are no library's spell out (see
    /// [`crate::classes::sass_classes`]); the entry file, which the compiler reads itself, is
    /// not among them.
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
                if let Ok(text) = self.fs.read_to_string(path) {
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

    /// The file `url` names in the first of `bases` that has it, recording the directories
    /// tried.
    fn find<'a>(
        &self,
        bases: impl IntoIterator<Item = &'a Path>,
        url: &str,
        from_import: bool,
    ) -> Result<Option<CanonicalUrl>, ImporterError> {
        let mut miscased = Vec::new();
        for base in bases {
            let target = Target::new(base, url);
            target.add_inputs(&self.fs, &mut self.inputs.borrow_mut());
            let found = target
                .find(&self.fs, from_import, &mut miscased)
                .map_err(|error| ImporterError {
                    message: error.to_string(),
                })?;
            if let Some(path) = found {
                return Ok(Some(CanonicalUrl::new(path.to_string_lossy())));
            }
        }
        match miscased.first() {
            Some(miscased) => Err(ImporterError {
                message: format!("{url}: {miscased}"),
            }),
            None => Ok(None),
        }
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
}

impl Importer for PackageImporter {
    fn canonicalize(
        &self,
        url: &str,
        ctx: &CanonicalizeContext<'_>,
    ) -> Result<Option<CanonicalUrl>, ImporterError> {
        let Some(rest) = url.strip_prefix(SCHEME) else {
            let containing = ctx
                .containing_url
                .and_then(|url| Path::new(url.as_str()).parent())
                .unwrap_or(Path::new(""));
            let load_paths = self.load_paths.iter().map(PathBuf::as_path);
            let bases = std::iter::once(containing).chain(load_paths);
            return self.find(bases, url, ctx.from_import);
        };
        let (name, path) = match rest.split_once('/') {
            Some((name, path)) => (name, Some(path)),
            None => (rest, None),
        };
        let package = self.package(name, ctx.containing_url)?;
        let find = |url: &str| self.find([package.dir.as_path()], url, ctx.from_import);
        match path {
            None => {
                let entry = package.entry.strip_prefix(&package.dir);
                find(&entry.unwrap_or(&package.entry).to_string_lossy())
            }
            // The id tells packages with the same name and version apart.
            Some(FEATURES) => Ok(Some(CanonicalUrl::new(format!(
                "{SCHEME}{}@{}/{FEATURES}#{}",
                package.name, package.version, package.id
            )))),
            Some(path) if path.starts_with('/') || path.split('/').any(|part| part == "..") => {
                Err(ImporterError {
                    message: format!("{url}: a package path stays inside the package"),
                })
            }
            Some(path) => match find(path)? {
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
            let contents = match self.fs.read_to_string(&path) {
                Ok(contents) => contents,
                // Gone since it was found.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => {
                    return Err(ImporterError {
                        message: format!("cannot read {}: {error}", path.display()),
                    });
                }
            };
            self.add_library_classes(&path, Some(&contents));
            return Ok(Some(ImporterResult {
                contents,
                syntax: match path.extension().and_then(|extension| extension.to_str()) {
                    Some("sass") => Syntax::Sass,
                    Some("css") => Syntax::Css,
                    _ => Syntax::Scss,
                },
                source_map_url: None,
            }));
        };
        let Some(package) = rest
            .split_once('#')
            .and_then(|(_, id)| self.packages.get(id))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory holding `files`, with upper case in its path.
    fn project(fs: &Filesystem, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = crate::testing::temp(fs, &format!("Importer-{name}"));
        for (path, text) in files {
            let path = dir.join(path);
            fs.create_dir_all(path.parent().unwrap()).unwrap();
            fs.write(path, text).unwrap();
        }
        dir
    }

    fn compile(
        entry: &Path,
        importer: &PackageImporter,
        inputs: &mut Inputs,
    ) -> Result<String, crate::Error> {
        let style = crate::OutputStyle::Expanded;
        let reporter = crate::Reporter::default();
        crate::compile_with_importer(entry, importer, style, false, &reporter, inputs)
            .map(|compiled| compiled.css)
    }

    /// What a stylesheet loads is recorded, matched to its package and gated by the path the
    /// rest of trug has for it, upper case included, however deep the load.
    #[test]
    fn paths_keep_their_case() {
        let fs = &crate::testing::memory();
        let dir = project(
            fs,
            "case",
            &[
                ("App.scss", "@use \"pkg:kit\" as kit;\n@use \"Own/Card\";\n"),
                (
                    "Own/_Card.scss",
                    "@use \"Deep/Part\";\n.own-card { a: b }\n",
                ),
                ("Own/Deep/_Part.scss", ".own-part { a: b }\n"),
                (
                    "Kit/Style/_index.scss",
                    "@use \"Parts/Button\";\n@use \"Parts/Off\";\n",
                ),
                ("Kit/Style/Parts/_Button.scss", ".kit-button { a: b }\n"),
                ("Kit/Style/Parts/_Off.scss", ".kit-off { a: b }\n"),
            ],
        );
        let style = dir.join("Kit").join("Style");
        let parts = style.join("Parts");
        let packages = Packages::new([StylePackage {
            id: "kit".into(),
            name: "kit".into(),
            version: "1.0.0".into(),
            entry: style.join("_index.scss"),
            dir: style.clone(),
            features: BTreeSet::new(),
            gate: [(parts.join("_Off.scss"), "off".to_owned())].into(),
            deps: Default::default(),
            classes: None,
        }]);
        let importer = PackageImporter::new(packages, Vec::new()).with_filesystem(fs);
        let mut inputs = Inputs::new();
        let css = compile(&dir.join("App.scss"), &importer, &mut inputs).unwrap();
        assert!(
            css.contains(".kit-button") && !css.contains(".kit-off"),
            "{css}"
        );
        let own = dir.join("Own");
        assert_eq!(
            inputs.files,
            [
                dir.join("App.scss"),
                own.join("_Card.scss"),
                own.join("Deep").join("_Part.scss"),
                style.join("_index.scss"),
                parts.join("_Button.scss"),
                parts.join("_Off.scss"),
            ]
            .into()
        );
        assert_eq!(
            inputs.dirs,
            [own.clone(), own.join("Deep"), style, parts].into()
        );
        let set = |classes: &[&str]| classes.iter().map(|c| (*c).to_owned()).collect();
        assert_eq!(importer.library_classes(), set(&["kit-button", "kit-off"]));
        assert_eq!(importer.app_classes(), set(&["own-card", "own-part"]));
    }

    /// A crate from crates.io and its fork from git may share a name and a version.
    #[test]
    fn features_are_a_packages_own() {
        let fs = &crate::testing::memory();
        let source = |class: &str| {
            format!(
                "@use \"pkg:kit/features\" as f;\n\
                 @if f.enabled(\"on\") {{ .{class} {{ a: f.$version }} }}\n"
            )
        };
        let dir = project(
            fs,
            "features",
            &[
                (
                    "app.scss",
                    "@use \"one/index\" as one;\n@use \"two/index\" as two;\n",
                ),
                ("one/_index.scss", &source("one")),
                ("two/_index.scss", &source("two")),
            ],
        );
        let package = |id: &str, name: &str, on: bool| StylePackage {
            id: id.into(),
            name: "kit".into(),
            version: "1.0.0".into(),
            entry: dir.join(name).join("_index.scss"),
            dir: dir.join(name),
            features: on.then(|| "on".to_owned()).into_iter().collect(),
            gate: Default::default(),
            deps: Default::default(),
            classes: None,
        };
        let packages = Packages::new([
            package("git+https://example.com/kit#1.0.0", "one", false),
            package("registry+https://example.com#kit@1.0.0", "two", true),
        ]);
        let importer = PackageImporter::new(packages, Vec::new()).with_filesystem(fs);
        let css = compile(&dir.join("app.scss"), &importer, &mut Inputs::new()).unwrap();
        assert!(css.contains(".two") && !css.contains(".one"), "{css}");
    }

    #[test]
    fn an_ambiguous_url_names_the_files() {
        let fs = &crate::testing::memory();
        for load in ["@use", "@import"] {
            let source = format!("{load} \"part\";\n");
            let dir = project(
                fs,
                "ambiguous",
                &[("app.scss", &source), ("_part.scss", ""), ("part.scss", "")],
            );
            let importer = PackageImporter::without_cargo(Vec::new()).with_filesystem(fs);
            let error = compile(&dir.join("app.scss"), &importer, &mut Inputs::new())
                .unwrap_err()
                .to_string();
            assert!(error.contains("not clear which file"), "{error}");
            assert!(error.contains("_part.scss"), "{error}");
        }
    }
}
