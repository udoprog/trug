//! A static page without a Rust app, built with the tiny path module; needs no network.

use std::path::PathBuf;
use std::process::{Command, Output};

fn work_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/trug-tests/rustless")
}

fn run(site: &std::path::Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_trug"))
        .current_dir(site)
        .env("TRUG_CACHE_DIR", site.join("cache"))
        .args(["build", "--offline"])
        .output()
        .unwrap()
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
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("manual.html"), "{stderr}");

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
    let stderr = String::from_utf8_lossy(&first.stderr);
    assert!(stderr.contains("hello-module (built"), "{stderr}");
    let hello_txt = site.join("dist/hello.txt");
    assert_eq!(
        std::fs::read_to_string(&hello_txt).unwrap(),
        "Hi, world!  name.txt"
    );

    // Editing the file outside `Trug.toml`'s directory runs the module again.
    std::fs::write(repo.join("name.txt"), "there\n").unwrap();
    let second = build(&site);
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(!stderr.contains("output cached"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(&hello_txt).unwrap(),
        "Hi, there!  name.txt"
    );
    let third = build(&site);
    let stderr = String::from_utf8_lossy(&third.stderr);
    assert!(stderr.contains("output cached"), "{stderr}");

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

/// `trug serve` on `site`, its stderr read line by line on a thread; killed on drop.
struct Serve {
    child: std::process::Child,
    lines: std::sync::mpsc::Receiver<String>,
    seen: String,
}

impl Serve {
    fn start(site: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_trug"))
            .current_dir(site)
            .env("TRUG_CACHE_DIR", site.join("cache"))
            .env_remove("HELLO_USER")
            .args(["serve", "--offline", "--port", "0"])
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            lines,
            seen: String::new(),
        }
    }

    /// Waits for a stderr line containing `text` and returns it.
    fn wait_for(&mut self, text: &str) -> String {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    self.seen.push_str(&line);
                    self.seen.push('\n');
                    if line.contains(text) {
                        return line;
                    }
                }
                Err(_) => panic!("no {text:?} in:\n{}", self.seen),
            }
        }
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn get(addr: &str, path: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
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

    let mut serve = Serve::start(&site);
    serve.wait_for("hello-module");
    serve.wait_for("for a change to rebuild");
    let line = serve.wait_for("Serving");
    let url = line.split_whitespace().last().unwrap().to_owned();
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
    serve.wait_for("Reloaded");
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
