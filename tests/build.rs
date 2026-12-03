mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::fixture;

fn work_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/trug-tests")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn build(app: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_trug"))
        .current_dir(app)
        .env("CARGO_TARGET_DIR", work_dir().join("target"))
        .env("TRUG_CACHE_DIR", work_dir().join("cache"))
        .args(["build", "--release", "-v"])
        .output()
        .unwrap()
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

// Installs wasm-bindgen-cli into target/trug-tests/cache on the first run, which takes minutes.
#[test]
#[ignore]
fn full_app_dist_layout() {
    let root = work_dir().join("full");
    let _ = std::fs::remove_dir_all(&root);
    copy_dir(&fixture("dep-a"), &root.join("dep-a"));
    let app = root.join("app");
    copy_dir(&fixture("full-app"), &app);

    let output = build(&app);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(app.join("hook-ran").exists());

    let dist = app.join("dist");
    let names = listing(&dist);
    let find = |prefix: &str, suffix: &str| -> String {
        let found: Vec<_> = names
            .iter()
            .filter(|n| n.starts_with(prefix) && n.ends_with(suffix))
            .collect();
        assert_eq!(found.len(), 1, "{prefix}*{suffix} in {names:?}");
        found[0].clone()
    };
    let icon = find("icon-", ".png");
    let css = find("main-", ".css");
    let plain = find("plain-", ".css");
    let js = find("full_app", ".js");
    let wasm = find("full_app", ".wasm");
    assert!(names.contains(&"assets".to_owned()));
    assert!(names.contains(&"static".to_owned()));
    assert!(!names.contains(&"data".to_owned()));
    assert!(names.contains(&"snippets".to_owned()));
    assert!(names.contains(&".trug".to_owned()));
    assert_eq!(names.len(), 10, "{names:?}");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dist.join(".trug/manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["app"]["js"], js.as_str());
    assert_eq!(manifest["app"]["wasm"], wasm.as_str());
    assert_eq!(manifest["public_url"], "/app/");
    let snippets = dist.join("snippets");
    let snippet_dir = listing(&snippets).remove(0);
    assert!(snippets.join(snippet_dir).join("inline0.js").exists());

    assert_eq!(
        std::fs::read_to_string(dist.join("assets/hello.txt")).unwrap(),
        "hello from assets\n"
    );
    assert!(dist.join("static/files/nested/data.json").exists());

    let sheet = std::fs::read_to_string(dist.join(&css)).unwrap();
    assert!(sheet.contains(".a-extra-partial"), "{sheet}");
    assert!(sheet.contains("font-size: 20px"), "{sheet}");
    assert!(sheet.contains("border-left"), "{sheet}");
    assert!(
        std::fs::read_to_string(dist.join(&plain))
            .unwrap()
            .contains(".plain")
    );

    let index = std::fs::read_to_string(dist.join("index.html")).unwrap();
    assert!(!index.contains("data-trug"), "{index}");
    assert!(!index.contains("scss") && !index.contains("static/files"));
    assert!(index.contains("<base href=\"/app/\">"), "{index}");
    for name in [&icon, &css, &plain, &js, &wasm] {
        assert!(index.contains(&format!("/app/{name}")), "{name} in {index}");
    }
}

#[test]
#[ignore]
fn build_swap_and_failures() {
    let app = work_dir().join("app");
    let _ = std::fs::remove_dir_all(&app);
    copy_dir(&fixture("wasm-app"), &app);
    let dist = app.join("dist");

    let output = build(&app);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let first = listing(&dist);
    assert_eq!(first.len(), 4, "{first:?}");
    let index = std::fs::read_to_string(dist.join("index.html")).unwrap();
    assert!(!index.contains("_trug/reload"));
    assert!(index.starts_with("<!DOCTYPE html>\r\n<html>\r\n<head>\r\n  <meta charset=\"utf-8\">\r\n  <title>Fixture</title>\r\n  "));
    assert!(index.ends_with("\r\n</head>\r\n<body>\r\n</body>\r\n</html>\r\n"));
    assert!(!index.contains("data-trug"));
    for name in first.iter().filter(|n| *n != "index.html" && *n != ".trug") {
        assert!(index.contains(name.as_str()), "{index}");
    }

    std::fs::write(app.join("fail-hook"), "").unwrap();
    let output = build(&app);
    assert!(!output.status.success());
    assert_eq!(listing(&dist), first);
    std::fs::remove_file(app.join("fail-hook")).unwrap();

    let lib = app.join("src/lib.rs");
    let good = std::fs::read_to_string(&lib).unwrap();
    std::fs::write(&lib, "this is not rust").unwrap();
    let output = build(&app);
    assert!(!output.status.success());
    assert_eq!(listing(&dist), first);
    assert_eq!(
        listing(&app)
            .iter()
            .filter(|n| n.starts_with(".dist"))
            .count(),
        0
    );

    std::fs::write(&lib, good.replace("42", "43")).unwrap();
    let output = build(&app);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let second = listing(&dist);
    assert_eq!(second.len(), 4);
    assert_ne!(second, first);
    assert!(String::from_utf8_lossy(&output.stderr).contains("Generating bindings"));
}

// `dep-a` sits beside the app, outside every `[watch]` root; its partials are watched because
// the styles step read them, and its sources because cargo's `.d` lists them.
#[test]
#[ignore]
fn serve_watches_what_the_steps_read_outside_the_watch_roots() {
    let root = work_dir().join("serve-inputs");
    let _ = std::fs::remove_dir_all(&root);
    copy_dir(&fixture("dep-a"), &root.join("dep-a"));
    let app = root.join("app");
    copy_dir(&fixture("full-app"), &app);
    let toml = std::fs::read_to_string(app.join("Trug.toml")).unwrap();
    std::fs::write(
        app.join("Trug.toml"),
        format!("{toml}\n[watch]\nwatch = [\"src\"]\n"),
    )
    .unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_trug"));
    command
        .current_dir(&app)
        .env("CARGO_TARGET_DIR", work_dir().join("target"))
        .env("TRUG_CACHE_DIR", work_dir().join("cache"))
        .args(["serve", "--port", "0"]);
    let mut serve = common::Serve::spawn(command);
    serve.wait_for("Serving");
    serve.wait_for("Watching");

    let base = root.join("dep-a/style/_base.scss");
    let partial = std::fs::read_to_string(&base).unwrap();
    std::fs::write(&base, format!("{partial}.a-edited {{ color: teal; }}\n")).unwrap();
    serve.wait_for("Reloaded");
    let dist = app.join("dist");
    let sheet = listing(&dist)
        .into_iter()
        .find(|n| n.starts_with("main-") && n.ends_with(".css"))
        .unwrap();
    let sheet = std::fs::read_to_string(dist.join(sheet)).unwrap();
    assert!(sheet.contains(".a-edited"), "{sheet}");

    let lib = root.join("dep-a/src/lib.rs");
    let source = std::fs::read_to_string(&lib).unwrap();
    std::fs::write(&lib, format!("{source}\npub fn edited() {{}}\n")).unwrap();
    let line = serve.wait_for("Rebuilding");
    assert!(line.contains("lib.rs"), "{line}");
    serve.wait_for("Reloaded");
    drop(serve);
    let _ = std::fs::remove_dir_all(&root);
}

/// The bytes of the wasm in `dist`.
fn dist_wasm(dist: &Path) -> Vec<u8> {
    let name = listing(dist)
        .into_iter()
        .find(|n| n.ends_with(".wasm"))
        .unwrap();
    std::fs::read(dist.join(name)).unwrap()
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

// trug-manual includes the manual in the app's build: `trug serve` rebuilds the app when a page
// changes, with no `[watch]` entry for the manual.
#[test]
#[ignore]
fn serve_rebuilds_the_app_when_an_included_manual_changes() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = work_dir().join("serve-manual");
    let _ = std::fs::remove_dir_all(&root);
    copy_dir(&fixture("dep-a"), &root.join("dep-a"));
    let app = root.join("app");
    copy_dir(&fixture("full-app"), &app);
    std::fs::create_dir_all(root.join("manual")).unwrap();
    let readme = root.join("manual/README.md");
    std::fs::write(&readme, "# Manual\n\nmarker-one\n").unwrap();

    let module = manifest.join("crates/trug-manual");
    let toml = std::fs::read_to_string(app.join("Trug.toml")).unwrap();
    std::fs::write(
        app.join("Trug.toml"),
        format!(
            "{toml}\n[[module]]\npackage = \"trug-manual\"\npath = {module:?}\nroot = \"..\"\n\
             read = [\"manual/**/*.md\"]\n"
        ),
    )
    .unwrap();
    let helper = manifest.join("crates/trug-include");
    let cargo = std::fs::read_to_string(app.join("Cargo.toml")).unwrap();
    std::fs::write(
        app.join("Cargo.toml"),
        format!("{cargo}\n[build-dependencies]\ntrug-include = {{ path = {helper:?} }}\n"),
    )
    .unwrap();
    std::fs::write(
        app.join("build.rs"),
        "fn main() -> Result<(), trug_include::Error> {\n    \
         trug_include::include(\"manual.rs\", b\"\")?;\n    Ok(())\n}\n",
    )
    .unwrap();
    let lib = std::fs::read_to_string(app.join("src/lib.rs")).unwrap();
    let lib = lib.replace(
        "show(\"wasm ran 42\");",
        "show(include_str!(concat!(env!(\"OUT_DIR\"), \"/manual.rs\")));",
    );
    std::fs::write(app.join("src/lib.rs"), lib).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_trug"));
    command
        .current_dir(&app)
        .env("CARGO_TARGET_DIR", work_dir().join("target"))
        .env("TRUG_CACHE_DIR", work_dir().join("cache"))
        .args(["serve", "--port", "0"]);
    let mut serve = common::Serve::spawn(command);
    serve.wait_for("Serving");
    serve.wait_for("Watching");
    let dist = app.join("dist");
    assert!(contains(&dist_wasm(&dist), "marker-one"));
    assert!(!dist.join("manual.json").exists());

    std::fs::write(&readme, "# Manual\n\nmarker-two\n").unwrap();
    let line = serve.wait_for("Rebuilding");
    assert!(line.contains("README.md"), "{line}");
    serve.wait_for("Reloaded");
    let wasm = dist_wasm(&dist);
    assert!(contains(&wasm, "marker-two"));
    assert!(!contains(&wasm, "marker-one"));
    drop(serve);
    let _ = std::fs::remove_dir_all(&root);
}
