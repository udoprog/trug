//! The examples in the crate docs, the READMEs and the manual name the versions of trug's
//! library crates and the module ABI that are current, so that what they show builds.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::arithmetic_side_effects)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

const CRATES: [&str; 4] = ["trug-icons", "trug-include", "trug-manual", "trug-module"];

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn markdown(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();

        if path.is_dir() {
            markdown(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            out.push(path);
        }
    }
}

/// The TOML examples of `text`, each with the line it starts on.
fn examples(text: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut open: Option<(usize, String)> = None;

    for (n, line) in text.lines().enumerate() {
        let line = line.strip_prefix("//!").unwrap_or(line);

        match &mut open {
            None if line.trim() == "```toml" => open = Some((n + 1, String::new())),
            None => {}
            Some(_) if line.trim() == "```" => found.extend(open.take()),
            Some((_, example)) => {
                example.push_str(line);
                example.push('\n');
            }
        }
    }

    assert!(open.is_none(), "an example isn't closed");
    found
}

/// The version of a dependency, written `"0.1"` or `{ version = "0.1" }`.
fn version(value: &Value) -> Option<&str> {
    value.as_str().or_else(|| value.get("version")?.as_str())
}

/// The library crates `example` depends on or runs as modules, with the version it asks for.
fn requirements(example: &Table) -> Vec<(&str, &str)> {
    let mut found = Vec::new();

    for table in ["dependencies", "dev-dependencies", "build-dependencies"] {
        for (name, value) in example
            .get(table)
            .and_then(Value::as_table)
            .into_iter()
            .flatten()
        {
            found.extend(version(value).map(|version| (name.as_str(), version)));
        }
    }

    for module in example
        .get("module")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = module.get("package").and_then(Value::as_str);
        found.extend(name.zip(version(module)));
    }

    found.retain(|(name, _)| CRATES.contains(name));
    found
}

fn module_abi(example: &Table) -> Option<&str> {
    let metadata = example.get("package")?.get("metadata")?;
    metadata.get("trug")?.get("module")?.get("abi")?.as_str()
}

#[test]
fn examples_name_current_versions() {
    let mut files = vec![root().join("src/lib.rs"), root().join("README.md")];
    let mut current = BTreeMap::new();

    for name in CRATES {
        let dir = root().join("crates").join(name);
        let manifest = read(&dir.join("Cargo.toml")).parse::<Table>().unwrap();
        let version = manifest["package"]["version"].as_str().unwrap();
        current.insert(name, semver::Version::parse(version).unwrap());
        files.extend([dir.join("src/lib.rs"), dir.join("README.md")]);
    }

    markdown(&root().join("manual"), &mut files);

    let abi = format!("{}.{}", trug_module::ABI.major, trug_module::ABI.minor);
    let mut wrong = Vec::new();
    let mut versions = 0;
    let mut abis = 0;

    for file in &files {
        for (line, example) in examples(&read(file)) {
            let at = format!("{}:{line}", file.strip_prefix(root()).unwrap().display());
            let example = example
                .parse::<Table>()
                .unwrap_or_else(|e| panic!("{at}: {e}"));

            for (name, version) in requirements(&example) {
                versions += 1;
                let current = &current[name];
                let expected = format!("{}.{}", current.major, current.minor);

                if version != expected {
                    wrong.push(format!("{at}: {name} {version:?} should be {expected:?}"));
                }
            }

            if let Some(found) = module_abi(&example) {
                abis += 1;

                if found != abi {
                    wrong.push(format!("{at}: abi {found:?} should be {abi:?}"));
                }
            }
        }
    }

    assert!(wrong.is_empty(), "outdated examples:\n{}", wrong.join("\n"));
    assert!(versions > 0 && abis > 0, "no examples found");
}
