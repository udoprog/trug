//! `trug check` in a library: its class module against its stylesheets.
//!
//! Run where there is no page and the package declares `[package.metadata.trug] classes`,
//! the library's entry stylesheet is compiled with every feature on, and its own classes
//! (those of the stylesheets of other packages it loads aside) are checked against the
//! module's constants both ways.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::{Error, Report};
use crate::build::{BuildRequest, WASM_TARGET};
use crate::class_module::ClassModule;
use crate::classes::escape;

/// What the library check found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Library {
    /// The library's package name.
    pub name: String,
    /// The class module, relative to the package when inside it.
    pub module: String,
    /// How many constants the module has.
    pub constants: usize,
    /// The classes the library's stylesheets style, with every feature on.
    pub styled: BTreeSet<String>,
    /// Styled classes no constant names.
    pub unnamed: Vec<String>,
    /// Constants (name, class) whose class is not styled and not in `unstyled`.
    pub unstyled: Vec<(String, String)>,
    /// Classes more than one constant names, with their names.
    pub shared: Vec<(String, Vec<String>)>,
    /// `unstyled` entries that are styled, or that no constant names.
    pub stale: Vec<String>,
}

impl Library {
    /// One line per finding.
    pub fn findings(&self) -> Vec<String> {
        let module = &self.module;
        let mut out = Vec::new();
        for class in &self.unnamed {
            out.push(format!(
                "unnamed: .{} is styled and no constant in {module} names it",
                escape(class)
            ));
        }
        for (name, class) in &self.unstyled {
            out.push(format!(
                "unstyled: {name} names .{}, which no rule styles; add it to \
                 [package.metadata.trug] unstyled if it is a hook, else remove it",
                escape(class)
            ));
        }
        for (class, names) in &self.shared {
            out.push(format!(
                "shared: {} all name .{}",
                names.join(", "),
                escape(class)
            ));
        }
        for class in &self.stale {
            out.push(format!(
                "stale: [package.metadata.trug] unstyled `{class}` is {}",
                if self.styled.contains(class) {
                    "styled"
                } else {
                    "named by no constant"
                }
            ));
        }
        out
    }
}

/// Checks `module` against `styled`, the classes the library's stylesheets style.
pub(crate) fn analyze(name: &str, module: &ClassModule, styled: BTreeSet<String>) -> Library {
    let mut names = BTreeMap::<&str, Vec<String>>::new();
    for (constant, class) in &module.consts {
        names.entry(class).or_default().push(constant.clone());
    }
    let unnamed = styled
        .iter()
        .filter(|class| !names.contains_key(class.as_str()))
        .cloned()
        .collect();
    let unstyled = module
        .consts
        .iter()
        .filter(|(_, class)| !styled.contains(class) && !module.unstyled.contains(class))
        .cloned()
        .collect();
    let shared = names
        .iter()
        .filter(|(_, names)| names.len() > 1)
        .map(|(class, names)| ((*class).to_owned(), names.clone()))
        .collect();
    let stale = module
        .unstyled
        .iter()
        .filter(|class| styled.contains(*class) || !names.contains_key(class.as_str()))
        .cloned()
        .collect();
    Library {
        name: name.to_owned(),
        module: module.path.display().to_string(),
        constants: module.consts.len(),
        styled,
        unnamed,
        unstyled,
        shared,
        stale,
    }
}

/// The library check, when there is a `Cargo.toml` (`--manifest-path`, else beside
/// `Trug.toml`); `None` without one, so the caller reports the missing page.
pub(crate) fn check(request: &BuildRequest) -> Result<Option<Report>, Error> {
    let fs = &request.fs;
    let manifest = match &request.query.manifest_path {
        Some(path) => path.clone(),
        None => request.root.join("Cargo.toml"),
    };
    if !fs.is_file(&manifest) {
        return Ok(None);
    }
    let target = request.config.paths(&request.root).target;
    let mut query = request.query.clone();
    query.manifest_path = Some(manifest.clone());
    query.target = Some(WASM_TARGET.to_owned());
    query.all_features = true;
    query.no_default_features = false;
    query.features.clear();
    let metadata = query
        .metadata()
        .map_err(|e| Error::Build(crate::build::Error::Packages(e)))?;
    let package = super::package_of(fs, &metadata, &manifest).ok_or_else(|| {
        Error::Config(format!(
            "{}: not a package in `cargo metadata`",
            manifest.display()
        ))
    })?;
    let no_module = || {
        Error::Config(format!(
            "{} does not exist, and {} declares no [package.metadata.trug] classes to check \
             instead",
            target.display(),
            package.name
        ))
    };
    let packages = crate::packages::style_packages(&metadata)
        .map_err(|e| Error::Build(crate::build::Error::Packages(e)))?;
    let style = packages.get(&package.id.repr).ok_or_else(no_module)?;
    let module = style.classes.as_ref().ok_or_else(no_module)?;

    let importer = crate::PackageImporter::new(packages.clone(), Vec::new())
        .with_app(Some(&package.id.repr))
        .with_filesystem(fs);
    let mut inputs = crate::Inputs::new();
    let compiled = crate::compile_with_importer(
        &style.entry,
        &importer,
        crate::OutputStyle::Expanded,
        false,
        &request.reporter,
        &mut inputs,
    )
    .map_err(|e| {
        Error::Build(crate::build::Error::Css(format!(
            "{}: {e}",
            style.entry.display()
        )))
    })?;
    let mut styled = crate::classes::css_classes(&compiled.css);
    for class in importer.library_classes() {
        styled.remove(&class);
    }
    let mut library = analyze(&package.name, module, styled);
    let dir = manifest.parent().unwrap_or(Path::new(""));
    if let Ok(relative) = module.path.strip_prefix(dir) {
        library.module = relative.display().to_string();
    }
    Ok(Some(Report {
        library: Some(library),
        ..Report::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module() -> ClassModule {
        ClassModule {
            consts: [
                ("BUTTON", "lib-button"),
                ("HOOK", "lib-hook"),
                ("GONE", "lib-gone"),
                ("AGAIN", "lib-button"),
            ]
            .iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect(),
            unstyled: vec!["lib-hook".into(), "lib-card".into(), "lib-nothing".into()],
            ..ClassModule::default()
        }
    }

    #[test]
    fn each_finding() {
        let styled = ["lib-button", "lib-card", "lib-table"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let library = analyze("lib", &module(), styled);
        assert_eq!(library.unnamed, ["lib-card", "lib-table"]);
        assert_eq!(
            library.unstyled,
            [("GONE".to_owned(), "lib-gone".to_owned())]
        );
        assert_eq!(
            library.shared,
            [(
                "lib-button".to_owned(),
                vec!["BUTTON".to_owned(), "AGAIN".to_owned()]
            )]
        );
        assert_eq!(library.stale, ["lib-card", "lib-nothing"]);
        let findings = library.findings();
        assert_eq!(findings.len(), 6, "{findings:?}");
        assert!(findings.iter().any(|f| f.contains("`lib-card` is styled")));
        assert!(
            findings
                .iter()
                .any(|f| f.contains("`lib-nothing` is named by no constant"))
        );
    }
}
