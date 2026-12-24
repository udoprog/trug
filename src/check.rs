//! `trug check`: the app's classes against its Rust.
//!
//! The page's stylesheets are compiled as a build compiles them (no cargo, no wasm), and the
//! app's own classes (see [`crate::classes`]) are looked for in its Rust sources. A source
//! writes a class by its constant's name (`style::SIDE_BAR`) or by the class in a string
//! literal. Comments and test code are not read: each item under a `#[cfg(..)]` which requires
//! `test` (a module, with its file, a function or a `use`). The page writes the classes of its
//! `class` attributes.
//!
//! The reading is lexical, not a parse: see `source` and `check::position` for its limits.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cargo_metadata::{Metadata, Package, Target, TargetKind};

use terrarium_core::Filesystem;

use crate::build::BuildRequest;
use crate::class_module::ClassModule;
use crate::classes::{const_name, escape, matches};
use crate::config::Style;
use crate::source::{ReadError, Source, Sources, canonical, class_module_files};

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

impl From<ReadError> for Error {
    fn from(ReadError(path, error): ReadError) -> Self {
        Error::Io(path, error)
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
    /// Words with `[style] prefix` written as a class that no stylesheet styles and no library
    /// names, with the files writing them.
    pub unknown: BTreeMap<String, Vec<PathBuf>>,
    /// Words written as a class without the prefix their class has, with the files writing
    /// them.
    pub unprefixed: BTreeMap<String, Vec<PathBuf>>,
    /// With `[style] prefix`, the app's classes without it that are not foreign.
    pub without_prefix: Vec<String>,
    /// Custom properties a `var()` uses without a fallback that no stylesheet declares, no page
    /// or Rust source writes and no `[style] properties` pattern allows.
    pub undefined: Vec<properties::Undefined>,
    /// `[style]` patterns (the key, then the pattern) that match nothing.
    pub stale: Vec<(&'static str, String)>,
    /// The `[style] classes` file, when it is out of date with the stylesheets.
    pub stale_file: Option<PathBuf>,
    /// The `rel="scss"` stylesheets over `[style] budget`, as findings.
    pub over_budget: Vec<String>,
    /// Library classes this build leaves out that a source writes, by its constant or its
    /// literal, by class.
    pub omitted: Vec<Omitted>,
    /// With `[style] prune`, the library classes it leaves out of this build's CSS.
    pub pruned: Vec<String>,
    /// Run in a library with a class module and no page: the library check.
    pub library: Option<library::Library>,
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
                "dead: .{} is styled and written by no source; remove it, or allow it \
                 with [style] dynamic or foreign",
                escape(class)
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
        for undefined in &self.undefined {
            let name = escape(&undefined.name);
            out.push(format!(
                "undefined: var({name}) has no fallback and no stylesheet, page or Rust \
                 source defines {name} ({}); define it, or allow it with [style] properties",
                undefined.at.join(", ")
            ));
        }
        let prefix = self.prefix.as_deref().unwrap_or_default();
        for class in &self.without_prefix {
            out.push(format!(
                "prefix: .{} does not start with [style] prefix `{prefix}`; rename it, or \
                 list it in [style] foreign",
                escape(class)
            ));
        }
        for (key, pattern) in &self.stale {
            out.push(format!(
                "stale: [style] {key} `{pattern}` matches no {}",
                match *key {
                    "unprefixed" => "prefixed class's stem",
                    "properties" => "custom property a var() uses without a fallback",
                    _ => "class",
                }
            ));
        }
        if let Some(path) = &self.stale_file {
            out.push(format!(
                "stale: {} is out of date with the stylesheets; run trug build and commit it",
                path.display()
            ));
        }
        for omitted in &self.omitted {
            let constants = omitted.constants.join(", ");
            let why = if omitted.pruned {
                "[style] prune drops it: no reached code writes it as the source does"
            } else {
                "its feature is off or the library's Sass drops it"
            };
            out.push(format!(
                "omitted: .{} ({constants}) is written ({}) and this build leaves it out: {why}",
                escape(&omitted.class),
                paths(&omitted.files)
            ));
        }
        if let Some(library) = &self.library {
            out.extend(library.findings());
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

/// A library class this build leaves out, and the sources writing it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Omitted {
    pub class: String,
    /// Its constants, as `crate::module::NAME`.
    pub constants: Vec<String>,
    /// The files writing it, by a constant or its literal.
    pub files: Vec<PathBuf>,
    /// Whether `[style] prune` left it out.
    pub pruned: bool,
}

/// Compiles the page's stylesheets as `trug build` would and checks the app's classes against
/// its Rust sources. Without a page, in a library declaring a class module, it checks the
/// library's module against its stylesheets instead; see [`library`].
pub fn check(request: &BuildRequest) -> Result<Report, Error> {
    let fs = &request.fs;
    let target = request.config.paths(&request.root).target;
    if !fs.exists(&target)
        && let Some(report) = library::check(request)?
    {
        return Ok(report);
    }
    let mut scanned = crate::build::scan_styles(request)?;
    // Pruning read the same files.
    let mut sources: Sources = std::mem::take(&mut scanned.rust);
    let style = &request.config.style;

    let roots = rust_roots(
        fs,
        &request.root,
        style,
        scanned.manifest.as_deref(),
        scanned.metadata.as_deref(),
    )?;

    // The generated file names every class; it writes none of them.
    let generated = generated(style, scanned.manifest.as_deref());
    let skip = generated.as_deref().map(|path| canonical(fs, path));
    let found = sources.under(fs, &roots)?;
    // A library's class module names its classes; it writes none of them.
    let libraries: Vec<&ClassModule> = scanned
        .packages
        .iter()
        .flat_map(|packages| packages.iter())
        .filter(|package| Some(&package.id) != scanned.app.as_ref())
        .filter_map(|package| package.classes.as_ref())
        .collect();
    let modules = class_module_files(fs, &libraries);
    let root = canonical(fs, &request.root);
    let mut files = Vec::new();
    let mut writers = Vec::new();
    for (file, source) in &found {
        if skip.as_ref() == Some(file) {
            continue;
        }
        let shown = file.strip_prefix(&root).unwrap_or(file).to_owned();
        if !modules.contains(file) {
            writers.push((shown.clone(), source.clone()));
        }
        files.push((shown, source.clone()));
    }

    // The classes of the libraries, whether this build styles them, leaves them out or no rule
    // does, and those of the page's own styles.
    let mut known = scanned.styled.clone();
    known.extend(scanned.pruned.iter().cloned());
    known.extend(libraries.iter().flat_map(|module| module.classes()));
    let page = &scanned.page;
    for css in &page.styles {
        known.extend(crate::classes::css_classes(css));
    }
    let target = crate::inputs::absolute(&target);
    let shown = target
        .strip_prefix(crate::inputs::absolute(&request.root))
        .unwrap_or(&target);

    let mut report = analyze(
        &scanned.classes,
        &known,
        (shown, &page.classes),
        &files,
        style,
    );
    writers.push((shown.to_owned(), Arc::new(Source::writing(&page.classes))));
    report.omitted = omitted(&libraries, &scanned.styled, &writers);
    for omitted in &mut report.omitted {
        omitted.pruned = scanned.pruned.contains(&omitted.class);
    }
    report.pruned = scanned.pruned.iter().cloned().collect();
    let mut sass = Vec::new();
    for path in &scanned.sources {
        let text = fs
            .read_to_string(path)
            .map_err(|e| Error::Io(path.clone(), e))?;
        let shown = path
            .strip_prefix(&root)
            .or_else(|_| path.strip_prefix(crate::inputs::absolute(&request.root)))
            .map(Path::to_owned)
            .unwrap_or_else(|_| path.clone());
        sass.push((shown, text));
    }
    // A package shipping styles may set its own custom properties inline, whatever its source
    // (path, registry or git): read its libraries for the `undefined` finding only.
    let mut shipped = BTreeMap::new();
    if let (Some(packages), Some(metadata)) = (&scanned.packages, scanned.metadata.as_deref()) {
        shipped = sources.under(fs, &style_package_dirs(metadata, packages))?;
        shipped.retain(|file, _| !found.contains_key(file));
    }
    let codes: Vec<&str> = files
        .iter()
        .map(|(_, source)| source)
        .chain(shipped.values())
        .map(|source| source.code.as_str())
        .collect();
    let own: Vec<&str> = page
        .styles
        .iter()
        .chain(&page.inline)
        .map(String::as_str)
        .collect();
    let (undefined, stale) = properties::undefined(&scanned.css, &sass, &own, &codes, style);
    report.undefined = undefined;
    report
        .stale
        .extend(stale.into_iter().map(|pattern| ("properties", pattern)));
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
            && !fs
                .read_to_string(&generated)
                .is_ok_and(|text| crate::classes::class_part(&text) == contents)
        {
            report.stale_file = Some(path.to_owned());
        }
    }
    Ok(report)
}

/// The Rust the app writes classes in: its package's lib and bin targets' directories,
/// `[style] sources` (under `root`) and the libraries of `[style] crates`.
pub(crate) fn rust_roots(
    fs: &Filesystem,
    root: &Path,
    style: &Style,
    manifest: Option<&Path>,
    metadata: Option<&Metadata>,
) -> Result<Vec<PathBuf>, Error> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let (Some(manifest), Some(metadata)) = (manifest, metadata) {
        let package = package_of(fs, metadata, manifest).ok_or_else(|| {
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
    roots.extend(style.sources.iter().map(|path| root.join(path)));
    for name in &style.crates {
        let metadata = metadata.ok_or_else(|| {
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
    Ok(roots)
}

/// The `[style] classes` file of the app whose `Cargo.toml` is `manifest`.
pub(crate) fn generated(style: &Style, manifest: Option<&Path>) -> Option<PathBuf> {
    let path = style.classes_path()?;
    Some(manifest?.parent().unwrap_or(Path::new("")).join(path))
}

pub(crate) fn is_lib(target: &Target) -> bool {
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

fn package_of<'m>(fs: &Filesystem, metadata: &'m Metadata, manifest: &Path) -> Option<&'m Package> {
    let manifest = canonical(fs, manifest);
    metadata
        .packages
        .iter()
        .find(|p| canonical(fs, p.manifest_path.as_std_path()) == manifest)
}

/// The directory of each library root of `packages`.
pub(crate) fn lib_dirs<'m>(packages: impl IntoIterator<Item = &'m Package>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for package in packages {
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

/// The library directories of every package named `name` (`-` and `_` alike).
fn crate_dirs(metadata: &Metadata, name: &str) -> Vec<PathBuf> {
    let name = name.replace('-', "_");
    let packages = metadata.packages.iter();
    lib_dirs(packages.filter(|package| package.name.replace('-', "_") == name))
}

/// The library directories of `packages`, the ones shipping styles, wherever cargo took them
/// from.
fn style_package_dirs(metadata: &Metadata, packages: &crate::packages::Packages) -> Vec<PathBuf> {
    lib_dirs(packages.iter().filter_map(|style_package| {
        metadata
            .packages
            .iter()
            .find(|p| p.id.repr == style_package.id)
    }))
}

/// Checks `classes`, the app's, against `files` (with their paths as shown) under `style`,
/// `known` being the classes of the libraries and of the page's styles, and `page` its path as
/// shown and the words of its `class` attributes. Everything but the stale classes file.
pub(crate) fn analyze(
    classes: &BTreeSet<String>,
    known: &BTreeSet<String>,
    page: (&Path, &[String]),
    files: &[(PathBuf, Arc<Source>)],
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

    let mut params = Helpers::new();
    for (_, source) in files {
        helpers(&source.code, &mut params);
    }
    let mut unprefixed = BTreeMap::<String, BTreeSet<PathBuf>>::new();
    let mut unknown = BTreeMap::<String, BTreeSet<PathBuf>>::new();
    let is_unknown = |word: &str| {
        prefix.is_some_and(|p| word.len() > p.len() && word.starts_with(p))
            && !word.ends_with('-')
            && !classes.contains(word)
            && !known.contains(word)
    };
    let (page, page_words) = page;
    for word in page_words.iter().filter(|word| is_unknown(word)) {
        unknown
            .entry(word.clone())
            .or_default()
            .insert(page.to_owned());
    }
    for (path, source) in files {
        for word in bare_words(&source.code, &params) {
            if guarded.contains(word) {
                unprefixed
                    .entry(word.to_owned())
                    .or_default()
                    .insert(path.clone());
            }
            if is_unknown(word) {
                unknown
                    .entry(word.to_owned())
                    .or_default()
                    .insert(path.clone());
            }
        }
    }

    let mut uses = BTreeMap::new();
    for class in classes {
        let stem = stem_of(class).unwrap_or_else(|| class.clone());
        let name = const_name(&stem).ok();
        let mut count = page_words.iter().filter(|word| *word == class).count();
        for (_, source) in files {
            let named = name.as_ref().and_then(|name| source.idents.get(name));
            let written = source.words.get(class);
            for more in named.into_iter().chain(written) {
                count = count.saturating_add(*more);
            }
        }
        uses.insert(class.clone(), count);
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
            if !classes
                .iter()
                .chain(known)
                .any(|class| matches(pattern, class))
            {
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
        undefined: Vec::new(),
        stale,
        stale_file: None,
        over_budget: Vec::new(),
        omitted: Vec::new(),
        pruned: Vec::new(),
        library: None,
        prefix: prefix.map(str::to_owned),
    }
}

/// The classes of `libraries` that `styled`, the compiled CSS's classes, lacks (no
/// `unstyled` one), that `files` (with their paths as shown) write: by a constant's path
/// (`crate::module::NAME`, through `use` too) or by the class in a string literal.
pub(crate) fn omitted(
    libraries: &[&ClassModule],
    styled: &BTreeSet<String>,
    files: &[(PathBuf, Arc<Source>)],
) -> Vec<Omitted> {
    // Each left-out class, with the paths of its constants.
    let mut left_out = BTreeMap::<&str, Vec<String>>::new();
    for module in libraries {
        for (name, class) in &module.consts {
            if !styled.contains(class) && !module.unstyled.contains(class) {
                let path = module.path_of(name);
                left_out.entry(class.as_str()).or_default().push(path);
            }
        }
    }
    let mut out = Vec::new();
    for (class, constants) in left_out {
        let writers: Vec<PathBuf> = files
            .iter()
            .filter(|(_, source)| {
                source.words.contains_key(class) || constants.iter().any(|path| source.names(path))
            })
            .map(|(path, _)| path.clone())
            .collect();
        if !writers.is_empty() {
            out.push(Omitted {
                class: class.to_owned(),
                constants,
                files: writers,
                pruned: false,
            });
        }
    }
    out
}

pub mod library;
mod position;
pub mod properties;

use position::{Helpers, bare_words, helpers};

#[cfg(test)]
mod tests;
