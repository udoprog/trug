//! The modules' hidden workspace against path-module fixtures; needs no network.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use trug::Query;
use trug::config::{Config, ModuleBuild};
use trug::module::{Grants, Runtime, Sandbox};
use trug::modules::{Obtain, SourceKind, Workspace, obtain};

fn module_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/modules")
        .join(name)
}

/// A fresh project dir with a `Trug.toml` naming `modules` by path.
fn project(name: &str, modules: &[&str]) -> (PathBuf, Workspace) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/trug-tests/workspace")
        .join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    write_config(&root, modules);
    let workspace = Workspace::new(&root, &root.join("target"));
    (root, workspace)
}

fn write_config(root: &Path, modules: &[&str]) {
    let mut toml = String::new();
    for name in modules {
        let package = toml::from_str::<toml::Table>(
            &std::fs::read_to_string(module_dir(name).join("Cargo.toml")).unwrap(),
        )
        .unwrap()["package"]["name"]
            .as_str()
            .unwrap()
            .to_owned();
        toml.push_str(&format!(
            "[[module]]\npackage = \"{package}\"\npath = {:?}\n",
            module_dir(name).display().to_string()
        ));
    }
    std::fs::write(root.join("Trug.toml"), toml).unwrap();
}

fn config(root: &Path) -> Config {
    Config::load(&terrarium::Real::new().into(), &root.join("Trug.toml")).unwrap()
}

fn offline(locked: bool) -> Query {
    Query {
        offline: true,
        locked,
        ..Query::default()
    }
}

#[test]
fn resolves_path_modules_and_round_trips_the_lock() {
    let (root, workspace) = project("lock", &["tiny"]);
    let resolved = workspace
        .resolve(&config(&root).modules, &offline(false))
        .unwrap();
    let [tiny] = resolved.as_slice() else {
        panic!("one module: {resolved:?}");
    };
    assert_eq!(tiny.name, "tiny-module");
    assert_eq!(tiny.source, SourceKind::Path);
    assert_eq!(tiny.metadata.capabilities, ["read"]);
    assert_eq!(
        tiny.metadata.wasm.as_deref(),
        Some(module_dir("tiny").join("prebuilt.wasm").as_path())
    );
    let manifest = std::fs::read_to_string(workspace.manifest_path()).unwrap();
    assert!(manifest.contains("tiny-module"));
    let lock = std::fs::read_to_string(root.join("Trug.lock")).unwrap();
    assert!(lock.contains("name = \"tiny-module\""));

    // Unchanged: `--locked` passes and Trug.lock is not rewritten.
    let modified = std::fs::metadata(root.join("Trug.lock"))
        .unwrap()
        .modified()
        .unwrap();
    workspace
        .resolve(&config(&root).modules, &offline(true))
        .unwrap();
    assert_eq!(
        std::fs::metadata(root.join("Trug.lock"))
            .unwrap()
            .modified()
            .unwrap(),
        modified
    );

    // A new module would change the lock: `--locked` refuses and leaves it.
    write_config(&root, &["tiny", "other"]);
    let error = workspace
        .resolve(&config(&root).modules, &offline(true))
        .unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains(&root.join("Trug.lock").display().to_string())
            && message.contains("out of date")
            && !message.contains("Cargo.lock"),
        "{message}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("Trug.lock")).unwrap(),
        lock
    );

    let resolved = workspace
        .resolve(&config(&root).modules, &offline(false))
        .unwrap();
    assert_eq!(resolved.len(), 2);
    let lock = std::fs::read_to_string(root.join("Trug.lock")).unwrap();
    assert!(lock.contains("name = \"other_module\""));

    // The committed lock wins over a stale working copy.
    std::fs::remove_file(root.join("Trug.lock")).unwrap();
    let error = workspace
        .resolve(&config(&root).modules, &offline(true))
        .unwrap_err();
    assert!(
        error.to_string().contains("Trug.lock does not exist"),
        "{error}"
    );

    workspace
        .update(&config(&root).modules, Some("tiny-module"), &offline(false))
        .unwrap();
    assert!(root.join("Trug.lock").is_file());
}

#[test]
fn no_modules_writes_nothing() {
    let (root, workspace) = project("none", &[]);
    let resolved = workspace.resolve(&[], &offline(true)).unwrap();
    assert!(resolved.is_empty());
    assert!(!workspace.dir.exists());
    assert!(!root.join("Trug.lock").exists());
}

#[test]
fn builds_a_path_module_from_source() {
    let (root, workspace) = project("build", &["tiny"]);
    let modules = config(&root).modules;
    let resolved = workspace.resolve(&modules, &offline(false)).unwrap();
    let [tiny] = resolved.as_slice() else {
        panic!("one module");
    };
    // A path package ignores its prebuilt file unless asked for it.
    assert_eq!(
        obtain(&terrarium::Real::new().into(), ModuleBuild::Auto, tiny).unwrap(),
        Obtain::Build
    );
    let wasm = workspace.build(tiny, &offline(true), None, true).unwrap();
    assert!(wasm.starts_with(workspace.dir.join("target")), "{wasm:?}");

    let runtime = Runtime::new(None).unwrap();
    let loaded = runtime
        .load(&tiny.name, &std::fs::read(&wasm).unwrap())
        .unwrap();
    let sandbox = Sandbox::new(&terrarium::Real::new().into(), &root, &Grants::default()).unwrap();
    let outcome = runtime
        .run(&loaded, &Arc::new(sandbox), br#"{"config":{}}"#)
        .unwrap();
    assert_eq!(outcome.files["tiny.txt"], br#"{"config":{}}"#);
}
