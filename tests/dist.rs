//! What `trug build` and `trug clean` do with a `dist` that is not theirs to delete. Each test
//! works on a project it makes in a temporary directory of its own.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Every file below a directory, with its contents, but for what cargo notes of rustc in its
/// target directory whenever it is asked something.
fn snapshot(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(at) = pending.pop() {
        for entry in std::fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if !path.ends_with(".rustc_info.json") {
                let text = std::fs::read_to_string(&path).unwrap();
                out.push((path, text));
            }
        }
    }
    out.sort();
    out
}

/// A temporary directory with a project in `app` and a file beside it. The page's stylesheet is
/// in `style`, and a hook prints trug's version on stdout.
struct Project {
    top: PathBuf,
    app: PathBuf,
}

impl Project {
    fn new(name: &str) -> Self {
        let top = std::env::temp_dir().join(format!("trug-dist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let app = top.join("app");
        for dir in ["src", "style"] {
            std::fs::create_dir_all(app.join(dir)).unwrap();
        }
        let project = Self {
            top: top.canonicalize().unwrap(),
            app: app.canonicalize().unwrap(),
        };
        project.write("../beside.txt", "beside");
        project.write("notes.txt", "notes");
        project.write("src/main.rs", "fn main() {}");
        project.write("style/a.css", "a { b: c }");
        project.write(
            "index.html",
            "<head><link data-trug rel=\"css\" href=\"style/a.css\"></head>",
        );
        project.config("");
        project
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.app.join(path), text).unwrap();
    }

    /// Writes `Trug.toml` with `build` and the hook.
    fn config(&self, build: &str) {
        self.write(
            "Trug.toml",
            &format!(
                "{build}\n[[hooks]]\nstage = \"pre_build\"\ncommand = [{:?}, \"--version\"]\n",
                env!("CARGO_BIN_EXE_trug")
            ),
        );
    }

    fn run(&self, args: &[&str]) -> Output {
        // Never outside the temporary directory, whatever `args` say.
        assert!(self.app.starts_with(&self.top));
        Command::new(env!("CARGO_BIN_EXE_trug"))
            .current_dir(&self.app)
            .env("TRUG_CACHE_DIR", self.top.join("cache"))
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_BUILD_TARGET_DIR")
            .args(["--color", "never"])
            .args(args)
            .output()
            .unwrap()
    }

    /// Asserts that `args` fail saying `error`, before any hook, and delete nothing.
    fn refuses(&self, args: &[&str], error: &str) {
        let before = snapshot(&self.top);
        let output = self.run(args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}: {stderr}");
        assert!(stderr.contains(error), "{args:?}: {stderr}");
        let hook = concat!("trug ", env!("CARGO_PKG_VERSION"));
        assert!(
            !String::from_utf8_lossy(&output.stdout).contains(hook),
            "{args:?} ran the hook"
        );
        assert_eq!(snapshot(&self.top), before, "{args:?}");
    }

    fn succeeds(&self, args: &[&str]) {
        let output = self.run(args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}: {stderr}");
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

#[test]
fn a_dist_holding_the_project_is_refused() {
    let project = Project::new("project");
    for command in ["build", "clean"] {
        project.refuses(&[command, "-d", "."], "it is the project root");
        project.refuses(&[command, "-d", ".."], "it contains the project root");
        let app = project.app.display().to_string();
        project.refuses(&[command, "-d", &app], "it is the project root");
    }
    for (dist, error) in [
        ("", "it is the project root"),
        (".", "it is the project root"),
        ("..", "it contains the project root"),
        ("src/..", "it is the project root"),
        ("style", "it contains a directive's source"),
        ("index.html", "it is the page"),
    ] {
        project.config(&format!("[build]\ndist = {dist:?}\n"));
        project.refuses(&["build"], error);
        project.refuses(&["clean"], error);
    }
}

#[test]
fn a_cache_holding_the_project_is_not_cleaned() {
    let project = Project::new("cache");
    project.write("notes.txt", "notes");
    for cache in [".", "..", "src/.."] {
        let before = snapshot(&project.top);
        let output = Command::new(env!("CARGO_BIN_EXE_trug"))
            .current_dir(&project.app)
            .env("TRUG_CACHE_DIR", cache)
            .args(["clean", "--tools"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{cache}: {stderr}");
        assert!(stderr.contains("cannot be used as the cache"), "{stderr}");
        assert_eq!(snapshot(&project.top), before, "{cache}");
    }
    std::fs::create_dir(project.top.join("cache")).unwrap();
    project.succeeds(&["clean", "--tools"]);
    assert!(!project.top.join("cache").exists());
}

#[test]
fn a_bad_not_found_fails_before_the_hooks() {
    let project = Project::new("not-found");
    for (path, error) in [
        ("index.html", "would replace index.html"),
        ("../x", "must be a relative path inside dist"),
    ] {
        project.config(&format!("[build]\nnot_found = {path:?}\n"));
        project.refuses(&["build"], error);
    }
}

#[test]
fn a_copied_directory_holding_dist_leaves_it_out() {
    let project = Project::new("copy-around");
    project.write(
        "index.html",
        "<head><link data-trug rel=\"copy-dir\" href=\"..\" data-target-path=\"all\"></head>",
    );
    for _ in 0..2 {
        project.succeeds(&["build"]);
        let all = project.app.join("dist/all");
        assert!(all.join("beside.txt").is_file());
        assert!(all.join("app/notes.txt").is_file());
        assert!(!all.join("app/dist").exists());
        let names = std::fs::read_dir(all.join("app")).unwrap();
        let mut names = names.map(|e| e.unwrap().file_name());
        assert!(!names.any(|n| n.to_string_lossy().starts_with(".dist")));
    }
}

#[test]
fn a_dist_holding_the_current_directory_is_refused() {
    let project = Project::new("cwd");
    std::fs::create_dir_all(project.app.join("out/inner")).unwrap();
    project.write("out/inner/keep.txt", "keep");
    for command in ["build", "clean"] {
        let output = Command::new(env!("CARGO_BIN_EXE_trug"))
            .current_dir(project.app.join("out/inner"))
            .args([command, "-c", "../../Trug.toml", "-d", ".."])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{stderr}");
        assert!(stderr.contains("the current directory"), "{stderr}");
        assert!(project.app.join("out/inner/keep.txt").exists());
    }
}

#[test]
fn the_apps_sources_are_refused() {
    let project = Project::new("sources");
    project.write(
        "Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    );
    project.config("[build]\ndist = \"src\"\n");
    project.refuses(&["build"], "it is the app's sources");
    project.refuses(&["clean"], "it is the app's sources");
}

/// `serve` with an address it can't use, so that it ends whatever it makes of `dist`.
const SERVE: &[&str] = &["serve", "--address", "my-laptop"];

/// What a `dist` colliding with trug's caches is told.
const CACHES: &str = "where trug keeps its caches; set `dist` to another directory";

#[test]
fn a_dist_colliding_with_trugs_caches_is_refused() {
    let project = Project::new("caches");
    for dir in ["bindgen", "include", "modules"] {
        let dir = project.app.join("target/trug").join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("kept"), "kept").unwrap();
    }
    for dist in [
        "target",
        "target/trug",
        "target/trug/bindgen",
        "target/trug/include/x",
        "target/trug/modules/target",
    ] {
        project.config(&format!("[build]\ndist = {dist:?}\n"));
        for command in [&["build"][..], &["check"], &["clean"], SERVE] {
            project.refuses(command, CACHES);
            let output = project.run(command);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!stderr.contains("trug clean"), "{stderr}");
        }
    }
}

#[test]
fn a_dist_beside_trugs_caches_is_built() {
    let project = Project::new("beside-caches");
    project.config("[build]\ndist = \"target/trug/dist\"\n");
    for _ in 0..2 {
        project.succeeds(&["build"]);
        assert!(project.app.join("target/trug/dist/index.html").is_file());
    }
    for command in [&["check"][..], SERVE] {
        let output = project.run(command);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains(CACHES), "{stderr}");
    }
    project.succeeds(&["clean"]);
    assert!(!project.app.join("target/trug/dist").exists());
}

#[test]
fn the_caches_are_where_cargo_says() {
    let project = Project::new("caches-app");
    project.write(
        "Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n",
    );
    std::fs::create_dir(project.app.join(".cargo")).unwrap();
    project.write(".cargo/config.toml", "[build]\ntarget-dir = \"../out\"\n");
    // Writes Cargo.lock, which the snapshots would otherwise find new.
    project.run(&["check"]);
    assert!(project.app.join("Cargo.lock").is_file());

    // The hooks come before the app's metadata, and the dist is refused before them. Neither
    // directory is there yet.
    for dist in ["../out/trug", "../out/trug/bindgen"] {
        project.config(&format!("[build]\ndist = {dist:?}\n"));
        for command in [&["build"][..], &["check"], &["clean"], SERVE] {
            project.refuses(command, CACHES);
        }
    }
    // Without hooks, whether or not something is there which no build would replace.
    project.write("Trug.toml", "[build]\ndist = \"../out/trug\"\n");
    project.refuses(&["build"], CACHES);
    std::fs::create_dir_all(project.top.join("out/trug/bindgen")).unwrap();
    project.write("../out/trug/bindgen/kept", "kept");
    project.refuses(&["build"], CACHES);

    // `target` beside the app is not cargo's here.
    project.config("[build]\ndist = \"target/trug\"\n");
    project.succeeds(&["clean"]);

    // The environment comes before the configuration.
    for command in ["build", "check", "clean"] {
        let output = Command::new(env!("CARGO_BIN_EXE_trug"))
            .current_dir(&project.app)
            .env("TRUG_CACHE_DIR", project.top.join("cache"))
            .env("CARGO_TARGET_DIR", project.app.join("target"))
            .args(["--color", "never", command])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{command}: {stderr}");
        assert!(stderr.contains(CACHES), "{command}: {stderr}");
    }
}

#[test]
fn a_directory_trug_did_not_build_is_kept_until_cleaned() {
    let project = Project::new("foreign");
    std::fs::create_dir(project.app.join("public")).unwrap();
    // Nothing in it to lose.
    project.succeeds(&["build", "-d", "public"]);
    assert!(project.app.join("public/index.html").is_file());
    // Built by trug, so replaced.
    project.write("public/extra.txt", "extra");
    project.succeeds(&["build", "-d", "public"]);
    assert!(!project.app.join("public/extra.txt").exists());

    std::fs::remove_dir_all(project.app.join("public/.trug")).unwrap();
    project.write("public/mine.txt", "mine");
    let public = Path::new("app").join("public");
    project.refuses(
        &["build", "-d", "public"],
        &format!("{}: is not empty", public.display()),
    );
    project.refuses(&["build", "-d", "public"], "`trug clean`");
    project.succeeds(&["clean", "-d", "public"]);
    assert!(!project.app.join("public").exists());
    project.succeeds(&["build", "-d", "public"]);
    assert!(project.app.join("src/main.rs").is_file());
}

#[cfg(unix)]
#[test]
fn a_linked_dist_is_built_at_its_target() {
    use std::os::unix::fs::symlink;
    let project = Project::new("linked");
    let www = project.top.join("www");
    std::fs::create_dir(&www).unwrap();
    symlink(&www, project.app.join("dist")).unwrap();
    project.succeeds(&["build"]);
    assert!(project.app.join("dist").is_symlink());
    assert!(www.join("index.html").is_file());

    project.succeeds(&["clean"]);
    assert!(project.app.join("dist").is_symlink());
    assert_eq!(std::fs::read_dir(&www).unwrap().count(), 0);

    std::fs::write(www.join("mine.txt"), "mine").unwrap();
    project.refuses(&["build"], "which is not empty");
    project.refuses(&["clean"], "which trug did not build");

    // A link to the project is the project.
    std::fs::remove_file(project.app.join("dist")).unwrap();
    symlink(&project.app, project.app.join("dist")).unwrap();
    let before = std::fs::read_dir(&project.app).unwrap().count();
    for command in ["build", "clean"] {
        let output = project.run(&[command]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("it is the project root"), "{stderr}");
    }
    assert_eq!(std::fs::read_dir(&project.app).unwrap().count(), before);
}
