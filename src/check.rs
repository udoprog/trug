//! `trug check`: the app's classes against its Rust.
//!
//! The page's stylesheets are compiled as a build compiles them (no cargo, no wasm), and the
//! app's own classes (see [`crate::classes`]) are looked for in its Rust sources. A source
//! writes a class by its constant's name (`style::SIDE_BAR`) or by the class in a string
//! literal. Comments and test code are not read: each item under a `#[cfg(..)]` which requires
//! `test` (a module, with its file, a function or a `use`). The page writes the classes of its
//! `class` attributes.
//!
//! The reading is lexical, not a parse: see `code` and `class_position` for its limits.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use cargo_metadata::{Metadata, Package, Target, TargetKind};

use crate::build::BuildRequest;
use crate::class_module::ClassModule;
use crate::classes::{const_name, escape, matches};
use crate::config::Style;
use crate::source::{
    arguments, block_end, closing, item_end, leading, next_attribute, plain, test_files,
};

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
    let target = request.config.paths(&request.root).target;
    if !target.exists()
        && let Some(report) = library::check(request)?
    {
        return Ok(report);
    }
    let scanned = crate::build::scan_styles(request)?;
    let style = &request.config.style;

    let roots = rust_roots(
        &request.root,
        style,
        scanned.manifest.as_deref(),
        scanned.metadata.as_deref(),
    )?;

    // The generated file names every class; it writes none of them.
    let generated = generated(style, scanned.manifest.as_deref());
    let skip = generated.as_deref().map(canonical);
    let mut found = BTreeSet::new();
    for root in &roots {
        rust_files(root, &mut found)?;
    }
    // A library's class module names its classes; it writes none of them.
    let libraries: Vec<&ClassModule> = scanned
        .packages
        .iter()
        .flat_map(|packages| packages.iter())
        .filter(|package| Some(&package.id) != scanned.app.as_ref())
        .filter_map(|package| package.classes.as_ref())
        .collect();
    let modules: BTreeSet<PathBuf> = libraries.iter().map(|m| canonical(&m.path)).collect();
    // Every file read already, the generated one included.
    let read = found.clone();
    let mut files = Vec::new();
    let mut module_files = BTreeSet::new();
    for (file, text) in read_live(found)? {
        if skip.as_ref() == Some(&file) {
            continue;
        }
        let module = modules.contains(&file);
        let shown = file
            .strip_prefix(canonical(&request.root))
            .map(Path::to_owned)
            .unwrap_or(file);
        if module {
            module_files.insert(shown.clone());
        }
        files.push((shown, text));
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
    let mut writers: Vec<(PathBuf, String)> = files
        .iter()
        .filter(|(shown, _)| !module_files.contains(shown))
        .cloned()
        .collect();
    // As a string literal writing them.
    writers.push((shown.to_owned(), format!("{:?}", page.classes.join(" "))));
    report.omitted = omitted(&libraries, &scanned.styled, &writers);
    for omitted in &mut report.omitted {
        omitted.pruned = scanned.pruned.contains(&omitted.class);
    }
    report.pruned = scanned.pruned.iter().cloned().collect();
    let root = canonical(&request.root);
    let mut sass = Vec::new();
    for path in &scanned.sources {
        let text = std::fs::read_to_string(path).map_err(|e| Error::Io(path.clone(), e))?;
        let shown = path
            .strip_prefix(&root)
            .or_else(|_| path.strip_prefix(crate::inputs::absolute(&request.root)))
            .map(Path::to_owned)
            .unwrap_or_else(|_| path.clone());
        sass.push((shown, text));
    }
    let mut codes: Vec<(PathBuf, String)> = files
        .iter()
        .map(|(path, text)| (path.clone(), code(text)))
        .collect();
    // A package shipping styles may set its own custom properties inline, whatever its source
    // (path, registry or git): read its libraries for the `undefined` finding only.
    if let (Some(packages), Some(metadata)) = (&scanned.packages, scanned.metadata.as_deref()) {
        let mut shipped = BTreeSet::new();
        for dir in style_package_dirs(metadata, packages) {
            rust_files(&dir, &mut shipped)?;
        }
        shipped.retain(|file| !read.contains(file));
        for (file, text) in read_live(shipped)? {
            codes.push((file, code(&text)));
        }
    }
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
            && !std::fs::read_to_string(&generated)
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
    root: &Path,
    style: &Style,
    manifest: Option<&Path>,
    metadata: Option<&Metadata>,
) -> Result<Vec<PathBuf>, Error> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let (Some(manifest), Some(metadata)) = (manifest, metadata) {
        let package = package_of(metadata, manifest).ok_or_else(|| {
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

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| crate::inputs::absolute(path))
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

fn package_of<'m>(metadata: &'m Metadata, manifest: &Path) -> Option<&'m Package> {
    let manifest = canonical(manifest);
    metadata
        .packages
        .iter()
        .find(|p| canonical(p.manifest_path.as_std_path()) == manifest)
}

/// The directory of each library root of every package named `name` (`-` and `_` alike).
fn crate_dirs(metadata: &Metadata, name: &str) -> Vec<PathBuf> {
    let name = name.replace('-', "_");
    let mut dirs = Vec::new();
    for package in &metadata.packages {
        if package.name.replace('-', "_") != name {
            continue;
        }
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

/// The directory of each library root of every package in `packages`, the packages shipping
/// styles, wherever cargo took it from.
fn style_package_dirs(metadata: &Metadata, packages: &crate::packages::Packages) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for style_package in packages.iter() {
        let Some(package) = metadata
            .packages
            .iter()
            .find(|p| p.id.repr == style_package.id)
        else {
            continue;
        };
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

/// Adds the `.rs` files at or under `path`, canonical. A missing path is an error.
fn rust_files(path: &Path, files: &mut BTreeSet<PathBuf>) -> Result<(), Error> {
    let meta = std::fs::metadata(path).map_err(|e| Error::Io(path.to_owned(), e))?;
    if meta.is_file() {
        files.insert(canonical(path));
        return Ok(());
    }
    let mut stack = vec![path.to_owned()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| Error::Io(dir.clone(), e))?;
        for entry in entries {
            let entry = entry.map_err(|e| Error::Io(dir.clone(), e))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| Error::Io(path.clone(), e))?;
            if kind.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") && path.is_file() {
                files.insert(canonical(&path));
            }
        }
    }
    Ok(())
}

/// The text of each of `files`, but those which are only test code.
fn read_live(files: BTreeSet<PathBuf>) -> Result<BTreeMap<PathBuf, String>, Error> {
    let mut texts = BTreeMap::new();
    for file in files {
        let text = std::fs::read_to_string(&file).map_err(|e| Error::Io(file.clone(), e))?;
        texts.insert(file, text);
    }
    let tests = test_files(&texts);
    texts.retain(|file, _| !tests.contains(file));
    Ok(texts)
}

/// Checks `classes`, the app's, against `files` (path as shown, and contents) under `style`,
/// `known` being the classes of the libraries and of the page's styles, and `page` its path as
/// shown and the words of its `class` attributes. Everything but the stale classes file.
pub(crate) fn analyze(
    classes: &BTreeSet<String>,
    known: &BTreeSet<String>,
    page: (&Path, &[String]),
    files: &[(PathBuf, String)],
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

    let codes: Vec<(&Path, String)> = files
        .iter()
        .map(|(path, text)| (path.as_path(), code(text)))
        .collect();
    let mut params = Helpers::new();
    for (_, code) in &codes {
        helpers(code, &mut params);
    }
    let mut unprefixed = BTreeMap::<String, BTreeSet<PathBuf>>::new();
    let mut unknown = BTreeMap::<String, BTreeSet<PathBuf>>::new();
    let mut idents = BTreeMap::new();
    let mut words = BTreeMap::new();
    let is_unknown = |word: &str| {
        prefix.is_some_and(|p| word.len() > p.len() && word.starts_with(p))
            && !word.ends_with('-')
            && !classes.contains(word)
            && !known.contains(word)
    };
    let (page, page_words) = page;
    let page_words: Vec<&str> = page_words.iter().map(String::as_str).collect();
    count_into(&mut words, &page_words);
    for word in page_words.iter().filter(|word| is_unknown(word)) {
        unknown
            .entry((*word).to_owned())
            .or_default()
            .insert(page.to_owned());
    }
    for (path, code) in &codes {
        for word in bare_words(code, &params) {
            if guarded.contains(word) {
                unprefixed
                    .entry(word.to_owned())
                    .or_default()
                    .insert(path.to_path_buf());
            }
            if is_unknown(word) {
                unknown
                    .entry(word.to_owned())
                    .or_default()
                    .insert(path.to_path_buf());
            }
        }
        count_into(&mut idents, &identifiers(code));
        count_into(&mut words, &literals(code));
        count_into(&mut words, &odd_words(code));
    }

    let mut uses = BTreeMap::new();
    for class in classes {
        let stem = stem_of(class).unwrap_or_else(|| class.clone());
        let named = const_name(&stem)
            .ok()
            .and_then(|name| idents.get(name.as_str()).copied())
            .unwrap_or(0usize);
        let written = words.get(class.as_str()).copied().unwrap_or(0usize);
        uses.insert(class.clone(), named.saturating_add(written));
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
/// `unstyled` one), that `files` (path as shown, and contents) write: by a constant's path
/// (`crate::module::NAME`, through `use` too) or by the class in a string literal.
pub(crate) fn omitted(
    libraries: &[&ClassModule],
    styled: &BTreeSet<String>,
    files: &[(PathBuf, String)],
) -> Vec<Omitted> {
    // Each left-out class, with the paths of its constants.
    let mut left_out = BTreeMap::<&str, Vec<Vec<String>>>::new();
    for module in libraries {
        for (name, class) in &module.consts {
            if styled.contains(class) || module.unstyled.contains(class) {
                continue;
            }
            let mut path = vec![module.crate_name.clone()];
            path.extend(module.module.iter().cloned());
            path.push(name.clone());
            left_out.entry(class.as_str()).or_default().push(path);
        }
    }
    if left_out.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let read: Vec<(&Path, Vec<Vec<String>>, String)> = files
        .iter()
        .map(|(path, text)| {
            let code = code(text);
            (path.as_path(), rust_paths(&code), code)
        })
        .collect();
    for (class, constants) in left_out {
        let mut writers = Vec::new();
        for (path, paths, code) in &read {
            let named = paths
                .iter()
                .any(|path| constants.iter().any(|c| path.ends_with(c)));
            if named || literals(code).contains(&class) || odd_words(code).contains(&class) {
                writers.push(path.to_path_buf());
            }
        }
        if !writers.is_empty() {
            out.push(Omitted {
                class: class.to_owned(),
                constants: constants.iter().map(|c| c.join("::")).collect(),
                files: writers,
                pruned: false,
            });
        }
    }
    out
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
fn rust_paths(code: &str) -> Vec<Vec<String>> {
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

/// Literal markers in [`code`]'s output.
pub(crate) const OPEN: char = '\u{1}';
pub(crate) const CLOSE: char = '\u{2}';

fn count_into<'a>(counts: &mut BTreeMap<&'a str, usize>, words: &[&'a str]) {
    for word in words {
        let count = counts.entry(word).or_insert(0);
        *count = count.saturating_add(1);
    }
}

/// The identifiers [`code`] names outside its string literals.
fn identifiers(code: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut start = None;
    for (i, c) in code.char_indices() {
        let ident = !inside && (c.is_alphanumeric() || c == '_');
        match (ident, start) {
            (true, None) => start = Some(i),
            (false, Some(at)) => {
                out.extend(code.get(at..i));
                start = None;
            }
            _ => {}
        }
        match c {
            OPEN => inside = true,
            CLOSE => inside = false,
            _ => {}
        }
    }
    if let Some(at) = start {
        out.extend(code.get(at..));
    }
    out
}

/// The words inside [`code`]'s string literals, `{x}` and other punctuation but `-` and `_`
/// splitting them.
fn literals(code: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut start = None;
    for (i, c) in code.char_indices() {
        let word = inside && (c.is_alphanumeric() || c == '-' || c == '_');
        match (word, start) {
            (true, None) => start = Some(i),
            (false, Some(at)) => {
                out.extend(code.get(at..i));
                start = None;
            }
            _ => {}
        }
        match c {
            OPEN => inside = true,
            CLOSE => inside = false,
            _ => {}
        }
    }
    out
}

/// The words between spaces in [`code`]'s string literals which [`literals`] splits: classes
/// such as `sm:p-4` and `w-1/2`.
pub(crate) fn odd_words(code: &str) -> Vec<&str> {
    code.split(OPEN)
        .skip(1)
        .filter_map(|rest| rest.split(CLOSE).next())
        .flat_map(str::split_whitespace)
        .filter(|word| word.contains(|c: char| !(is_ident(c) || c == '-')))
        .collect()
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

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The source without comments, string literals (raw, byte and C ones too) kept as
/// `\u{1}contents\u{2}`, and character literals dropped. An escape in a string is kept as the
/// character for `\"`, `\'` and `\\`, else as a space.
pub(crate) fn strip(source: &str) -> String {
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

/// The words of [`code`]'s class-like literals in a [class position](class_position):
/// lowercase words and `{}` placeholders only, not an attribute's value (`type="button"`), a
/// match pattern or a comparison. A literal with a word holding a placeholder is left out.
fn bare_words<'a>(code: &'a str, helpers: &Helpers) -> Vec<&'a str> {
    let mut words = Vec::new();
    let mut offset = 0usize;
    while let Some(start) = code.get(offset..).and_then(|rest| rest.find(OPEN)) {
        let open = offset.saturating_add(start);
        let before = code.get(..open).unwrap_or_default();
        let body = open.saturating_add(OPEN.len_utf8());
        let Some(end) = code.get(body..).and_then(|rest| rest.find(CLOSE)) else {
            break;
        };
        let literal = code.get(body..body.saturating_add(end)).unwrap_or_default();
        offset = body.saturating_add(end).saturating_add(CLOSE.len_utf8());
        let after = code.get(offset..).unwrap_or_default();
        if !class_position(before, after, helpers) {
            continue;
        }
        let parts: Vec<&str> = literal.split_whitespace().collect();
        let class_like = |part: &&str| {
            part.starts_with(|c: char| c.is_ascii_lowercase())
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        };
        let placeholder = |part: &&str| part.starts_with('{') && part.ends_with('}');
        if parts
            .iter()
            .all(|part| class_like(part) || placeholder(part))
        {
            words.extend(parts.into_iter().filter(class_like));
        }
    }
    words
}

/// For each `fn` in the sources (a method's name led by `.`), which of its parameters past
/// `self` are named for a class.
type Helpers = BTreeMap<String, Vec<bool>>;

fn helpers(code: &str, helpers: &mut Helpers) {
    let mut rest = code;
    while let Some(at) = rest.find("fn ") {
        let before_ok = rest
            .get(..at)
            .and_then(|head| head.chars().next_back())
            .is_none_or(|c| !is_ident(c));
        rest = rest.get(at.saturating_add(3)..).unwrap_or_default();
        let name_end = rest.find(|c: char| !is_ident(c)).unwrap_or(rest.len());
        let name = rest.get(..name_end).unwrap_or_default();
        let Some(open) = rest.find('(') else {
            break;
        };
        let between = rest.get(name_end..open).unwrap_or_default();
        if !before_ok || name.is_empty() || between.contains([';', '{']) {
            continue;
        }
        let mut depth = 0usize;
        let mut params = Vec::new();
        let mut start = open.saturating_add(1);
        for (i, c) in rest.get(open..).unwrap_or_default().char_indices() {
            let i = open.saturating_add(i);
            match c {
                '(' | '[' | '<' => depth = depth.saturating_add(1),
                '>' if rest.get(..i).is_some_and(|head| head.ends_with('-')) => {}
                ')' | ']' | '>' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        params.extend(rest.get(start..i));
                        break;
                    }
                }
                ',' if depth == 1 => {
                    params.extend(rest.get(start..i));
                    start = i.saturating_add(1);
                }
                _ => {}
            }
        }
        let is_self = |param: &str| {
            param
                .split(':')
                .next()
                .unwrap_or("")
                .split(|c: char| !is_ident(c))
                .any(|word| word == "self")
        };
        let method = params.first().is_some_and(|param| is_self(param));
        let flags: Vec<bool> = params
            .iter()
            .map(|param| param.trim())
            .filter(|param| !param.is_empty() && !is_self(param))
            .map(|param| names_class(param.split(':').next().unwrap_or("")))
            .collect();
        let key = if method {
            format!(".{name}")
        } else {
            name.to_owned()
        };
        let known = helpers.entry(key).or_default();
        known.resize(known.len().max(flags.len()), false);
        for (known, flag) in known.iter_mut().zip(flags) {
            *known |= flag;
        }
    }
}

/// The identifier (or kebab word) `head` ends with, past any trailing space and `!`.
fn ident_before(head: &str) -> &str {
    let head = head.trim_end().trim_end_matches('!');
    let at = head
        .char_indices()
        .rev()
        .find(|(_, c)| !(is_ident(*c) || *c == '-'))
        .map_or(0, |(at, c)| at.saturating_add(c.len_utf8()));
    head.get(at..).unwrap_or_default()
}

fn names_class(name: &str) -> bool {
    name.to_ascii_lowercase().contains("class")
}

/// Whether the literal before `after` is in a `match` arm's pattern or guard: what follows,
/// out of the groups around it and past `|` and `if`, reaches the `=>` of the arm it is in.
fn in_pattern(after: &str) -> bool {
    // Whether a `,` was met in the innermost group left open: it ends an arm, unless the group
    // closes, as a tuple pattern does.
    let mut comma = false;
    // Whether a `|` or `if` was met there: a block after it is still the pattern's.
    let mut more = false;
    let mut at = 0usize;
    let mut last = ' ';
    while let Some((i, c)) = plain(after.get(at..).unwrap_or_default()).next() {
        let i = at.saturating_add(i);
        let rest = after.get(i..).unwrap_or_default();
        at = i.saturating_add(c.len_utf8());
        match c {
            '=' if rest.starts_with("=>") => return !comma,
            ';' => return false,
            ',' => {
                comma = true;
                more = false;
            }
            '|' => more = true,
            'i' if !is_ident(last) && leading(rest) == "if" => more = true,
            '{' if !comma && !more => return false,
            '(' | '[' | '{' => at = closing(after, i),
            ')' | ']' => {
                comma = false;
                more = false;
            }
            '}' => {
                comma = false;
                more = false;
                // A struct pattern goes on; after a block, another arm may start.
                let next = rest.strip_prefix('}').unwrap_or_default().trim_start();
                if !next.starts_with([')', ']', '}', ',', '|'])
                    && !next.starts_with("=>")
                    && leading(next) != "if"
                {
                    return false;
                }
            }
            _ => {}
        }
        last = c;
    }
    false
}

/// Whether the last `let` of `statement` is a condition's: `if let`, `while let`, `&& let`.
fn conditional_let(statement: &str) -> bool {
    let words = statement.match_indices("let").filter(|(at, word)| {
        let before = statement.get(..*at).unwrap_or_default();
        let after = statement.get(at.saturating_add(word.len())..);
        !before.ends_with(is_ident) && !after.unwrap_or_default().starts_with(is_ident)
    });
    words.last().is_some_and(|(at, _)| {
        let before = statement.get(..at).unwrap_or_default().trim_end();
        before.ends_with("&&") || matches!(ident_before(before), "if" | "while")
    })
}

/// Whether the literal ending `before` sits in a class. Walking out of the groups around it,
/// through `Some(..)`, tuples, slices and the arms of a `match` or `if`, it reaches an
/// attribute, field, binding or macro named for a class, or a parameter of a source's own
/// `fn` named for one. A tuple's element counts only when bound by a tuple pattern naming it.
/// A pattern, a comparison and what is in the condition of an `if` or `match` do not count.
fn class_position(before: &str, after: &str, helpers: &Helpers) -> bool {
    let next = after.trim_start();
    if next.starts_with("==") || next.starts_with("!=") || in_pattern(after) {
        return false;
    }
    let mut depth = 0usize;
    let mut commas = 0usize;
    let mut element = None;
    let mut inside = false;
    // Whether the walk came out of a block or an arm: an `if` or `match` before it is what
    // heads that, and otherwise one whose condition holds the literal.
    let mut headed = false;
    // Every character matched on is ASCII (or a marker), so `i` and `i + 1` are boundaries.
    for (i, c) in before.char_indices().rev() {
        let head = before.get(..i).unwrap_or_default();
        match c {
            CLOSE => inside = true,
            OPEN => inside = false,
            _ if inside => {}
            ')' | ']' | '}' => depth = depth.saturating_add(1),
            '(' | '[' | '{' if depth > 0 => {
                depth = depth.saturating_sub(1);
                headed |= c == '{' && depth == 0;
            }
            ',' if depth == 0 => commas = commas.saturating_add(1),
            '(' | '[' => {
                let head = head.trim_end();
                let name = ident_before(head);
                if c == '(' && name.is_empty() && element.is_none() {
                    element = Some(commas);
                }
                let params = (c == '(' && !name.is_empty() && !head.ends_with('!'))
                    .then(|| {
                        let method = head
                            .get(..head.len().saturating_sub(name.len()))
                            .unwrap_or_default()
                            .trim_end()
                            .ends_with('.');
                        helpers.get(&if method {
                            format!(".{name}")
                        } else {
                            name.to_owned()
                        })
                    })
                    .flatten();
                match params {
                    Some(params) => return params.get(commas).copied().unwrap_or(false),
                    None if names_class(name) => return true,
                    None => {}
                }
                commas = 0;
                headed = false;
            }
            '{' => {
                let head = head.trim_end();
                let statement = statement_of(head);
                let branch = statement.trim() == "else"
                    || statement
                        .split(|c: char| !is_ident(c))
                        .any(|word| word == "match" || word == "if");
                if !branch && (!head.ends_with('=') || head.ends_with("==")) {
                    return false;
                }
                commas = 0;
                headed = true;
            }
            ';' if depth == 0 => return false,
            '=' | ':' if depth == 0 => {
                let next = before.get(i.saturating_add(1)..).unwrap_or_default();
                if c == ':' && (head.ends_with(':') || next.starts_with(':')) {
                    continue;
                }
                if c == '=' && next.starts_with('>') {
                    headed = true;
                    continue;
                }
                if c == '=' && (head.ends_with(['=', '!', '<', '>']) || next.starts_with('=')) {
                    return false;
                }
                if c == ':' && commas > 0 {
                    return false;
                }
                if c == '=' && conditional_let(statement_of(head)) {
                    if headed {
                        continue;
                    }
                    return false;
                }
                if names_class(ident_before(head)) {
                    return true;
                }
                if c == ':' {
                    return false;
                }
                let statement = statement_of(head);
                let pattern = statement.split(':').next().unwrap_or(statement).trim();
                let Some(pattern) = ["let", "const", "static"].iter().find_map(|word| {
                    let rest = pattern
                        .trim_start_matches("pub(crate)")
                        .trim_start_matches("pub")
                        .trim_start();
                    rest.strip_prefix(word)
                        .filter(|rest| rest.starts_with([' ', '(']))
                }) else {
                    return false;
                };
                let pattern = pattern.trim_start();
                let pattern = pattern.strip_prefix("mut ").unwrap_or(pattern);
                return match (pattern.strip_prefix('('), element) {
                    (Some(tuple), Some(at)) => tuple
                        .trim_end_matches(')')
                        .split(',')
                        .nth(at)
                        .is_some_and(names_class),
                    (None, Some(_)) => false,
                    _ => names_class(pattern),
                };
            }
            _ if depth == 0 && is_ident(c) => {
                let end = i.saturating_add(c.len_utf8());
                let ends = !before.get(end..).unwrap_or_default().starts_with(is_ident);
                let word = before.get(..end).map(ident_before).unwrap_or_default();
                if ends && matches!(word, "if" | "match" | "while") && !std::mem::take(&mut headed)
                {
                    return false;
                }
            }
            _ => {}
        }
    }
    false
}

/// The statement `head` ends in: after its last `;`, `{` or `}`.
fn statement_of(head: &str) -> &str {
    match head.rfind([';', '{', '}']) {
        Some(at) => head.get(at.saturating_add(1)..).unwrap_or_default(),
        None => head,
    }
}

pub mod library;
pub mod properties;

#[cfg(test)]
mod tests;
