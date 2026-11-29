//! A static page without a Rust app, built with the tiny path module; needs no network.

use std::path::PathBuf;
use std::process::{Command, Output};

fn work_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/trug-tests/rustless")
}

fn build(site: &std::path::Path) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_trug"))
        .current_dir(site)
        .env("TRUG_CACHE_DIR", site.join("cache"))
        .args(["build", "--offline"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn static_page_with_a_module() {
    let site = work_dir().join("site");
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(&site).unwrap();
    let tiny = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules/tiny");
    let html = "<!DOCTYPE html>\n<html><head><title>static</title></head><body>hi</body></html>\n";
    std::fs::write(site.join("index.html"), html).unwrap();
    std::fs::write(
        site.join("Trug.toml"),
        format!(
            "[[module]]\npackage = \"tiny-module\"\npath = {tiny:?}\ndir = \"built\"\nconfig = {{ n = 1 }}\n\n\
             [[module]]\npackage = \"tiny-module\"\npath = {tiny:?}\ndir = \"again\"\nconfig = {{ n = 2 }}\n"
        ),
    )
    .unwrap();

    let first = build(&site);
    let stderr = String::from_utf8_lossy(&first.stderr);
    assert_eq!(stderr.matches("tiny-module (built)").count(), 2, "{stderr}");
    assert!(stderr.contains("skipped: no Rust app"), "{stderr}");

    let dist = site.join("dist");
    assert_eq!(
        std::fs::read_to_string(dist.join("index.html")).unwrap(),
        html
    );
    let built: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dist.join("built/tiny.txt")).unwrap()).unwrap();
    assert_eq!(
        built,
        serde_json::json!({ "config": { "n": 1 }, "package": null, "release": false })
    );
    assert_eq!(
        std::fs::read_to_string(dist.join("again/tiny.txt")).unwrap(),
        r#"{"config":{"n":2},"package":null,"release":false}"#
    );
    assert!(site.join("Trug.lock").is_file());
    assert!(!site.join("Cargo.toml").exists());

    let second = build(&site);
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert_eq!(
        stderr.matches("tiny-module (built, output cached)").count(),
        2,
        "{stderr}"
    );
    assert!(dist.join("built/tiny.txt").is_file());
}

#[test]
fn a_page_without_rust_or_modules_is_copied() {
    let site = work_dir().join("plain");
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(&site).unwrap();
    let html = "<html><head></head><body></body></html>";
    std::fs::write(site.join("index.html"), html).unwrap();
    build(&site);
    assert_eq!(
        std::fs::read_to_string(site.join("dist/index.html")).unwrap(),
        html
    );
}
