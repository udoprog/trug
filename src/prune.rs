//! `[style] prune`: drops a library's rules for the classes no reached code writes.
//!
//! Only libraries declaring a class module (see [`crate::class_module`]) are pruned. Their
//! Rust is read as modules: each file under the lib target's directory is one. A module is
//! *reached* when one of its `pub` items (at the top of the file or in an inline module), or a
//! type of the library an `impl` in it is for, is named by the app's sources (its own targets,
//! `[style] sources` and `[style] crates`, and the crates between the app and a library) or by
//! a reached module. The crate root, the class module's own code and a module which exports
//! nothing readable are always reached; a re-export (`pub use`) or a `mod` item reaches
//! nothing by itself. A library class is kept when a source or a reached module writes it, by
//! one of its constants or as a literal (a literal ending in `-` that starts it counts, for
//! classes built with `format!`), when no module writes it at all, when a `[style] dynamic` or
//! `foreign` pattern matches it, or when the app's own Sass spells it out: the app's rules are
//! never pruned.
//!
//! The reading is lexical, like `trug check`'s: an item whose name only a macro writes reaches
//! nothing, so classes it writes need `[style] dynamic`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use cargo_metadata::{DependencyKind, Metadata, PackageId};

use crate::check::{CLOSE, OPEN};
use crate::class_module::ClassModule;
use crate::classes::matches;
use crate::config::Style;
use crate::inputs::Inputs;
use crate::packages::Packages;
use crate::source::{Item, attributes, impl_header, items, module_tree};

/// What pruning dropped from one stylesheet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    /// The library classes no rule styles any more.
    pub classes: Vec<String>,
    /// The rules dropped whole.
    pub rules: usize,
    /// The bytes dropped from the compiled CSS.
    pub bytes: u64,
}

/// A library's Rust, read for reach.
#[derive(Debug)]
struct Library {
    /// Each class's constants, by class.
    names: BTreeMap<String, Vec<String>>,
    /// The common start of the module's classes, through its last `-`: a literal no longer
    /// than it (`"sockel-"`) builds no particular class.
    stem: usize,
}

/// What a file of a library's Rust is to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    ClassModule,
    Root,
    /// A module the crate root leads to.
    Module,
    /// A file under the root's directory it does not lead to, such as another target's.
    Loose,
}

/// One file of a library's Rust, or a part of one reached by a name of its own.
#[derive(Debug, Default)]
struct Module {
    /// Its `pub` items.
    exports: BTreeSet<String>,
    /// The header of each of its `impl`s.
    impls: Vec<Impl>,
    /// The types and the traits it declares.
    types: BTreeSet<String>,
    traits: BTreeSet<String>,
    /// The identifiers it names.
    idents: BTreeSet<String>,
    /// The words of its string literals.
    literals: BTreeSet<String>,
    /// Whether it is reached when it exports nothing.
    open: bool,
}

/// The names in an `impl`'s header.
#[derive(Debug)]
struct Impl {
    of: BTreeSet<String>,
    on: BTreeSet<String>,
}

/// What `[style] prune` reads once per build: the libraries' Rust and the app's.
#[derive(Debug)]
pub(crate) struct Pruner {
    libraries: Vec<Library>,
    modules: Vec<Module>,
    /// Whether each module is reached.
    reached: Vec<bool>,
    app_idents: BTreeSet<String>,
    app_literals: BTreeSet<String>,
    allowed: Vec<String>,
    /// The Rust files read and the directories listed.
    inputs: Inputs,
}

impl Pruner {
    /// The pruner for `packages` (the app's, `app`, left out), or `None` when no library
    /// declares a class module. `roots` are the app's sources, `skip` files not to read as
    /// the app's (its generated `[style] classes`).
    pub(crate) fn new(
        metadata: &Metadata,
        packages: &Packages,
        app: Option<&str>,
        roots: &[PathBuf],
        skip: Option<&Path>,
        style: &Style,
    ) -> Result<Option<Self>, String> {
        let mut libraries = Vec::new();
        let mut ids = BTreeSet::new();
        let mut inputs = Inputs::new();
        let mut lib_files = Vec::new();
        let mut module_files = BTreeSet::new();
        for package in packages.iter() {
            if Some(package.id.as_str()) == app {
                continue;
            }
            let Some(module) = &package.classes else {
                continue;
            };
            module_files.insert(canonical(&module.path));
            let target = metadata
                .packages
                .iter()
                .find(|p| p.id.repr == package.id)
                .and_then(|p| p.targets.iter().find(|t| crate::check::is_lib(t)));
            if let Some(target) = target {
                let root = target.src_path.as_std_path();
                if let Some(dir) = root.parent() {
                    lib_files.push((dir.to_owned(), canonical(root)));
                }
            }
            ids.insert(package.id.as_str());
            libraries.push(module);
        }
        if libraries.is_empty() {
            return Ok(None);
        }

        let mut modules = Vec::new();
        for path in &module_files {
            modules.push((Role::ClassModule, code(path, &mut inputs)?));
        }
        for (dir, root) in &lib_files {
            let mut files = BTreeSet::new();
            rust_files(dir, &mut files, &mut inputs)?;
            let mut codes = BTreeMap::new();
            for file in files {
                let code = code(&file, &mut inputs)?;
                codes.insert(file, code);
            }
            let tree = module_tree(root, &codes);
            for (file, code) in codes {
                if module_files.contains(&file) {
                    continue;
                }
                let role = if file == *root {
                    Role::Root
                } else if tree.contains(&file) {
                    Role::Module
                } else {
                    Role::Loose
                };
                modules.push((role, code));
            }
        }

        let skip = skip.map(canonical);
        let mut files = BTreeSet::new();
        for root in roots {
            rust_files(root, &mut files, &mut inputs)?;
        }
        for dir in between(metadata, app, &ids) {
            rust_files(&dir, &mut files, &mut inputs)?;
        }
        let mut app = Vec::new();
        for file in files {
            if skip.as_ref() == Some(&file) || module_files.contains(&file) {
                continue;
            }
            app.push(code(&file, &mut inputs)?);
        }
        let allowed = style.dynamic.iter().chain(&style.foreign).cloned();
        let mut pruner = Self::read(&libraries, &modules, &app, allowed.collect());
        pruner.inputs = inputs;
        Ok(Some(pruner))
    }

    /// The pruner for the class modules `libraries`, the code of their crates' files, the
    /// app's code, and the `dynamic` and `foreign` patterns.
    fn read(
        libraries: &[&ClassModule],
        files: &[(Role, String)],
        app: &[String],
        allowed: Vec<String>,
    ) -> Self {
        let mut modules: Vec<Module> = files
            .iter()
            .flat_map(|(role, code)| Module::read(*role, code))
            .collect();
        export_impls(&mut modules);
        let app = app.join("\n");
        let app_idents = idents(&app);
        let app_literals = literals(&app);

        let mut names = app_idents.clone();
        let mut reached = Vec::new();
        for module in &modules {
            let open = module.open && module.exports.is_empty();
            if open {
                names.extend(module.idents.iter().cloned());
            }
            reached.push(open);
        }
        loop {
            let mut changed = false;
            for (module, reached) in modules.iter().zip(&mut reached) {
                if !*reached && module.exports.iter().any(|name| names.contains(name)) {
                    *reached = true;
                    changed = true;
                    names.extend(module.idents.iter().cloned());
                }
            }
            if !changed {
                break;
            }
        }
        Self {
            libraries: libraries
                .iter()
                .map(|module| Library::new(module))
                .collect(),
            modules,
            reached,
            app_idents,
            app_literals,
            allowed,
            inputs: Inputs::new(),
        }
    }

    /// The Rust files read and the directories listed, for a step's inputs.
    pub(crate) fn inputs(&self) -> &Inputs {
        &self.inputs
    }

    /// The library classes among `styled` that no reached code writes.
    pub(crate) fn unreached(&self, styled: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for library in &self.libraries {
            for (class, names) in &library.names {
                if !styled.contains(class) || !self.drops(library, class, names) {
                    continue;
                }
                out.insert(class.clone());
            }
        }
        out
    }

    /// Whether `class` of `library`, with constants `names`, is written by nothing reached.
    fn drops(&self, library: &Library, class: &str, names: &[String]) -> bool {
        if self.allowed.iter().any(|pattern| matches(pattern, class)) {
            return false;
        }
        let named = |idents: &BTreeSet<String>| names.iter().any(|name| idents.contains(name));
        let built = |words: &BTreeSet<String>| {
            words.contains(class)
                || words.iter().any(|word| {
                    word.len() > library.stem && word.ends_with('-') && class.starts_with(word)
                })
        };
        if named(&self.app_idents) || built(&self.app_literals) {
            return false;
        }
        let writes = |module: &Module| named(&module.idents) || module.literals.contains(class);
        if !self.modules.iter().any(writes) {
            return false;
        }
        !self
            .modules
            .iter()
            .zip(&self.reached)
            .any(|(module, reached)| *reached && (writes(module) || built(&module.literals)))
    }
}

impl Library {
    fn new(module: &ClassModule) -> Self {
        let mut names = BTreeMap::<String, Vec<String>>::new();
        for (name, class) in &module.consts {
            names.entry(class.clone()).or_default().push(name.clone());
        }
        let stem = common_stem(names.keys().map(String::as_str));
        Self { names, stem }
    }
}

/// The length of the common start of `classes` through its last `-`.
fn common_stem<'a>(mut classes: impl Iterator<Item = &'a str>) -> usize {
    let Some(first) = classes.next() else {
        return 0;
    };
    let mut common = first;
    for class in classes {
        let same = common
            .char_indices()
            .zip(class.chars())
            .find(|((_, a), b)| a != b)
            .map_or(common.len().min(class.len()), |((at, _), _)| at);
        common = common.get(..same).unwrap_or_default();
    }
    common.rfind('-').map_or(0, |at| at.saturating_add(1))
}

impl Module {
    /// What is in `code`, a file of a library: the file, and apart from it each name it
    /// re-exports another item by and, in the class module, each constant naming no one class
    /// (a list of them), all reached by their own names.
    fn read(role: Role, code: &str) -> Vec<Self> {
        let without;
        let code = match role {
            Role::ClassModule => {
                without = crate::class_module::without_consts(code);
                without.as_str()
            }
            _ => code,
        };
        let mut out = Vec::new();
        let mut file = Self {
            open: role != Role::Loose,
            ..Self::default()
        };
        let mut own = String::with_capacity(code.len());
        let mut at = 0usize;
        for item in items(code) {
            let text = code.get(item.range.clone()).unwrap_or_default();
            let apart = match item.kind {
                "mod" => true,
                "use" => item.public,
                "const" | "static" => role == Role::ClassModule,
                _ => false,
            };
            if apart {
                own.push_str(code.get(at..item.range.start).unwrap_or_default());
                own.push('\n');
                at = item.range.end;
            }
            match item.kind {
                "use" if apart => {
                    let renamed = crate::check::imports(text)
                        .into_iter()
                        .filter(|(name, path)| path.last() != Some(name));
                    out.extend(renamed.map(|(name, path)| Self {
                        exports: [name.to_owned()].into(),
                        idents: path.into_iter().map(str::to_owned).collect(),
                        ..Self::default()
                    }));
                }
                "const" | "static" if apart => {
                    let mut idents = idents(text);
                    idents.remove(item.name);
                    // One class, which is private.
                    if !is_string(text) {
                        out.push(Self {
                            exports: [item.name.to_owned()].into(),
                            idents,
                            literals: literals(text),
                            ..Self::default()
                        });
                    }
                }
                _ => file.declare(&item),
            }
        }
        own.push_str(code.get(at..).unwrap_or_default());
        file.idents = idents(&own);
        file.literals = literals(&own);
        // Whatever they export, these are always reached.
        if matches!(role, Role::ClassModule | Role::Root) {
            file.exports.clear();
            file.impls.clear();
        }
        out.push(file);
        out
    }

    fn declare(&mut self, item: &Item<'_>) {
        match item.kind {
            "mod" | "use" => return,
            "impl" => {
                let (of, on) = impl_header(item.head);
                self.impls.push(Impl {
                    of: of.map(idents).unwrap_or_default(),
                    on: idents(on),
                });
                return;
            }
            "enum" | "struct" | "type" | "union" => {
                self.types.insert(item.name.to_owned());
            }
            "trait" => {
                self.traits.insert(item.name.to_owned());
            }
            _ => {}
        }
        if !item.public {
            return;
        }
        if !item.name.is_empty() {
            self.exports.insert(item.name.to_owned());
        }
        if item.kind != "fn" {
            return;
        }
        // `#[function_component(Card)]` declares `Card`.
        for attribute in attributes(item.head).0 {
            if let Some((path, name)) = attribute.split_once('(')
                && path.trim_end().ends_with("component")
                && let Some(name) = name.strip_suffix(')')
                && let name = name.trim()
                && !name.is_empty()
                && name.chars().all(|c| c.is_alphanumeric() || c == '_')
            {
                self.exports.insert(name.to_owned());
                self.types.insert(name.to_owned());
            }
        }
    }
}

/// Whether the constant `item` is one string literal.
fn is_string(item: &str) -> bool {
    attributes(item)
        .1
        .split_once('=')
        .and_then(|(_, value)| value.trim_start().strip_prefix(OPEN))
        .and_then(|value| value.split_once(CLOSE))
        .is_some_and(|(_, after)| after.trim_start().starts_with(';'))
}

/// Has each module export what its `impl`s are of: the types of the libraries they are for,
/// else the ones their traits' arguments name, else the libraries' traits. Those the module
/// declares itself say nothing new: it exports them already, or they are private.
fn export_impls(modules: &mut [Module]) {
    let types: BTreeSet<String> = modules.iter().flat_map(|m| m.types.clone()).collect();
    let traits: BTreeSet<String> = modules.iter().flat_map(|m| m.traits.clone()).collect();
    for module in modules {
        for Impl { of, on } in &module.impls {
            let names = [(on, &types), (of, &types), (of, &traits)]
                .into_iter()
                .map(|(names, known)| names.intersection(known).collect::<Vec<_>>())
                .find(|names| !names.is_empty())
                .unwrap_or_default();
            for name in names {
                if !module.types.contains(name) && !module.traits.contains(name) {
                    module.exports.insert(name.clone());
                }
            }
        }
    }
}

/// The library directories of the crates between the app and `libraries` (by package id): those
/// it reaches through normal dependencies which depend on one, however deep. Without `app`, it
/// is the resolve's root, or the workspace members.
fn between(metadata: &Metadata, app: Option<&str>, libraries: &BTreeSet<&str>) -> Vec<PathBuf> {
    let Some(resolve) = &metadata.resolve else {
        return Vec::new();
    };
    let normal: BTreeMap<&PackageId, Vec<&PackageId>> = resolve
        .nodes
        .iter()
        .map(|node| {
            let deps = node.deps.iter().filter(|dep| {
                dep.dep_kinds
                    .iter()
                    .any(|kind| kind.kind == DependencyKind::Normal)
            });
            (&node.id, deps.map(|dep| &dep.pkg).collect())
        })
        .collect();
    let app: Vec<&PackageId> = match app {
        Some(app) => normal.keys().copied().filter(|id| id.repr == app).collect(),
        None => match &resolve.root {
            Some(root) => vec![root],
            None => metadata.workspace_members.iter().collect(),
        },
    };
    let mut reached: BTreeSet<&PackageId> = app.iter().copied().collect();
    let mut queue = app.clone();
    while let Some(id) = queue.pop() {
        for dep in normal.get(id).into_iter().flatten().copied() {
            if reached.insert(dep) {
                queue.push(dep);
            }
        }
    }
    let mut found: BTreeSet<&PackageId> = BTreeSet::new();
    loop {
        let more: Vec<&PackageId> = reached
            .iter()
            .copied()
            .filter(|id| !found.contains(id) && !libraries.contains(id.repr.as_str()))
            .filter(|id| {
                normal
                    .get(id)
                    .into_iter()
                    .flatten()
                    .any(|dep| found.contains(dep) || libraries.contains(dep.repr.as_str()))
            })
            .collect();
        if more.is_empty() {
            break;
        }
        found.extend(more);
    }
    metadata
        .packages
        .iter()
        .filter(|package| found.contains(&package.id) && !app.contains(&&package.id))
        .flat_map(|package| &package.targets)
        .filter(|target| crate::check::is_lib(target))
        .filter_map(|target| target.src_path.parent())
        .map(|dir| dir.as_std_path().to_owned())
        .collect()
}

/// The identifiers `code` (as [`crate::check::code`] gives it) names outside its literals: a
/// literal, such as an attribute's `feature = "name"`, names no item.
fn idents(code: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut word = String::new();
    let mut inside = false;
    for c in code.chars() {
        match c {
            OPEN => inside = true,
            CLOSE => inside = false,
            _ if inside => continue,
            c if c.is_alphanumeric() || c == '_' => {
                word.push(c);
                continue;
            }
            _ => {}
        }
        if !word.is_empty() {
            out.insert(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        out.insert(word);
    }
    out
}

/// The words inside `code`'s literals, punctuation but `-` and `_` splitting them.
fn literals(code: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut word = String::new();
    let mut inside = false;
    for c in code.chars() {
        match c {
            OPEN => inside = true,
            CLOSE => inside = false,
            c if inside && (c.is_alphanumeric() || c == '-' || c == '_') => {
                word.push(c);
                continue;
            }
            _ => {}
        }
        if !word.is_empty() {
            out.insert(std::mem::take(&mut word));
        }
    }
    out
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| crate::inputs::absolute(path))
}

/// The code of `file`, recorded as read.
fn code(file: &Path, inputs: &mut Inputs) -> Result<String, String> {
    inputs.files.insert(file.to_owned());
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(crate::check::code(&text)),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

/// Adds the `.rs` files at or under `path`, canonical, and records the directories listed. A
/// missing path is an error.
fn rust_files(
    path: &Path,
    files: &mut BTreeSet<PathBuf>,
    inputs: &mut Inputs,
) -> Result<(), String> {
    let error = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    let meta = std::fs::metadata(path).map_err(|e| error(path, e))?;
    if meta.is_file() {
        files.insert(canonical(path));
        return Ok(());
    }
    let mut stack = vec![path.to_owned()];
    while let Some(dir) = stack.pop() {
        inputs.dirs.insert(crate::inputs::absolute(&dir));
        let entries = std::fs::read_dir(&dir).map_err(|e| error(&dir, e))?;
        for entry in entries {
            let entry = entry.map_err(|e| error(&dir, e))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| error(&path, e))?;
            if kind.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") && path.is_file() {
                files.insert(canonical(&path));
            }
        }
    }
    Ok(())
}

/// At-rules whose block holds rules.
const GROUPS: &[&str] = &[
    "@media",
    "@supports",
    "@container",
    "@layer",
    "@scope",
    "@document",
    "@starting-style",
];

/// `css` without its selectors naming only classes in `unused` (at least one outside
/// parentheses, so `:not(.x)` alone is kept), without the rules and group at-rules left
/// empty, and the number of rules dropped. A named `@layer` left empty stays as a statement
/// where its block gave the layer its place in the order. Nothing else changes.
pub fn prune(css: &str, unused: &BTreeSet<String>) -> (String, usize) {
    let mut out = String::with_capacity(css.len());
    let mut rules = 0usize;
    block(css, unused, "", &mut Vec::new(), &mut out, &mut rules);
    if !css.starts_with(char::is_whitespace) && out.len() < css.len() {
        let lead = out.len().saturating_sub(out.trim_start().len());
        out.drain(..lead);
    }
    (out, rules)
}

/// `s` from `from` to `to`, or empty where those are no character boundaries.
fn part(s: &str, from: usize, to: usize) -> &str {
    s.get(from..to).unwrap_or_default()
}

/// Prunes the rules `s` into `out`. `layer` is the path of the `@layer` around them, with a
/// `.` after it, and `layers` holds the paths which have their place in the order already.
fn block(
    s: &str,
    unused: &BTreeSet<String>,
    layer: &str,
    layers: &mut Vec<String>,
    out: &mut String,
    rules: &mut usize,
) {
    let len = s.len();
    let mut at = 0usize;
    while at < len {
        let start = at;
        let rest = part(s, start, len);
        let item = len.saturating_sub(rest.trim_start().len());
        if item == len {
            out.push_str(rest);
            return;
        }
        if part(s, item, len).starts_with("/*") {
            let body = item.saturating_add(2);
            let end = part(s, body, len)
                .find("*/")
                .map_or(len, |end| body.saturating_add(end).saturating_add(2));
            out.push_str(part(s, start, end));
            at = end;
            continue;
        }
        let stop = match scan(s, item) {
            Some((stop, b'{')) => stop,
            found => {
                let end = found.map_or(len, |(stop, _)| stop.saturating_add(1));
                let stop = found.map_or(len, |(stop, _)| stop);
                if let Some(names) = layer_names(part(s, item, stop)) {
                    for name in names.split(',') {
                        place(layers, layer, name.trim());
                    }
                }
                out.push_str(part(s, start, end));
                at = end;
                continue;
            }
        };
        let close = closing(s, stop);
        let end = close.saturating_add(1).min(len);
        let prelude = part(s, item, stop);
        at = end;
        if prelude.starts_with('@') {
            let name = prelude
                .split(|c: char| c.is_whitespace() || c == '(')
                .next();
            if !name.is_some_and(|name| GROUPS.contains(&name)) {
                out.push_str(part(s, start, end));
                continue;
            }
            let body = part(s, stop.saturating_add(1), close);
            let mut inner = String::new();
            let mut new_layer = None;
            match layer_names(prelude) {
                Some("") => block(body, unused, "", &mut Vec::new(), &mut inner, rules),
                Some(name) => {
                    if place(layers, layer, name) {
                        new_layer = Some(name);
                    }
                    let layer = format!("{layer}{name}.");
                    block(body, unused, &layer, layers, &mut inner, rules);
                }
                None => {
                    // What a condition holds has no place while it does not apply.
                    let placed = layers.len();
                    block(body, unused, layer, layers, &mut inner, rules);
                    layers.truncate(placed);
                }
            }
            if inner.trim().is_empty() && !body.trim().is_empty() {
                if let Some(name) = new_layer {
                    out.push_str(part(s, start, item));
                    out.push_str(&format!("@layer {name};"));
                }
                continue;
            }
            out.push_str(part(s, start, stop.saturating_add(1)));
            out.push_str(&inner);
            out.push_str(part(s, close, end));
            continue;
        }
        let selectors = split(prelude.trim_end());
        let kept: Vec<&str> = selectors
            .iter()
            .map(|selector| selector.trim())
            .filter(|selector| !dead(selector, unused))
            .collect();
        if kept.len() == selectors.len() {
            out.push_str(part(s, start, end));
        } else if kept.is_empty() {
            *rules = rules.saturating_add(1);
        } else {
            let lead = part(s, start, item);
            let indent = lead
                .rfind('\n')
                .map_or(lead, |at| part(lead, at.saturating_add(1), lead.len()));
            out.push_str(lead);
            out.push_str(&kept.join(&format!(",\n{indent}")));
            out.push_str(part(prelude, prelude.trim_end().len(), prelude.len()));
            out.push_str(part(s, stop, end));
        }
    }
}

/// The layers `prelude`, an `@layer` rule's, names (`a, b.c`, or nothing for an anonymous
/// one); `None` for another at-rule.
fn layer_names(prelude: &str) -> Option<&str> {
    let names = prelude.strip_prefix("@layer")?;
    (names.is_empty() || names.starts_with(char::is_whitespace)).then(|| names.trim())
}

/// Gives the layer `name` in `layer`, and each layer it names on the way, a place in `layers`;
/// whether one had none yet.
fn place(layers: &mut Vec<String>, layer: &str, name: &str) -> bool {
    let mut path = layer.to_owned();
    let mut new = false;
    for part in name.split('.') {
        path.push_str(part);
        if !layers.contains(&path) {
            layers.push(path.clone());
            new = true;
        }
        path.push('.');
    }
    new
}

/// Whether `selector` names only `unused` classes, one outside parentheses.
fn dead(selector: &str, unused: &BTreeSet<String>) -> bool {
    let all = crate::classes::selector_class_set(selector);
    let mut outside = String::new();
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for c in selector.chars() {
        match (quote, c) {
            _ if std::mem::take(&mut escaped) => {}
            (_, '\\') => escaped = true,
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth = depth.saturating_add(1),
            (None, ')') => {
                depth = depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        if depth == 0 {
            outside.push(c);
        }
    }
    let required = crate::classes::selector_class_set(&outside);
    !required.is_empty() && all.iter().all(|class| unused.contains(class))
}

/// `prelude` split at its top-level commas.
fn split(prelude: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut start = 0usize;
    for (i, c) in prelude.char_indices() {
        match (quote, c) {
            _ if std::mem::take(&mut escaped) => {}
            (_, '\\') => escaped = true,
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[') => depth = depth.saturating_add(1),
            (None, ')' | ']') => depth = depth.saturating_sub(1),
            (None, ',') if depth == 0 => {
                parts.push(part(prelude, start, i));
                start = i.saturating_add(1);
            }
            _ => {}
        }
    }
    parts.push(part(prelude, start, prelude.len()));
    parts
}

/// The first `{`, `;` or `}` from `from` outside strings, comments and parentheses.
fn scan(s: &str, from: usize) -> Option<(usize, u8)> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = from;
    while let Some(&c) = bytes.get(i) {
        match c {
            b'\\' => i = i.saturating_add(1),
            b'"' | b'\'' => i = string_end(bytes, i),
            b'/' if bytes.get(i.saturating_add(1)) == Some(&b'*') => i = comment_end(s, i),
            b'(' => depth = depth.saturating_add(1),
            b')' => depth = depth.saturating_sub(1),
            b'{' | b';' | b'}' if depth == 0 => return Some((i, c)),
            _ => {}
        }
        i = i.saturating_add(1);
    }
    None
}

/// The `}` closing the `{` at `open`, or `s.len()`.
fn closing(s: &str, open: usize) -> usize {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while let Some(&c) = bytes.get(i) {
        match c {
            b'\\' => i = i.saturating_add(1),
            b'"' | b'\'' => i = string_end(bytes, i),
            b'/' if bytes.get(i.saturating_add(1)) == Some(&b'*') => i = comment_end(s, i),
            b'{' => depth = depth.saturating_add(1),
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
        i = i.saturating_add(1);
    }
    s.len()
}

/// The index of the `/` ending the comment opened at `at`, or past the end.
fn comment_end(s: &str, at: usize) -> usize {
    let body = at.saturating_add(2);
    part(s, body, s.len())
        .find("*/")
        .map_or(s.len(), |end| body.saturating_add(end).saturating_add(1))
}

/// The index of the quote closing the string opened at `at`, or the end.
fn string_end(bytes: &[u8], at: usize) -> usize {
    let quote = bytes.get(at).copied();
    let mut i = at.saturating_add(1);
    while let Some(&c) = bytes.get(i) {
        match c {
            b'\\' => i = i.saturating_add(1),
            c if Some(c) == quote => return i,
            _ => {}
        }
        i = i.saturating_add(1);
    }
    bytes.len()
}

#[cfg(test)]
mod tests;
