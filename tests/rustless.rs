//! A static page without a Rust app, built with the tiny path module; needs no network.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]

mod common;

use std::path::PathBuf;
use std::process::{Command, Output};

use common::Serve;

fn work_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/trug-tests/rustless")
}

/// `dist` as trug prints it: with symbolic links resolved, but on Windows, where such a path is a
/// verbatim one, as it was named.
fn printed(dist: &std::path::Path) -> PathBuf {
    if cfg!(windows) {
        dist.to_owned()
    } else {
        dist.canonicalize().unwrap()
    }
}

/// Locks `site`'s modules to this repo's `Cargo.lock`. A fresh offline resolve sees only the
/// downloaded crates, and fails once the index has yanked the versions that were built here.
fn seed_lock(site: &std::path::Path) {
    let lock = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.lock");
    std::fs::copy(lock, site.join("Trug.lock")).unwrap();
}

fn run(site: &std::path::Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_trug"))
        .current_dir(site)
        .env("TRUG_CACHE_DIR", site.join("cache"))
        .args(["build", "--offline"])
        .output()
        .unwrap()
}

/// The lines of the summary on stdout which are `row`, words separated by one space, or start
/// with it.
fn module_rows(stdout: &str, row: &str) -> usize {
    stdout
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| line == row || line.starts_with(&format!("{row} ")))
        .count()
}

fn build(site: &std::path::Path) -> Output {
    let output = run(site);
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
    let stdout = String::from_utf8_lossy(&first.stdout);
    assert_eq!(module_rows(&stdout, "tiny-module built"), 2, "{stdout}");
    assert_eq!(
        module_rows(&stdout, "tiny-module built output cached"),
        0,
        "{stdout}"
    );
    let stderr = String::from_utf8_lossy(&first.stderr);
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
        serde_json::json!({ "config": { "n": 1 }, "package": null, "release": false, "dir": "built", "packages": {} })
    );
    assert_eq!(
        std::fs::read_to_string(dist.join("again/tiny.txt")).unwrap(),
        r#"{"config":{"n":2},"package":null,"release":false,"dir":"again","packages":{}}"#
    );
    assert!(site.join("Trug.lock").is_file());
    assert!(!site.join("Cargo.toml").exists());

    let second = build(&site);
    let stdout = String::from_utf8_lossy(&second.stdout);
    assert_eq!(
        module_rows(&stdout, "tiny-module built output cached"),
        2,
        "{stdout}"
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

#[test]
fn a_page_without_cargo_toml_compiles_sass_without_packages() {
    let site = work_dir().join("scss");
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(
        site.join("index.html"),
        "<html><head><link data-trug rel=\"scss\" href=\"a.scss\"></head></html>",
    )
    .unwrap();
    std::fs::write(site.join("a.scss"), "@use \"p\";\n.a { b: c }\n").unwrap();
    std::fs::write(site.join("_p.scss"), ".p { q: r }\n").unwrap();
    build(&site);
    let dist = site.join("dist");
    let sheet = std::fs::read_dir(&dist)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "css"))
        .unwrap();
    let css = std::fs::read_to_string(sheet).unwrap();
    assert!(css.contains(".p") && css.contains(".a"), "{css}");

    std::fs::write(site.join("a.scss"), "@use \"pkg:dep-a\";\n").unwrap();
    let output = run(&site);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("pkg:dep-a: there is no Cargo.toml, so pkg: URLs are unavailable"),
        "{stderr}"
    );
}

#[test]
fn copy_file_links_copy_files_unchanged() {
    let site = work_dir().join("copy-file");
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(site.join("docs")).unwrap();
    let manual = "<html><body>manual</body></html>\n";
    let css = "body { margin: 0 }\n";
    std::fs::write(site.join("manual.html"), manual).unwrap();
    std::fs::write(site.join("docs/style.css"), css).unwrap();
    let html = "<html><head>\
        <link data-trug rel=\"copy-file\" href=\"manual.html\">\
        <link data-trug rel=\"copy-file\" href=\"docs/style.css\">\
        <link data-trug rel=\"copy-file\" href=\"docs/style.css\" data-target-path=\"static/main.css\">\
        </head><body></body></html>";
    std::fs::write(site.join("index.html"), html).unwrap();
    let output = build(&site);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("manual.html"), "{stdout}");

    let dist = site.join("dist");
    assert_eq!(
        std::fs::read_to_string(dist.join("index.html")).unwrap(),
        "<html><head></head><body></body></html>"
    );
    assert_eq!(
        std::fs::read_to_string(dist.join("manual.html")).unwrap(),
        manual
    );
    assert_eq!(
        std::fs::read_to_string(dist.join("docs/style.css")).unwrap(),
        css
    );
    assert_eq!(
        std::fs::read_to_string(dist.join("static/main.css")).unwrap(),
        css
    );
}

#[test]
fn a_missing_copy_file_is_an_error_naming_it() {
    let site = work_dir().join("copy-file-missing");
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(
        site.join("index.html"),
        "<html><head><link data-trug rel=\"copy-file\" href=\"gone.html\"></head></html>",
    )
    .unwrap();
    let output = run(&site);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("gone.html"), "{stderr}");
    assert!(!site.join("dist").exists());
}

#[test]
fn a_module_reads_above_trug_toml_through_root() {
    let repo = work_dir().join("root");
    let _ = std::fs::remove_dir_all(&repo);
    let site = repo.join("site");
    std::fs::create_dir_all(&site).unwrap();
    seed_lock(&site);
    let hello = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules/hello");
    std::fs::write(repo.join("name.txt"), "world\n").unwrap();
    std::fs::write(site.join("index.html"), "<html><head></head></html>").unwrap();
    std::fs::write(
        site.join("Trug.toml"),
        format!(
            "[[module]]\npackage = \"hello-module\"\npath = {hello:?}\nroot = \"..\"\n\
             read = [\"name.txt\"]\nenv = [\"HELLO_USER\"]\nconfig = {{ greeting = \"Hi\" }}\n"
        ),
    )
    .unwrap();

    let first = build(&site);
    let stdout = String::from_utf8_lossy(&first.stdout);
    assert_eq!(module_rows(&stdout, "hello-module built"), 1, "{stdout}");
    let hello_txt = site.join("dist/hello.txt");
    assert_eq!(
        std::fs::read_to_string(&hello_txt).unwrap(),
        "Hi, world!  name.txt"
    );

    // Editing the file outside `Trug.toml`'s directory runs the module again.
    std::fs::write(repo.join("name.txt"), "there\n").unwrap();
    let second = build(&site);
    let stdout = String::from_utf8_lossy(&second.stdout);
    assert!(!stdout.contains("output cached"), "{stdout}");
    assert_eq!(
        std::fs::read_to_string(&hello_txt).unwrap(),
        "Hi, there!  name.txt"
    );
    let third = build(&site);
    let stdout = String::from_utf8_lossy(&third.stdout);
    assert!(stdout.contains("output cached"), "{stdout}");

    std::fs::write(
        site.join("Trug.toml"),
        format!("[[module]]\npackage = \"hello-module\"\npath = {hello:?}\nroot = \"gone\"\n"),
    )
    .unwrap();
    let output = run(&site);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("hello-module: root \"gone\" is not a directory"),
        "{stderr}"
    );
}

/// `trug serve` on `site`.
fn serve(site: &std::path::Path) -> Serve {
    let mut command = Command::new(env!("CARGO_BIN_EXE_trug"));
    command
        .current_dir(site)
        .env("TRUG_CACHE_DIR", site.join("cache"))
        .env_remove("HELLO_USER")
        .args(["serve", "--offline", "--port", "0"]);
    Serve::spawn(command)
}

fn get(addr: &str, path: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn serve_rebuilds_once_a_failed_first_builds_granted_input_appears() {
    // Outside this repo: serve ignores the cargo target dir that `work_dir` is in.
    let repo = std::env::temp_dir().join(format!("trug-serve-first-fails-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    let site = repo.join("site");
    std::fs::create_dir_all(&site).unwrap();
    seed_lock(&site);
    let hello = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules/hello");
    std::fs::write(
        site.join("index.html"),
        "<html><head></head><body>hi</body></html>",
    )
    .unwrap();
    // `name.txt` is granted above `Trug.toml`'s directory, outside what `[watch]` covers, and
    // missing, so the first build fails inside the module.
    std::fs::write(
        site.join("Trug.toml"),
        format!(
            "[[module]]\npackage = \"hello-module\"\npath = {hello:?}\nroot = \"..\"\n\
             read = [\"name.txt\"]\nenv = [\"HELLO_USER\"]\nconfig = {{ greeting = \"Hi\" }}\n"
        ),
    )
    .unwrap();

    let mut serve = serve(&site);
    serve.wait_for("hello-module");
    let line = serve.wait_for("waiting for changes");
    let url = common::url(&line);
    let addr = url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_owned();
    let page = get(&addr, "/");
    assert!(page.starts_with("HTTP/1.1 503"), "{page}");
    assert!(page.contains("data-trug-no-build"), "{page}");
    assert!(page.contains("build-error"), "{page}");
    assert!(
        serve.seen.contains("name.txt"),
        "the missing grant is watched:\n{}",
        serve.seen
    );

    std::fs::write(repo.join("name.txt"), "world\n").unwrap();
    serve.wait_for("reloaded");
    assert_eq!(
        std::fs::read_to_string(site.join("dist/hello.txt")).unwrap(),
        "Hi, world!  name.txt"
    );
    let page = get(&addr, "/");
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("hi"), "{page}");
    drop(serve);
    let _ = std::fs::remove_dir_all(&repo);
}

/// `$BROWSER` is a script that records the URL it is given, and the first build fails, which
/// must not keep the page from opening.
#[cfg(target_os = "linux")]
#[test]
fn serve_open_opens_the_page_once() {
    use std::os::unix::fs::PermissionsExt;
    let site = std::env::temp_dir().join(format!("trug-serve-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(
        site.join("Trug.toml"),
        "[watch]\nwatch = [\"index.html\"]\n",
    )
    .unwrap();
    let opened = site.join("opened.txt");
    let browser = site.join("browser.sh");
    std::fs::write(&browser, "#!/bin/sh\necho \"$1\" >> \"$OPENED\"\n").unwrap();
    std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_trug"));
    command
        .current_dir(&site)
        .env("TRUG_CACHE_DIR", site.join("cache"))
        .env("BROWSER", &browser)
        .env("OPENED", &opened)
        .args(["serve", "--offline", "--port", "0", "--open"])
        .args(["--address", "0.0.0.0", "--public-url", "/app/"]);
    let mut serve = Serve::spawn(command);
    let line = serve.wait_for("trug serve ·");
    let url = common::url(&line);
    let expected = format!("{}\n", url.replace("0.0.0.0", "127.0.0.1"));
    assert!(expected.ends_with("/app/\n"), "{expected}");
    let read = || std::fs::read_to_string(&opened).unwrap_or_default();
    for _ in 0..100 {
        if read() == expected {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(read(), expected);

    std::fs::write(
        site.join("index.html"),
        "<html><head></head><body>hi</body></html>",
    )
    .unwrap();
    serve.wait_for("reloaded");
    assert_eq!(read(), expected);
    drop(serve);
    let _ = std::fs::remove_dir_all(&site);
}

/// What `/_trug/reload` sends a page that connects now, read until `until` appears.
fn events(addr: &str, until: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "GET /_trug/reload HTTP/1.1\r\nHost: localhost\r\n\r\n"
    )
    .unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let mut seen = String::new();
    let mut buf = [0u8; 1024];
    while !seen.contains(until) {
        let n = stream.read(&mut buf).unwrap();
        assert!(n > 0, "no {until:?} in {seen}");
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    seen
}

#[test]
fn serve_applies_trug_toml_edits_on_the_next_build() {
    let site = std::env::temp_dir().join(format!("trug-serve-toml-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(
        site.join("index.html"),
        "<html><head></head><body>hi</body></html>",
    )
    .unwrap();
    let tiny = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules/tiny");
    let module = |dir: &str, greeting: &str| {
        format!(
            "[[module]]\npackage = \"tiny-module\"\npath = {tiny:?}\ndir = \"{dir}\"\n\
             config = {{ greeting = \"{greeting}\" }}\n"
        )
    };
    let watch = "[watch]\ndebounce_ms = 50\n";
    std::fs::write(
        site.join("Trug.toml"),
        format!("{watch}{}", module("one", "first")),
    )
    .unwrap();
    let read = |path: &str| std::fs::read_to_string(site.join("dist").join(path)).unwrap();

    let mut serve = serve(&site);
    let line = serve.wait_for("trug serve ·");
    let addr = common::url(&line)
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_owned();
    assert!(read("one/tiny.txt").contains("first"));

    // A module's config, a new module and a key only a restart applies.
    std::fs::write(
        site.join("Trug.toml"),
        format!(
            "{watch}[serve]\nheaders = {{ X-Test = \"1\" }}\n{}{}",
            module("one", "second"),
            module("two", "third")
        ),
    )
    .unwrap();
    let warning = serve.wait_for("restart trug serve to apply");
    assert!(
        warning.contains("`[serve]` changed in Trug.toml"),
        "{warning}"
    );
    serve.wait_for("reloaded");
    assert!(read("one/tiny.txt").contains("second"));
    assert!(read("two/tiny.txt").contains("third"));

    // A Trug.toml that doesn't parse fails the build and keeps dist.
    std::fs::write(site.join("Trug.toml"), "[[module]\n").unwrap();
    serve.wait_for("TOML parse error");
    let overlay = events(&addr, "TOML parse error");
    assert!(
        overlay.contains("event: build-error\ndata: ") && overlay.contains("Trug.toml"),
        "{overlay}"
    );
    assert!(read("two/tiny.txt").contains("third"));
    assert!(get(&addr, "/").starts_with("HTTP/1.1 200"));

    std::fs::write(
        site.join("Trug.toml"),
        format!("{watch}{}", module("one", "fixed")),
    )
    .unwrap();
    serve.wait_for("reloaded");
    assert!(read("one/tiny.txt").contains("fixed"));
    assert!(!site.join("dist/two").exists());
    drop(serve);
    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn serve_builds_only_for_read_files_unless_watch_lists_the_path() {
    let site = std::env::temp_dir().join(format!("trug-serve-unread-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(site.join("tools")).unwrap();
    std::fs::write(site.join("index.html"), "<html><body>one</body></html>").unwrap();
    std::fs::write(site.join("Trug.toml"), "[watch]\ndebounce_ms = 50\n").unwrap();
    let read = || std::fs::read_to_string(site.join("dist/index.html")).unwrap();

    let mut serve = serve(&site);
    serve.wait_for("trug serve ·");
    // The default: a file no step reads builds nothing.
    std::fs::write(site.join("notes.md"), "notes").unwrap();
    let line = serve.wait_for("no step reads");
    assert!(line.contains("notes.md changed"), "{line}");
    assert!(!serve.seen.contains("reloaded"), "{}", serve.seen);
    std::fs::write(site.join("index.html"), "<html><body>two</body></html>").unwrap();
    serve.wait_for("reloaded");
    assert!(read().contains("two"));

    // An explicit `[watch] watch` path rebuilds everything, read or not.
    std::fs::write(
        site.join("Trug.toml"),
        "[watch]\ndebounce_ms = 50\nwatch = [\"tools\"]\n",
    )
    .unwrap();
    serve.wait_for("reloaded");
    std::fs::write(site.join("tools/gen.py"), "print()").unwrap();
    let line = serve.wait_for("reloaded");
    let shown = std::path::Path::new("tools").join("gen.py");
    assert!(line.contains(&shown.display().to_string()), "{line}");
    assert!(
        !serve
            .seen
            .lines()
            .any(|line| line.contains("no step reads") && line.contains("gen.py")),
        "{}",
        serve.seen
    );
    drop(serve);
    let _ = std::fs::remove_dir_all(&site);
}

/// `trug serve` from a directory beside the project, with `-c` naming it through `through`:
/// each edit of the page builds once, though a hook without `inputs` takes any change under the
/// project as its own.
#[cfg(unix)]
fn serve_from_a_sibling(name: &str, through: &str) {
    let top = std::env::temp_dir().join(format!("trug-serve-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    let site = top.join("app");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::create_dir_all(top.join("sibling")).unwrap();
    std::os::unix::fs::symlink(&site, top.join("link")).unwrap();
    std::fs::write(site.join("index.html"), "<html><body>one</body></html>").unwrap();
    std::fs::write(
        site.join("Trug.toml"),
        format!(
            "[watch]\ndebounce_ms = 50\n\n[[hooks]]\nstage = \"pre_build\"\n\
             command = [{:?}, \"--version\"]\n",
            env!("CARGO_BIN_EXE_trug")
        ),
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_trug"));
    command
        .current_dir(top.join("sibling"))
        .env("TRUG_CACHE_DIR", top.join("cache"))
        .stdout(std::process::Stdio::null())
        .args(["serve", "--offline", "--port", "0", "-c", through]);
    let mut serve = Serve::spawn(command);
    serve.wait_for("trug serve ·");
    for text in ["two", "three"] {
        std::fs::write(
            site.join("index.html"),
            format!("<html><body>{text}</body></html>"),
        )
        .unwrap();
        let line = serve.wait_for("reloaded");
        assert!(line.contains("index.html"), "{line}");
        serve.expect_none("dist", std::time::Duration::from_secs(1));
        assert!(
            std::fs::read_to_string(site.join("dist/index.html"))
                .unwrap()
                .contains(text)
        );
    }
    assert_eq!(serve.seen.matches("reloaded").count(), 2, "{}", serve.seen);
    drop(serve);
    let _ = std::fs::remove_dir_all(&top);
}

#[cfg(unix)]
#[test]
fn serve_builds_once_an_edit_with_dots_in_the_config_path() {
    serve_from_a_sibling("dots", "../app/Trug.toml");
}

#[cfg(unix)]
#[test]
fn serve_builds_once_an_edit_in_a_linked_project() {
    serve_from_a_sibling("link", "../link/Trug.toml");
}

#[test]
fn not_found_copy_manifest_and_dist_on_stdout() {
    let site = work_dir().join("outputs");
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(&site).unwrap();
    let html = "<!DOCTYPE html>\n<html><head>\n<base data-trug-public-url href=\"/\">\n<title>t</title>\n<link data-trug rel=\"copy-file\" href=\"robots.txt\">\n</head><body>hi</body></html>\n";
    std::fs::write(site.join("index.html"), html).unwrap();
    std::fs::write(site.join("robots.txt"), "robots").unwrap();
    std::fs::write(
        site.join("Trug.toml"),
        "[build]\ndist = \"out\"\nnot_found = \"404.html\"\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_trug"))
        .current_dir(&site)
        .env("TRUG_CACHE_DIR", site.join("cache"))
        .args(["build", "--offline", "--public-url", "/app/"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let dist = printed(&site.join("out"));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().last().map(PathBuf::from), Some(dist.clone()));

    let index = std::fs::read_to_string(dist.join("index.html")).unwrap();
    assert!(index.contains("<base href=\"/app/\">"), "{index}");
    assert_eq!(
        std::fs::read_to_string(dist.join("404.html")).unwrap(),
        index
    );

    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dist.join(".trug/manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["public_url"], "/app/");
    assert_eq!(manifest["index"], "index.html");
    assert_eq!(manifest["not_found"], "404.html");
    assert_eq!(manifest["app"], serde_json::Value::Null);
    let head = manifest["head"].as_str().unwrap();
    assert!(head.starts_with("<base href=\"/app/\">"), "{head}");
    assert!(head.ends_with("<title>t</title>"), "{head}");
    let files: Vec<_> = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["path"].as_str().unwrap(), f["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        files,
        [
            ("404.html", "html"),
            ("index.html", "html"),
            ("robots.txt", "file")
        ]
    );

    // A copy-file of the same name conflicts with the not_found copy.
    std::fs::write(site.join("404.html"), "mine").unwrap();
    std::fs::write(
        site.join("index.html"),
        html.replace("robots.txt", "404.html"),
    )
    .unwrap();
    let output = run(&site);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("`[build] not_found` writes 404.html"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(dist.join("404.html")).unwrap(),
        index
    );
}

/// Each stdout line of `trug build --message-format json` in `site`, parsed, with stderr and the
/// status.
fn json_build(
    site: &std::path::Path,
) -> (Vec<serde_json::Value>, String, std::process::ExitStatus) {
    let output = Command::new(env!("CARGO_BIN_EXE_trug"))
        .current_dir(site)
        .env("TRUG_CACHE_DIR", site.join("cache"))
        .args(["build", "--offline", "--message-format", "json"])
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let messages = stdout
        .lines()
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line:?} in\n{stdout}"))
        })
        .collect();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    (messages, stderr, output.status)
}

#[test]
fn message_format_json_writes_only_json_lines_to_stdout() {
    let site = work_dir().join("json");
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(
        site.join("index.html"),
        "<html><head><link data-trug rel=\"scss\" href=\"a.scss\"></head></html>",
    )
    .unwrap();
    std::fs::write(site.join("a.scss"), ".a { b: c }\n@warn \"careful\";\n").unwrap();
    // A hook writing to stdout must not break the stream.
    std::fs::write(
        site.join("Trug.toml"),
        format!(
            "[[hooks]]\nstage = \"pre_build\"\ncommand = [{:?}, \"--version\"]\n",
            env!("CARGO_BIN_EXE_trug")
        ),
    )
    .unwrap();
    let (messages, stderr, status) = json_build(&site);
    assert!(status.success(), "{messages:#?}");
    let from_hook = concat!("trug ", env!("CARGO_PKG_VERSION"));
    assert!(stderr.lines().any(|l| l == from_hook), "{stderr}");
    let reasons: Vec<&str> = messages
        .iter()
        .map(|m| m["reason"].as_str().unwrap())
        .collect();
    assert_eq!(reasons[0], "trug_version", "{reasons:?}");
    assert_eq!(messages[0]["format"], 1);
    assert_eq!(messages[0]["command"], "build");
    assert_eq!(*reasons.last().unwrap(), "build_finished", "{reasons:?}");
    for step in ["hooks", "styles", "output"] {
        let started = messages
            .iter()
            .position(|m| m["reason"] == "step_started" && m["step"] == step);
        let finished = messages
            .iter()
            .position(|m| m["reason"] == "step_finished" && m["step"] == step);
        assert!(
            matches!((started, finished), (Some(a), Some(b)) if a < b),
            "{step}: {reasons:?}"
        );
    }
    let warning = messages.iter().find(|m| m["reason"] == "warning").unwrap();
    assert!(
        warning["message"].as_str().unwrap().starts_with("careful"),
        "{warning}"
    );
    assert_eq!(warning["location"]["file"], "a.scss");
    assert_eq!(warning["location"]["line"], 2);
    assert_eq!(warning["location"]["column"], 1);

    let finished = messages.last().unwrap();
    assert_eq!(finished["success"], true);
    assert!(finished["took_ms"].is_u64());
    assert_eq!(
        finished["dist"].as_str().map(std::path::PathBuf::from),
        Some(printed(&site.join("dist")))
    );
    let outputs = finished["outputs"].as_array().unwrap();
    let css = outputs.iter().find(|o| o["kind"] == "css").unwrap();
    assert!(css["path"].as_str().unwrap().ends_with(".css"), "{css}");
    assert!(css["size"].as_u64().unwrap() > 0 && css["gzip_size"].is_u64());
    assert!(outputs.iter().any(|o| o["path"] == "index.html"));
    assert_eq!(finished["stylesheets"][0]["source"], "a.scss");

    std::fs::write(site.join("a.scss"), ".a { b: $x }\n").unwrap();
    let (messages, _, status) = json_build(&site);
    assert!(!status.success());
    let reasons: Vec<&str> = messages
        .iter()
        .map(|m| m["reason"].as_str().unwrap())
        .collect();
    assert!(reasons.contains(&"step_failed"), "{reasons:?}");
    let failed = messages.last().unwrap();
    assert_eq!(failed["reason"], "build_failed", "{reasons:?}");
    assert_eq!(failed["success"], false);
    assert_eq!(failed["step"], "styles");
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("Undefined variable"),
        "{failed}"
    );
    assert_eq!(failed["location"]["file"], "a.scss");
    assert_eq!(failed["location"]["line"], 1);
    assert_eq!(failed["location"]["column"], 9);

    std::fs::write(site.join("Trug.toml"), "nonsense = [").unwrap();
    let (messages, _, status) = json_build(&site);
    assert!(!status.success());
    let failed = messages.last().unwrap();
    assert_eq!(failed["reason"], "build_failed", "{failed}");
    assert!(failed["step"].is_null(), "{failed}");
}
