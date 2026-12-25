//! Finding the packages in an app's dependency graph that ship Sass.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::stop::Stop;
use cargo_metadata::{CargoOpt, DependencyKind, Metadata, MetadataCommand, Package, PackageId};
use terrarium_core::Filesystem;

use crate::class_module::ClassModule;
use crate::resolve::Target;

/// The `[package.metadata.<KEY>]` table a package opts in with.
pub const METADATA_KEY: &str = "trug";

const DEFAULT_DIR: &str = "style";
const DEFAULT_ENTRY: &str = "_index.scss";

/// A package whose stylesheets an app can `@use "pkg:<name>"`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StylePackage {
    /// Cargo's package id, unique across versions.
    pub id: String,
    pub name: String,
    pub version: String,
    /// The package's style directory, normalized: a stylesheet's path compares with it.
    pub dir: PathBuf,
    /// The stylesheet `pkg:<name>` loads, inside `dir`.
    pub entry: PathBuf,
    /// The package's features enabled in this build.
    pub features: BTreeSet<String>,
    /// `[package.metadata.trug.gate]`: each gated stylesheet, resolved to its
    /// path, with the feature that owns it.
    pub gate: BTreeMap<PathBuf, String>,
    /// The packages shipping styles that this one depends on directly, by `pkg:` name, to
    /// their ids. More than one id under a name (renamed dependencies) is ambiguous.
    pub deps: BTreeMap<String, Vec<String>>,
    /// `[package.metadata.trug] classes` and `unstyled`: the library's class module, read.
    pub classes: Option<ClassModule>,
}

/// The packages shipping styles in an app's build, and which one each `pkg:<name>` resolves to.
///
/// From a file in package P's style directory, `pkg:<name>` is P itself when P is
/// `<name>`, else the `<name>` P depends on directly. Anywhere else, or when P does not
/// depend on `<name>`, it is the `<name>` nearest the app in a breadth-first walk of the
/// dependency graph, so the app's direct dependency when it has one. Two at the same
/// distance are ambiguous.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Packages {
    packages: BTreeMap<String, StylePackage>,
    /// For each `pkg:` name, how far from the app the nearest packages by that name are, and
    /// their ids.
    nearest: BTreeMap<String, (usize, Vec<String>)>,
}

impl Packages {
    /// Packages without a dependency graph: each is taken as a direct dependency of the app.
    pub fn new(packages: impl IntoIterator<Item = StylePackage>) -> Self {
        let mut out = Self::default();
        for package in packages {
            out.insert(package, 1);
        }
        out
    }

    fn insert(&mut self, package: StylePackage, depth: usize) {
        let entry = self
            .nearest
            .entry(package.name.clone())
            .or_insert_with(|| (depth, Vec::new()));
        if depth < entry.0 {
            *entry = (depth, Vec::new());
        }
        if depth == entry.0 {
            entry.1.push(package.id.clone());
        }
        self.packages.insert(package.id.clone(), package);
    }

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }

    /// Every package, by name and then version.
    pub fn iter(&self) -> impl Iterator<Item = &StylePackage> {
        let mut all: Vec<_> = self.packages.values().collect();
        all.sort_by(|a, b| {
            let version = |p: &StylePackage| semver::Version::parse(&p.version).ok();
            a.name
                .cmp(&b.name)
                .then_with(|| version(a).cmp(&version(b)))
                .then_with(|| a.version.cmp(&b.version))
                .then_with(|| a.id.cmp(&b.id))
        });
        all.into_iter()
    }

    /// The `pkg:` names that resolve to something.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.nearest.keys().map(String::as_str)
    }

    pub fn get(&self, id: &str) -> Option<&StylePackage> {
        self.packages.get(id)
    }

    /// The package `name` and `version` name, the first by id if more than one does.
    pub fn find(&self, name: &str, version: &str) -> Option<&StylePackage> {
        self.packages
            .values()
            .find(|p| p.name == name && p.version == version)
    }

    /// The package whose style directory holds `path`, the innermost when they nest.
    pub fn containing(&self, path: &Path) -> Option<&StylePackage> {
        self.packages
            .values()
            .filter(|p| path.starts_with(&p.dir))
            .max_by_key(|p| p.dir.components().count())
    }

    /// The package `pkg:<name>` names in a file of package `from` (or the app's, for `None`).
    pub fn resolve<'a>(
        &'a self,
        name: &str,
        from: Option<&'a StylePackage>,
    ) -> Result<&'a StylePackage, Unresolved> {
        let name = normalize(name);
        if let Some(from) = from {
            if from.name == name {
                return Ok(from);
            }
            if let Some(ids) = from.deps.get(&name) {
                return self.one(&name, ids, || {
                    format!("direct dependencies of {} {}", from.name, from.version)
                });
            }
        }
        let Some((depth, ids)) = self.nearest.get(&name) else {
            return Err(Unresolved::Missing(name));
        };
        self.one(&name, ids, || {
            let steps = if *depth == 1 { "step" } else { "steps" };
            format!("{depth} dependency {steps} from the app")
        })
    }

    fn one(
        &self,
        name: &str,
        ids: &[String],
        place: impl FnOnce() -> String,
    ) -> Result<&StylePackage, Unresolved> {
        let found: Vec<_> = ids.iter().filter_map(|id| self.packages.get(id)).collect();
        match found.as_slice() {
            [] => Err(Unresolved::Missing(name.to_owned())),
            [one] => Ok(one),
            _ => Err(Unresolved::Ambiguous {
                name: name.to_owned(),
                versions: found.iter().map(|p| p.version.clone()).collect(),
                place: place(),
            }),
        }
    }
}

/// Why a `pkg:<name>` resolves to no package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unresolved {
    /// No package by that name ships styles.
    Missing(String),
    /// More than one version of it is equally near.
    Ambiguous {
        name: String,
        versions: Vec<String>,
        /// Where they tie, as "direct dependencies of x 1.0.0".
        place: String,
    },
}

impl fmt::Display for Unresolved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unresolved::Missing(name) => write!(f, "no package named {name} ships styles"),
            Unresolved::Ambiguous {
                name,
                versions,
                place,
            } => {
                let versions = versions
                    .iter()
                    .map(|v| format!("{name} {v}"))
                    .collect::<Vec<_>>()
                    .join(" and ");
                write!(
                    f,
                    "pkg:{name} is ambiguous: {versions} ship styles and are both {place}; \
                     depend on the one you mean directly"
                )
            }
        }
    }
}

/// How to ask cargo for the app's dependency graph: the same flags the app is built with.
#[derive(Clone, Debug, Default)]
pub struct Query {
    pub manifest_path: Option<PathBuf>,
    pub target: Option<String>,
    pub features: Vec<String>,
    pub all_features: bool,
    pub no_default_features: bool,
    pub locked: bool,
    pub offline: bool,
    /// Ends cargo, and whatever else a build with this runs.
    pub stop: Stop,
}

/// Runs `command` as [`MetadataCommand::exec`] does, but so that `stop` ends it.
pub(crate) fn metadata(
    command: &MetadataCommand,
    stop: &Stop,
) -> Result<Metadata, cargo_metadata::Error> {
    let output = stop.output(&mut command.cargo_command())?;
    if !output.status.success() {
        let stderr = String::from_utf8(output.stderr)?;
        return Err(cargo_metadata::Error::CargoMetadata { stderr });
    }
    let stdout = std::str::from_utf8(&output.stdout)?;
    let json = stdout.lines().find(|line| line.starts_with('{'));
    MetadataCommand::parse(json.ok_or(cargo_metadata::Error::NoJson)?)
}

#[derive(Debug)]
pub enum Error {
    Cargo(cargo_metadata::Error),
    /// A package's `[package.metadata.trug]` that is malformed.
    Metadata {
        package: String,
        message: String,
    },
    /// A style directory or entry that isn't there.
    Missing {
        package: String,
        path: PathBuf,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Cargo(error) => write!(f, "cargo metadata: {error}"),
            Error::Metadata { package, message } => {
                write!(f, "{package}: [package.metadata.{METADATA_KEY}]: {message}")
            }
            Error::Missing { package, path } => {
                write!(f, "{package}: {} does not exist", path.display())
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<cargo_metadata::Error> for Error {
    fn from(error: cargo_metadata::Error) -> Self {
        Error::Cargo(error)
    }
}

impl Query {
    /// The app's dependency graph, with the features its build enables on each package it
    /// reaches through normal dependencies.
    pub fn metadata(&self) -> Result<Metadata, Error> {
        let mut command = MetadataCommand::new();
        if let Some(path) = &self.manifest_path {
            command.manifest_path(path);
        }
        if self.all_features {
            command.features(CargoOpt::AllFeatures);
        }
        if self.no_default_features {
            command.features(CargoOpt::NoDefaultFeatures);
        }
        if !self.features.is_empty() {
            command.features(CargoOpt::SomeFeatures(self.features.clone()));
        }
        let mut other = Vec::new();
        if let Some(target) = &self.target {
            other.extend(["--filter-platform".to_owned(), target.clone()]);
        }
        if self.locked {
            other.push("--locked".to_owned());
        }
        if self.offline {
            other.push("--offline".to_owned());
        }
        command.other_options(other);
        let mut metadata = metadata(&command, &self.stop)?;
        self.narrow_features(&mut metadata)?;
        Ok(metadata)
    }

    /// `cargo metadata` joins the features every workspace member and dev-dependency enables;
    /// `cargo tree` resolves those of one package's build. It is asked only when a package
    /// shipping styles has features, and there is one app: not for a virtual manifest.
    fn narrow_features(&self, metadata: &mut Metadata) -> Result<(), Error> {
        let ships = |package: &Package| {
            let table = package.metadata.get(METADATA_KEY);
            table.is_some_and(crate::modules::ships_styles) && !package.features.is_empty()
        };
        let Some(resolve) = &mut metadata.resolve else {
            return Ok(());
        };
        let Some(root) = &resolve.root else {
            return Ok(());
        };
        if !metadata.packages.iter().any(ships) {
            return Ok(());
        }
        let tree = self.tree(root)?;
        let mut enabled = BTreeMap::<&PackageId, BTreeSet<&str>>::new();
        for line in tree.lines() {
            let Some((package, features)) = line.split_once('|') else {
                continue;
            };
            // Marks a package listed before.
            let features = features.strip_suffix(" (*)").unwrap_or(features);
            // Built for the host too, a package is listed with those features as well.
            for package in tree_packages(package, &metadata.packages) {
                let enabled = enabled.entry(&package.id).or_default();
                enabled.extend(features.split(',').filter(|feature| !feature.is_empty()));
            }
        }
        for node in &mut resolve.nodes {
            if let Some(enabled) = enabled.get(&node.id) {
                node.features
                    .retain(|feature| enabled.contains(feature.as_str()));
            }
        }
        Ok(())
    }

    /// `cargo tree`'s `package|features` lines for the build of `root`.
    fn tree(&self, root: &PackageId) -> Result<String, Error> {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut command = std::process::Command::new(cargo);
        command.args(["tree", "--edges", "normal", "--prefix", "none"]);
        command.args(["--format", "{p}|{f}", "--color", "never"]);
        command.args(["--package", &root.repr]);
        if let Some(path) = &self.manifest_path {
            command.arg("--manifest-path").arg(path);
        }
        if let Some(target) = &self.target {
            command.args(["--target", target]);
        }
        if !self.features.is_empty() {
            command.args(["--features", &self.features.join(",")]);
        }
        for (on, flag) in [
            (self.all_features, "--all-features"),
            (self.no_default_features, "--no-default-features"),
            (self.locked, "--locked"),
            (self.offline, "--offline"),
        ] {
            if on {
                command.arg(flag);
            }
        }
        let output = self
            .stop
            .output(&mut command)
            .map_err(cargo_metadata::Error::Io)?;
        if !output.status.success() {
            let stderr = format!("cargo tree: {}", String::from_utf8_lossy(&output.stderr));
            return Err(cargo_metadata::Error::CargoMetadata { stderr }.into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    pub fn packages(&self, fs: &Filesystem) -> Result<Packages, Error> {
        style_packages(fs, &self.metadata()?)
    }
}

/// The packages `text`, as `cargo tree` names one (`name v1.0.0 (source)`), stands for: one,
/// or each by that name and version when its source tells none of them apart.
fn tree_packages<'m>(text: &str, packages: &'m [Package]) -> Vec<&'m Package> {
    let mut words = text.splitn(3, ' ');
    let (Some(name), Some(version)) = (words.next(), words.next()) else {
        return Vec::new();
    };
    let version = version.strip_prefix('v').unwrap_or(version);
    let source = words.next().unwrap_or_default();
    let source = source.strip_prefix("(proc-macro)").unwrap_or(source).trim();
    let source = source
        .strip_prefix('(')
        .and_then(|source| source.strip_suffix(')'));
    let named: Vec<&Package> = packages
        .iter()
        .filter(|p| p.name.as_str() == name && p.version.to_string() == version)
        .collect();
    let same = |package: &&&Package| match (&package.source, source) {
        // The app's directory, or a shortened revision.
        (None, Some(dir)) => package.manifest_path.parent().is_some_and(|d| d == dir),
        (Some(from), Some(url)) => from
            .repr
            .strip_prefix("git+")
            .is_some_and(|from| from.starts_with(url)),
        (Some(from), None) => from.is_crates_io(),
        (None, None) => false,
    };
    match named.iter().find(same) {
        Some(package) => vec![package],
        None => named,
    }
}

/// The opted-in packages the app (the resolve's root, or every workspace member of a
/// virtual manifest) reaches through normal dependencies, itself included, with the graph
/// between them that `pkg:` resolves names by.
pub fn style_packages(fs: &Filesystem, metadata: &Metadata) -> Result<Packages, Error> {
    let Some(resolve) = &metadata.resolve else {
        return Ok(Packages::default());
    };
    let nodes: HashMap<&PackageId, _> = resolve.nodes.iter().map(|node| (&node.id, node)).collect();
    let packages: HashMap<&PackageId, &Package> = metadata
        .packages
        .iter()
        .map(|package| (&package.id, package))
        .collect();
    fn normal(node: &cargo_metadata::Node) -> Vec<&PackageId> {
        node.deps
            .iter()
            .filter(|dep| {
                dep.dep_kinds
                    .iter()
                    .any(|kind| kind.kind == DependencyKind::Normal)
            })
            .map(|dep| &dep.pkg)
            .collect()
    }

    let mut queue: VecDeque<(&PackageId, usize)> = match &resolve.root {
        Some(root) => VecDeque::from([(root, 0)]),
        None => metadata
            .workspace_members
            .iter()
            .map(|id| (id, 0))
            .collect(),
    };
    let mut seen: BTreeSet<&PackageId> = queue.iter().map(|(id, _)| *id).collect();
    let mut found = Vec::new();

    while let Some((id, depth)) = queue.pop_front() {
        let Some(node) = nodes.get(id) else { continue };
        if let Some(package) = packages.get(id)
            && let Some(style) = style_package(fs, package, &node.features)?
        {
            found.push((style, depth, normal(node)));
        }
        for dep in normal(node) {
            if seen.insert(dep) {
                queue.push_back((dep, depth.saturating_add(1)));
            }
        }
    }

    let names: HashMap<String, String> = found
        .iter()
        .map(|(style, ..)| (style.id.clone(), style.name.clone()))
        .collect();
    let mut out = Packages::default();
    for (mut style, depth, deps) in found {
        for dep in deps {
            if let Some(name) = names.get(&dep.repr) {
                style
                    .deps
                    .entry(name.clone())
                    .or_default()
                    .push(dep.repr.clone());
            }
        }
        out.insert(style, depth);
    }
    Ok(out)
}

/// A package of the app's dependency graph, as a module's `pkg:<crate>` grant sees it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Dependency {
    pub version: String,
    /// The directory of its `Cargo.toml`.
    pub dir: PathBuf,
    /// Its `[package.metadata.trug]` table, `null` without one.
    pub metadata: serde_json::Value,
}

/// For each normalized crate name, the packages by that name nearest `from` in a
/// breadth-first walk over normal dependencies, `from` included: one, or more when
/// they tie. `from` is the app's package; without one, the resolve's root or the
/// workspace members.
pub fn dependencies(
    metadata: &Metadata,
    from: Option<&PackageId>,
) -> BTreeMap<String, Vec<Dependency>> {
    let mut out: BTreeMap<String, (usize, Vec<Dependency>)> = BTreeMap::new();
    let Some(resolve) = &metadata.resolve else {
        return BTreeMap::new();
    };
    let nodes: HashMap<&PackageId, _> = resolve.nodes.iter().map(|node| (&node.id, node)).collect();
    let packages: HashMap<&PackageId, &Package> = metadata
        .packages
        .iter()
        .map(|package| (&package.id, package))
        .collect();
    let mut queue: VecDeque<(&PackageId, usize)> = match from.or(resolve.root.as_ref()) {
        Some(root) => VecDeque::from([(root, 0)]),
        None => metadata
            .workspace_members
            .iter()
            .map(|id| (id, 0))
            .collect(),
    };
    let mut seen: BTreeSet<&PackageId> = queue.iter().map(|(id, _)| *id).collect();
    while let Some((id, depth)) = queue.pop_front() {
        let Some(node) = nodes.get(id) else { continue };
        if let Some(package) = packages.get(id) {
            let entry = out
                .entry(normalize(&package.name))
                .or_insert_with(|| (depth, Vec::new()));
            if entry.0 == depth {
                entry.1.push(Dependency {
                    version: package.version.to_string(),
                    dir: package
                        .manifest_path
                        .parent()
                        .map(|dir| dir.as_std_path().to_path_buf())
                        .unwrap_or_default(),
                    metadata: package
                        .metadata
                        .get(METADATA_KEY)
                        .cloned()
                        .unwrap_or_default(),
                });
            }
        }
        for dep in &node.deps {
            let normal = dep
                .dep_kinds
                .iter()
                .any(|kind| kind.kind == DependencyKind::Normal);
            if normal && seen.insert(&dep.pkg) {
                queue.push_back((&dep.pkg, depth.saturating_add(1)));
            }
        }
    }
    out.into_iter()
        .map(|(name, (_, found))| (name, found))
        .collect()
}

fn style_package<F: AsRef<str>>(
    fs: &Filesystem,
    package: &Package,
    features: &[F],
) -> Result<Option<StylePackage>, Error> {
    let Some(table) = package.metadata.get(METADATA_KEY) else {
        return Ok(None);
    };
    let name = package.name.to_string();
    let field = |key: &str, default: &str| -> Result<String, Error> {
        match table.get(key) {
            None => Ok(default.to_owned()),
            Some(serde_json::Value::String(value)) => Ok(value.clone()),
            Some(_) => Err(Error::Metadata {
                package: name.clone(),
                message: format!("`{key}` must be a string"),
            }),
        }
    };
    if !table.is_object() {
        return Err(Error::Metadata {
            package: name,
            message: "must be a table".to_owned(),
        });
    }
    if !crate::modules::ships_styles(table) {
        return Ok(None);
    }
    let root = package
        .manifest_path
        .parent()
        .map(|dir| dir.as_std_path().to_path_buf())
        .unwrap_or_default();
    let dir = crate::inputs::normalize(&root.join(field("dir", DEFAULT_DIR)?));
    let entry = crate::inputs::normalize(&dir.join(field("entry", DEFAULT_ENTRY)?));
    for path in [&dir, &entry] {
        if !fs.exists(path) {
            return Err(Error::Missing {
                package: name,
                path: path.clone(),
            });
        }
    }
    let gate = gate(fs, package, &name, &dir, table.get("gate"))?;
    let classes = class_module(fs, package, &name, &root, table)?;
    Ok(Some(StylePackage {
        id: package.id.repr.clone(),
        name: normalize(&name),
        version: package.version.to_string(),
        dir,
        entry,
        features: features
            .iter()
            .map(|feature| feature.as_ref().to_owned())
            .collect(),
        gate,
        deps: BTreeMap::new(),
        classes,
    }))
}

/// `classes` and `unstyled`, the file read. `unstyled` needs `classes`.
fn class_module(
    fs: &Filesystem,
    package: &Package,
    name: &str,
    root: &Path,
    table: &serde_json::Value,
) -> Result<Option<ClassModule>, Error> {
    let error = |message: String| Error::Metadata {
        package: name.to_owned(),
        message,
    };
    let unstyled = match table.get("unstyled") {
        None => Vec::new(),
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| error("`unstyled` must be an array of class names".to_owned()))?,
        Some(_) => {
            return Err(error(
                "`unstyled` must be an array of class names".to_owned(),
            ));
        }
    };
    let file = match table.get("classes") {
        None if unstyled.is_empty() => return Ok(None),
        None => return Err(error("`unstyled` needs `classes`".to_owned())),
        Some(serde_json::Value::String(file)) => file,
        Some(_) => return Err(error("`classes` must be a path".to_owned())),
    };
    let path = root.join(file);
    let text = fs
        .read_to_string(&path)
        .map_err(|e| error(format!("classes: {}: {e}", path.display())))?;
    let lib = package
        .targets
        .iter()
        .find(|target| crate::check::is_lib(target));
    let (crate_name, module) = match lib {
        Some(lib) => {
            let root = lib.src_path.as_std_path();
            let dir = root.parent().unwrap_or(Path::new(""));
            (
                lib.name.replace('-', "_"),
                crate::class_module::module_path(dir, root, &path),
            )
        }
        None => (name.replace('-', "_"), Vec::new()),
    };
    Ok(Some(ClassModule {
        consts: crate::class_module::consts(&text),
        path,
        crate_name,
        module,
        unstyled,
    }))
}

fn gate(
    fs: &Filesystem,
    package: &Package,
    name: &str,
    dir: &Path,
    table: Option<&serde_json::Value>,
) -> Result<BTreeMap<PathBuf, String>, Error> {
    let error = |message: String| Error::Metadata {
        package: name.to_owned(),
        message,
    };
    let Some(table) = table else {
        return Ok(BTreeMap::new());
    };
    let Some(table) = table.as_object() else {
        return Err(error("`gate` must be a table".to_owned()));
    };
    let mut gate = BTreeMap::new();
    for (file, feature) in table {
        let Some(feature) = feature.as_str() else {
            return Err(error(format!("gate.{file}: must be a feature name")));
        };
        if !package.features.contains_key(feature) {
            return Err(error(format!("gate.{file}: no feature named {feature}")));
        }
        if file.starts_with('/') || file.split('/').any(|part| part == "..") {
            return Err(error(format!(
                "gate.{file}: must stay inside {}",
                dir.display()
            )));
        }
        let mut miscased = Vec::new();
        let found = Target::new(dir, file)
            .find(fs, false, &mut miscased)
            .map_err(|e| error(format!("gate.{file}: {e}")))?
            .ok_or_else(|| {
                error(match miscased.first() {
                    Some(miscased) => format!("gate.{file}: {miscased}"),
                    None => format!("gate.{file}: no such stylesheet in {}", dir.display()),
                })
            })?;
        gate.insert(found, feature.to_owned());
    }
    Ok(gate)
}

/// crates.io treats `-` and `_` alike, so `pkg:` does too.
pub fn normalize(name: &str) -> String {
    name.replace('_', "-")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Packages, StylePackage, Unresolved, style_packages};

    fn two() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/two")
    }

    /// `tests/fixtures/two/metadata.json`, `cargo metadata` of `two/app`:
    ///
    /// ```text
    /// app ─┬─ mid-a ─┬─ x 1.0.0
    ///      │         └─ w 1.0.0
    ///      └─ mid-b ─┬─ x 2.0.0
    ///                └─ deep ── w 2.0.0
    /// ```
    ///
    /// Every package but `app` and `deep` ships styles.
    fn packages() -> Packages {
        let dir = serde_json::to_string(&two().to_string_lossy()).unwrap();
        let dir = dir.trim_matches('"');
        let json = std::fs::read_to_string(two().join("metadata.json")).unwrap();
        let metadata = serde_json::from_str(&json.replace("{two}", dir)).unwrap();
        style_packages(&terrarium::Real::new().into(), &metadata).unwrap()
    }

    fn by<'a>(packages: &'a Packages, name: &str, version: &str) -> &'a StylePackage {
        packages.find(name, version).unwrap()
    }

    fn version(found: Result<&StylePackage, Unresolved>) -> String {
        let found = found.unwrap();
        format!("{} {}", found.name, found.version)
    }

    #[test]
    fn lists_every_version() {
        let packages = packages();
        let all: Vec<_> = packages
            .iter()
            .map(|p| format!("{} {}", p.name, p.version))
            .collect();
        assert_eq!(
            all,
            [
                "mid-a 0.1.0",
                "mid-b 0.1.0",
                "w 1.0.0",
                "w 2.0.0",
                "x 1.0.0",
                "x 2.0.0"
            ]
        );
        let mid_a = by(&packages, "mid-a", "0.1.0");
        assert_eq!(mid_a.deps.keys().collect::<Vec<_>>(), ["w", "x"]);
        // deep ships no styles, so mid-b's only style dependency is x.
        let mid_b = by(&packages, "mid-b", "0.1.0");
        assert_eq!(mid_b.deps.keys().collect::<Vec<_>>(), ["x"]);
    }

    #[test]
    fn from_a_package_its_direct_dependency() {
        let packages = packages();
        let mid_a = by(&packages, "mid-a", "0.1.0");
        let mid_b = by(&packages, "mid-b", "0.1.0");
        assert_eq!(version(packages.resolve("x", Some(mid_a))), "x 1.0.0");
        assert_eq!(version(packages.resolve("x", Some(mid_b))), "x 2.0.0");
        assert_eq!(version(packages.resolve("w", Some(mid_a))), "w 1.0.0");
    }

    #[test]
    fn a_package_names_itself() {
        let packages = packages();
        let x2 = by(&packages, "x", "2.0.0");
        assert_eq!(version(packages.resolve("x", Some(x2))), "x 2.0.0");
    }

    #[test]
    fn otherwise_the_nearest() {
        let packages = packages();
        // w 1.0.0 is two steps from app, w 2.0.0 three.
        assert_eq!(version(packages.resolve("w", None)), "w 1.0.0");
        // mid-b reaches w only through deep, which ships no styles.
        let mid_b = by(&packages, "mid-b", "0.1.0");
        assert_eq!(version(packages.resolve("w", Some(mid_b))), "w 1.0.0");
        assert_eq!(version(packages.resolve("mid_a", None)), "mid-a 0.1.0");
    }

    #[test]
    fn a_tie_names_both_versions() {
        let packages = packages();
        let error = packages.resolve("x", None).unwrap_err();
        assert_eq!(
            error,
            Unresolved::Ambiguous {
                name: "x".into(),
                versions: vec!["1.0.0".into(), "2.0.0".into()],
                place: "2 dependency steps from the app".into(),
            }
        );
        let message = error.to_string();
        assert!(message.contains("x 1.0.0 and x 2.0.0"), "{message}");
        // From a package that depends on neither, the tie stands.
        let w1 = by(&packages, "w", "1.0.0");
        assert!(packages.resolve("x", Some(w1)).is_err());
    }

    #[test]
    fn packages_as_cargo_tree_names_them() {
        let json = std::fs::read_to_string(two().join("metadata.json")).unwrap();
        let mut metadata: cargo_metadata::Metadata =
            serde_json::from_str(&json.replace("{two}", "/two")).unwrap();
        let x1 = metadata
            .packages
            .iter()
            .position(|p| p.name.as_str() == "x" && p.version.major == 1)
            .unwrap();
        // The same crate from a git fork and from crates.io.
        for (id, source) in [
            ("git", "git+https://example.com/x?branch=a#0123456789abcdef"),
            (
                "crates.io",
                "registry+https://github.com/rust-lang/crates.io-index",
            ),
        ] {
            let mut package = metadata.packages[x1].clone();
            package.id.repr = id.into();
            package.source = Some(cargo_metadata::Source {
                repr: source.into(),
            });
            metadata.packages.push(package);
        }
        let ids = |text: &str| -> Vec<&str> {
            super::tree_packages(text, &metadata.packages)
                .iter()
                .map(|p| p.id.repr.as_str())
                .collect()
        };
        let path = "path+file:///two/x1#x@1.0.0";
        assert_eq!(ids("x v1.0.0 (/two/x1)"), [path]);
        assert_eq!(ids("x v1.0.0 (proc-macro) (/two/x1)"), [path]);
        assert_eq!(
            ids("x v1.0.0 (https://example.com/x?branch=a#01234567)"),
            ["git"]
        );
        assert_eq!(ids("x v1.0.0"), ["crates.io"]);
        assert_eq!(
            ids("x v1.0.0 (registry `other`)"),
            [path, "git", "crates.io"]
        );
        assert_eq!(ids("x v3.0.0"), [""; 0]);
        assert_eq!(ids(""), [""; 0]);
    }

    #[test]
    fn missing() {
        let packages = packages();
        assert_eq!(
            packages.resolve("nope", None).unwrap_err(),
            Unresolved::Missing("nope".into())
        );
    }

    #[test]
    fn containing_file() {
        let packages = packages();
        let file = two().join("x2/style/_index.scss");
        let found = packages.containing(&file).unwrap();
        assert_eq!(
            (found.name.as_str(), found.version.as_str()),
            ("x", "2.0.0")
        );
        assert!(
            packages
                .containing(&two().join("app/style/app.scss"))
                .is_none()
        );
    }
}
