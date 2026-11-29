use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use trug::module::{Grants, Level, Runtime, Sandbox};

fn work_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/trug-tests/module")
}

#[test]
fn runs_a_module_built_with_trug_module() {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules/hello");
    let target = work_dir().join("target");
    let status = Command::new(env!("CARGO"))
        .args([
            "build",
            "--lib",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .arg("--manifest-path")
        .arg(crate_dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success());
    let wasm =
        std::fs::read(target.join("wasm32-unknown-unknown/release/hello_module.wasm")).unwrap();

    let root = work_dir().join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("name.txt"), "world\n").unwrap();
    std::fs::write(root.join("secret.txt"), "hidden").unwrap();

    let grants = Grants {
        read: vec!["name.txt".into()],
        env: vec!["HELLO_USER".into()],
    };
    let sandbox = Sandbox::new(&root, &grants)
        .unwrap()
        .with_env_lookup(|name| (name == "HELLO_USER").then(|| "ann".to_string()));
    let runtime = Runtime::new(None).unwrap();
    let loaded = runtime.load("hello-module", &wasm).unwrap();
    let input = br#"{"config":{"greeting":"Hello"},"package":null,"release":true}"#;
    let outcome = runtime.run(&loaded, &Arc::new(sandbox), input).unwrap();

    assert_eq!(
        String::from_utf8(outcome.files["hello.txt"].clone()).unwrap(),
        "Hello, world! ann name.txt"
    );
    assert_eq!(outcome.logs.len(), 1);
    assert_eq!(outcome.logs[0].0, Level::Warning);
    assert!(outcome.logs[0].1.contains("secret.txt"));
    assert_eq!(outcome.denied.len(), 1);
    assert_eq!(outcome.trace.len(), 4);

    let error = runtime
        .run(
            &loaded,
            &Arc::new(Sandbox::new(&root, &grants).unwrap()),
            b"{}",
        )
        .unwrap_err();
    let error = error.to_string();
    assert!(
        error.starts_with("module hello-module failed: bad config:") && error.contains("greeting"),
        "{error}"
    );
}
