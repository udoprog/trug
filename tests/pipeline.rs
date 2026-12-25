//! Rebuilds with a kept [`Pipeline`]: which steps run again after an edit, and that the dist
//! they leave is the one a fresh build makes.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once};

use common::fixture;
use trug::build::{BuildRequest, ConfigFile, OutputKind, Pipeline, StepId};
use trug::config::Config;
use trug::{Event, Query, Reporter};

fn work_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/trug-tests")
}

/// The caches `tests/build.rs` uses, so wasm-bindgen is installed once for both.
fn setup() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: every test calls this before anything reads the environment or spawns.
        unsafe {
            std::env::set_var("CARGO_TARGET_DIR", work_dir().join("target"));
            std::env::set_var("TRUG_CACHE_DIR", work_dir().join("cache"));
        }
    });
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

/// A page with one stylesheet and no Rust app.
fn styled_page(name: &str, toml: &str) -> PathBuf {
    let root = work_dir().join("pipeline").join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("index.html"),
        "<head><link data-trug rel=\"scss\" href=\"main.scss\"></head>",
    )
    .unwrap();
    std::fs::write(root.join("main.scss"), ".a { color: red; }\n").unwrap();
    std::fs::write(root.join("Trug.toml"), toml).unwrap();
    root
}

#[test]
fn a_stylesheet_over_budget_fails_the_build() {
    setup();
    let root = styled_page("budget", "");
    let file = ConfigFile {
        path: root.join("Trug.toml"),
        dist: None,
        optional: false,
    };
    let mut builder = Builder::new(&root, Config::default());
    builder.pipeline = Pipeline::new(builder.request.clone()).with_config_file(file.clone());

    let report = builder.pipeline.build().unwrap();
    let size = report.stylesheets[0].size;
    assert_eq!(report.stylesheets[0].source, Path::new("main.scss"));
    // The size is of the CSS a release build writes: dev's source map is not counted.
    let release = trug::build::build(&BuildRequest {
        fs: terrarium::Real::new().into(),
        config: Config::default(),
        release: true,
        ..builder.request.clone()
    })
    .unwrap();
    assert_eq!(release.stylesheets[0].size, size);
    let css = release
        .files
        .iter()
        .find(|file| file.kind == OutputKind::Style)
        .unwrap();
    assert_eq!(css.size, size);

    let write = |budget: u64| {
        std::fs::write(&file.path, format!("[style]\nbudget = {budget}\n")).unwrap();
    };
    write(size);
    builder.pipeline.build().unwrap();
    let dist = std::fs::read(root.join("dist/index.html")).unwrap();

    // Only the budget changed: the style is reused, and still checked.
    write(size - 1);
    let error = builder.pipeline.build().unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "main.scss: the compiled stylesheet is {size} bytes, over the [style] budget of {} \
             bytes",
            size - 1
        )
    );
    assert!(error.inputs().files.contains(&root.join("main.scss")));
    assert_eq!(std::fs::read(root.join("dist/index.html")).unwrap(), dist);

    write(size);
    builder.pipeline.build().unwrap();
}

#[test]
fn only_what_changed_since_it_was_read_is_stale() {
    setup();
    let root = styled_page("stale", "");
    let file = ConfigFile {
        path: root.join("Trug.toml"),
        dist: None,
        optional: false,
    };
    let mut builder = Builder::new(&root, Config::default());
    builder.pipeline = Pipeline::new(builder.request.clone()).with_config_file(file);
    // Written just before the build, as after a checkout.
    for name in ["index.html", "main.scss", "Trug.toml"] {
        let text = std::fs::read(root.join(name)).unwrap();
        std::fs::write(root.join(name), text).unwrap();
    }
    builder.pipeline.build().unwrap();
    assert_eq!(builder.pipeline.stale(), [] as [PathBuf; 0]);
    for name in ["Trug.toml", "index.html", "main.scss"] {
        let text = std::fs::read_to_string(root.join(name)).unwrap();
        std::fs::write(root.join(name), text + "\n").unwrap();
    }
    let stale = ["Trug.toml", "index.html", "main.scss"].map(|name| root.join(name));
    assert_eq!(builder.pipeline.stale(), stale);
}

/// A pipeline over `root` and the steps it started, drained by [`Builder::build`].
struct Builder {
    request: BuildRequest,
    pipeline: Pipeline,
    started: Arc<Mutex<Vec<&'static str>>>,
}

/// What a rebuild did.
struct Built {
    started: Vec<&'static str>,
    ran: Vec<StepId>,
    reused: Vec<StepId>,
}

impl Builder {
    fn new(root: &Path, config: Config) -> Self {
        let started = Arc::new(Mutex::new(Vec::new()));
        let seen = started.clone();
        let request = BuildRequest {
            fs: terrarium::Real::new().into(),
            config,
            root: root.to_owned(),
            query: Query {
                offline: true,
                ..Query::default()
            },
            release: false,
            jobs: None,
            public_url: None,
            quiet: true,
            color: false,
            reporter: Reporter::new(move |event| {
                if let Event::StepStarted { step, .. } = event {
                    seen.lock().unwrap().push(*step);
                }
            }),
        };
        // A first build writes `Cargo.lock` and `Trug.lock` while its steps run, so they
        // rerun once more; settle those before the builds under test.
        if let Err(error) = Pipeline::new(request.clone()).build() {
            panic!("{}", error.detail());
        }
        started.lock().unwrap().clear();
        Self {
            pipeline: Pipeline::new(request.clone()),
            request,
            started,
        }
    }

    /// Builds once edits have settled, as `trug serve`'s debounce does: an input written within
    /// moments of its step starting counts as changed again on the next build.
    fn build(&mut self) -> Built {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let report = match self.pipeline.build() {
            Ok(report) => report,
            Err(error) => panic!("{}", error.detail()),
        };
        Built {
            started: std::mem::take(&mut *self.started.lock().unwrap()),
            ran: report.ran,
            reused: report.reused,
        }
    }

    /// Asserts that dist is what a build without records makes, byte for byte.
    fn assert_fresh(&self) {
        let dist = self.request.config.paths(&self.request.root).dist;
        let incremental = snapshot(&dist);
        let mut fresh = Pipeline::new(self.request.clone());
        if let Err(error) = fresh.build() {
            panic!("{}", error.detail());
        }
        self.started.lock().unwrap().clear();
        assert_eq!(incremental, snapshot(&dist));
    }
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(at) = pending.pop() {
        for entry in std::fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                out.insert(path.strip_prefix(dir).unwrap().to_owned(), bytes);
            }
        }
    }
    out
}

fn append(path: &Path, text: &str) {
    let mut contents = std::fs::read_to_string(path).unwrap();
    contents.push_str(text);
    std::fs::write(path, contents).unwrap();
}

#[test]
fn rustless_page_reruns_only_what_an_edit_reaches() {
    setup();
    let site = work_dir().join("pipeline-rustless");
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(site.join("assets")).unwrap();
    std::fs::write(site.join("assets/a.txt"), "a").unwrap();
    std::fs::write(site.join("main.scss"), "p { color: red; }\n").unwrap();
    std::fs::write(
        site.join("index.html"),
        "<!DOCTYPE html>\n<html><head>\
         <link data-trug rel=\"scss\" href=\"main.scss\">\
         <link data-trug rel=\"copy-dir\" href=\"assets\">\
         </head><body>hi</body></html>\n",
    )
    .unwrap();
    let tiny = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules/tiny");
    let toml = format!("[[module]]\npackage = \"tiny-module\"\npath = {tiny:?}\ndir = \"built\"\n");
    std::fs::write(site.join("Trug.toml"), &toml).unwrap();
    let config = Config::load(&terrarium::Real::new().into(), &site.join("Trug.toml")).unwrap();
    let mut builder = Builder::new(&site, config);

    let first = builder.build();
    assert_eq!(first.started, ["styles", "modules", "output", "swap"]);
    assert!(first.reused.is_empty());

    let again = builder.build();
    assert_eq!(again.started, ["output", "swap"]);
    assert_eq!(
        again.reused,
        [StepId::Style(0), StepId::Module(0), StepId::Static(0)]
    );

    std::fs::write(site.join("assets/a.txt"), "edited").unwrap();
    let copied = builder.build();
    assert_eq!(copied.started, ["output", "swap"]);
    assert_eq!(copied.ran, [StepId::Static(0), StepId::Output]);
    builder.assert_fresh();

    append(&site.join("main.scss"), "a { color: blue; }\n");
    let styled = builder.build();
    assert_eq!(styled.started, ["styles", "output", "swap"]);
    assert_eq!(styled.ran, [StepId::Style(0), StepId::Output]);
    builder.assert_fresh();

    let _ = std::fs::remove_dir_all(&site);
}

// The page's directory is listed to resolve the `@use`, and each build makes its staging there.
#[test]
fn a_stylesheet_beside_dist_is_reused() {
    setup();
    let root = styled_page("beside-dist", "");
    std::fs::write(
        root.join("index.html"),
        "<head><link data-trug rel=\"scss\" href=\"main.scss\">\
         <link data-trug rel=\"copy-file\" href=\"a.txt\"></head>",
    )
    .unwrap();
    std::fs::write(root.join("main.scss"), "@use \"p\";\n").unwrap();
    std::fs::write(root.join("_p.scss"), "p { color: red; }\n").unwrap();
    std::fs::write(root.join("a.txt"), "a").unwrap();
    let mut builder = Builder::new(&root, Config::default());
    builder.build();
    for text in ["b", "c"] {
        std::fs::write(root.join("a.txt"), text).unwrap();
        let again = builder.build();
        assert_eq!(again.reused, [StepId::Style(0)], "{:?}", again.ran);
    }
    // A file which `@use "p"` would be ambiguous with.
    std::fs::write(root.join("p.scss"), "").unwrap();
    assert!(builder.pipeline.build().is_err());
}

// What only a removed step read no longer starts a build, but a build which fails before it
// gets to know its steps goes on watching.
#[test]
fn removed_steps_are_forgotten() {
    setup();
    let trug = env!("CARGO_BIN_EXE_trug");
    let tiny = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules/tiny");
    let toml = format!(
        "[[hooks]]\nstage = \"pre_build\"\ncommand = [{trug:?}, \"--version\"]\n\
         inputs = [\"gen/*.txt\"]\noutputs = []\n\n\
         [[module]]\npackage = \"tiny-module\"\npath = {tiny:?}\n"
    );
    let root = styled_page("removed-steps", &toml);
    std::fs::create_dir(root.join("gen")).unwrap();
    std::fs::write(root.join("gen/a.txt"), "").unwrap();
    let path = root.join("Trug.toml");
    let mut builder = Builder::new(
        &root,
        Config::load(&terrarium::Real::new().into(), &path).unwrap(),
    );
    let file = ConfigFile {
        path: path.clone(),
        dist: None,
        optional: false,
    };
    builder.pipeline = Pipeline::new(builder.request.clone()).with_config_file(file);
    let read = [root.join("gen/a.txt"), root.join("Trug.lock")];
    let reads = |builder: &Builder| read.each_ref().map(|path| builder.pipeline.reads(path));
    builder.build();
    assert_eq!(reads(&builder), [true, true]);

    std::fs::write(&path, "[[hooks").unwrap();
    assert!(builder.pipeline.build().is_err());
    assert_eq!(reads(&builder), [true, true]);

    std::fs::write(&path, "").unwrap();
    builder.build();
    assert_eq!(reads(&builder), [false, false]);
    assert!(builder.pipeline.reads(&root.join("main.scss")));
}

#[cfg(unix)]
#[test]
fn declared_hooks_run_only_when_their_inputs_change_or_outputs_are_missing() {
    setup();
    let site = work_dir().join("pipeline-declared-hooks");
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(site.join("gen")).unwrap();
    std::fs::write(site.join("gen/colour.txt"), "red").unwrap();
    std::fs::write(site.join("notes.md"), "").unwrap();
    std::fs::write(site.join("main.scss"), "@use \"gen\";\n").unwrap();
    std::fs::write(
        site.join("index.html"),
        "<!DOCTYPE html>\n<html><head>\
         <link data-trug rel=\"scss\" href=\"main.scss\">\
         </head><body>hi</body></html>\n",
    )
    .unwrap();
    // Writes a stylesheet beside the page and a file into dist, both from its one input.
    let script = "printf 'p { color: %s; }\\n' \"$(cat gen/colour.txt)\" > _gen.scss && \
                  cp gen/colour.txt \"$TRUG_STAGING_DIR/colour.txt\"";
    let toml = format!(
        "[[hooks]]\nstage = \"pre_build\"\ncommand = [\"sh\", \"-c\", {script:?}]\n\
         inputs = [\"gen/*.txt\"]\noutputs = [\"_gen.scss\"]\n"
    );
    std::fs::write(site.join("Trug.toml"), &toml).unwrap();
    let config = Config::load(&terrarium::Real::new().into(), &site.join("Trug.toml")).unwrap();
    let dist = site.join("dist");
    let mut builder = Builder::new(&site, config);

    let first = builder.build();
    assert_eq!(first.started, ["hooks", "styles", "output", "swap"]);

    // Nothing it reads changed: skipped, and what it put in dist is put there again.
    std::fs::write(site.join("notes.md"), "edited").unwrap();
    let again = builder.build();
    assert_eq!(again.started, ["output", "swap"]);
    assert_eq!(again.reused, [StepId::Hooks, StepId::Style(0)]);
    assert_eq!(
        std::fs::read_to_string(dist.join("colour.txt")).unwrap(),
        "red"
    );
    builder.assert_fresh();

    // An input changed: the hook runs, and the style that reads its output with it.
    std::fs::write(site.join("gen/colour.txt"), "blue").unwrap();
    let edited = builder.build();
    assert_eq!(edited.started, ["hooks", "styles", "output", "swap"]);
    assert_eq!(
        std::fs::read_to_string(dist.join("colour.txt")).unwrap(),
        "blue"
    );
    let css = snapshot(&dist)
        .into_iter()
        .find(|(path, _)| path.extension().is_some_and(|e| e == "css"))
        .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
        .unwrap();
    assert!(css.contains("blue"), "{css}");

    // A new input appears.
    std::fs::write(site.join("gen/other.txt"), "").unwrap();
    assert_eq!(builder.build().ran.first(), Some(&StepId::Hooks));
    // An output goes missing.
    std::fs::remove_file(site.join("_gen.scss")).unwrap();
    assert_eq!(builder.build().ran.first(), Some(&StepId::Hooks));
    assert!(site.join("_gen.scss").exists());
    assert_eq!(builder.build().reused.first(), Some(&StepId::Hooks));
    // The watcher's view: the inputs are read, the outputs and the rest are not.
    assert!(builder.pipeline.reads(&site.join("gen/new.txt")));
    assert!(!builder.pipeline.reads(&site.join("docs/notes.md")));
    // The style reads the output, though the watcher ignores it: the hook rewriting it is not
    // a change of its own, and the style sees the new contents by its fingerprint.
    assert!(builder.pipeline.reads(&site.join("_gen.scss")));

    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn a_dist_written_with_dots_is_no_hooks_input() {
    setup();
    let root = work_dir().join("pipeline-dots");
    let _ = std::fs::remove_dir_all(&root);
    let site = root.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<head></head>").unwrap();
    // The glob reaches dist, beside the project.
    std::fs::write(
        site.join("Trug.toml"),
        format!(
            "[build]\ndist = \"../out\"\n\n[[hooks]]\nstage = \"pre_build\"\n\
             command = [{:?}, \"--version\"]\ninputs = [\"../**\"]\n",
            env!("CARGO_BIN_EXE_trug")
        ),
    )
    .unwrap();
    let config = Config::load(&terrarium::Real::new().into(), &site.join("Trug.toml")).unwrap();
    let mut builder = Builder::new(&site, config);
    assert_eq!(builder.build().ran.first(), Some(&StepId::Hooks));
    std::fs::write(site.join("index.html"), "<head><title>a</title></head>").unwrap();
    // The hook reads the edited page; the build's own dist, new each time, is no change.
    assert_eq!(builder.build().ran.first(), Some(&StepId::Hooks));
    for _ in 0..2 {
        assert_eq!(builder.build().reused.first(), Some(&StepId::Hooks));
    }
    assert!(root.join("out/index.html").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_package_with_several_binaries_says_which_is_the_app() {
    setup();
    let root = work_dir().join("pipeline-binaries");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src/bin")).unwrap();
    for name in ["admin", "web"] {
        std::fs::write(root.join(format!("src/bin/{name}.rs")), "fn main() {}").unwrap();
    }
    std::fs::write(
        root.join("index.html"),
        "<link data-trug rel=\"rust\" href=\"Cargo.toml\">",
    )
    .unwrap();
    let build = |default_run: &str| {
        std::fs::write(
            root.join("Cargo.toml"),
            format!(
                "[package]\nname = \"two-bins\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\
                 {default_run}\n[workspace]\n"
            ),
        )
        .unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_trug"))
            .current_dir(&root)
            .args(["--color", "never", "build", "--offline"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    let error = build("");
    assert!(error.contains("several binaries (admin, web)"), "{error}");
    assert!(error.contains("default-run"), "{error}");
    // Past the choice, it fails for want of the wasm-bindgen crate.
    let error = build("default-run = \"web\"");
    assert!(!error.contains("several binaries"), "{error}");
    assert!(error.contains("wasm-bindgen"), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}

/// Held by each full-app test: their copies build the same package into one target dir, so
/// one's cargo would replace the other's wasm.
static FULL_APP: Mutex<()> = Mutex::new(());

/// full-app and dep-a beside it, with `Trug.toml` as given.
fn full_app(name: &str, toml: Option<&str>) -> (PathBuf, Builder) {
    full_app_with(name, toml, |_| {})
}

/// [`full_app`], with `edit` run on the app's directory before the first build.
fn full_app_with(name: &str, toml: Option<&str>, edit: impl FnOnce(&Path)) -> (PathBuf, Builder) {
    setup();
    let root = work_dir().join(name);
    let _ = std::fs::remove_dir_all(&root);
    copy_dir(&fixture("dep-a"), &root.join("dep-a"));
    let app = root.join("app");
    copy_dir(&fixture("full-app"), &app);
    if let Some(toml) = toml {
        std::fs::write(app.join("Trug.toml"), toml).unwrap();
    }
    edit(&app);
    let config = Config::load(&terrarium::Real::new().into(), &app.join("Trug.toml")).unwrap();
    let builder = Builder::new(&app, config);
    (root, builder)
}

// Installs wasm-bindgen-cli into target/trug-tests/cache on the first run, which takes minutes.
#[test]
#[ignore]
fn full_app_reruns_only_what_an_edit_reaches() {
    let _lock = FULL_APP.lock().unwrap_or_else(|e| e.into_inner());
    let (root, mut builder) = full_app("pipeline-full", Some(""));
    let app = root.join("app");
    let first = builder.build();
    assert_eq!(
        first.started,
        ["styles", "cargo", "wasm-bindgen", "output", "swap"]
    );

    let again = builder.build();
    assert_eq!(again.started, ["output", "swap"]);
    assert!(again.reused.contains(&StepId::Cargo), "{:?}", again.reused);

    append(&app.join("style/main.scss"), ".edited { color: teal; }\n");
    let styled = builder.build();
    assert_eq!(styled.started, ["styles", "output", "swap"]);
    assert_eq!(styled.ran, [StepId::Style(0), StepId::Output]);
    builder.assert_fresh();

    append(&app.join("src/lib.rs"), "\npub fn edited() {}\n");
    let built = builder.build();
    assert_eq!(built.started, ["cargo", "wasm-bindgen", "output", "swap"]);
    assert!(!built.ran.contains(&StepId::Style(0)), "{:?}", built.ran);
    builder.assert_fresh();

    // A partial of dep-a, outside the app: only the stylesheet that loads it.
    append(
        &root.join("dep-a/style/_base.scss"),
        ".a-edited { color: teal; }\n",
    );
    let partial = builder.build();
    assert_eq!(partial.ran, [StepId::Style(0), StepId::Output]);
    builder.assert_fresh();

    std::fs::write(app.join("assets/hello.txt"), "edited\n").unwrap();
    let copied = builder.build();
    assert_eq!(copied.started, ["output", "swap"]);
    // The icon is the first static, then the two copy-dirs.
    assert_eq!(copied.ran, [StepId::Static(1), StepId::Output]);
    builder.assert_fresh();

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn class_constants_are_generated_before_cargo_and_only_when_they_change() {
    let _lock = FULL_APP.lock().unwrap_or_else(|e| e.into_inner());
    let (root, mut builder) = full_app_with(
        "pipeline-classes",
        Some("[style]\nclasses = true\n"),
        // The first build compiles it, so the file is there before cargo runs.
        |app| append(&app.join("src/lib.rs"), "\npub mod style;\n"),
    );
    let app = root.join("app");
    let generated = app.join("src/style.rs");
    let text = std::fs::read_to_string(&generated).unwrap();
    assert!(text.starts_with("// @generated by trug"), "{text}");
    // The app's `.main` and `.plain`; dep-a's classes stay dep-a's.
    assert!(text.contains("pub const MAIN: &str = \"main\";"), "{text}");
    assert!(
        text.contains("pub const PLAIN: &str = \"plain\";"),
        "{text}"
    );
    assert!(!text.contains("a-base"), "{text}");
    let mtime = || std::fs::metadata(&generated).unwrap().modified().unwrap();
    let before = mtime();
    builder.build();
    let settled = builder.build();
    assert_eq!(settled.started, ["output", "swap"]);
    assert_eq!(mtime(), before);

    // A style edit that leaves the classes alone does not touch the file or cargo.
    append(&app.join("style/main.scss"), ".main { color: teal; }\n");
    let same = builder.build();
    assert_eq!(same.started, ["styles", "output", "swap"]);
    assert_eq!(mtime(), before);

    // A new class is written, and cargo builds with it.
    append(
        &app.join("style/main.scss"),
        ".added-class { color: teal; }\n",
    );
    let added = builder.build();
    assert!(added.ran.contains(&StepId::Cargo), "{:?}", added.ran);
    let text = std::fs::read_to_string(&generated).unwrap();
    assert!(text.contains("pub const ADDED_CLASS: &str"), "{text}");
    // Written before cargo started, it does not make cargo run again.
    let again = builder.build();
    assert_eq!(again.started, ["output", "swap"]);
    builder.assert_fresh();

    // `--locked` fails on a stale file instead of writing it.
    append(&app.join("style/main.scss"), ".stale { color: teal; }\n");
    let mut request = builder.request.clone();
    request.query.locked = true;
    let error = Pipeline::new(request).build().unwrap_err().to_string();
    let file = Path::new("src").join("style.rs").display().to_string();
    assert!(
        error.contains(&file) && error.contains("--locked"),
        "{error}"
    );
    assert_eq!(std::fs::read_to_string(&generated).unwrap(), text);

    // The committed file is all plain cargo needs: no trug, no TRUG_INCLUDE_DIR.
    let status = std::process::Command::new(env!("CARGO"))
        .args(["check", "--offline", "--quiet", "--manifest-path"])
        .arg(app.join("Cargo.toml"))
        .env_remove("TRUG_INCLUDE_DIR")
        .status()
        .unwrap();
    assert!(status.success());

    let _ = std::fs::remove_dir_all(&root);
}

// Cargo reads its configuration and the toolchain's from any directory above the app.
#[test]
#[ignore]
fn a_cargo_configuration_which_appears_reruns_cargo() {
    let _lock = FULL_APP.lock().unwrap_or_else(|e| e.into_inner());
    let (root, mut builder) = full_app("pipeline-cargo-config", Some(""));
    builder.build();
    let quiet = builder.build();
    assert!(quiet.reused.contains(&StepId::Cargo), "{:?}", quiet.reused);

    let config = root.join(".cargo/config.toml");
    assert!(builder.pipeline.reads(&config));
    std::fs::create_dir(root.join(".cargo")).unwrap();
    std::fs::write(&config, "[term]\nverbose = false\n").unwrap();
    let edited = builder.build();
    assert!(edited.ran.contains(&StepId::Metadata), "{:?}", edited.ran);
    assert!(edited.ran.contains(&StepId::Cargo), "{:?}", edited.ran);
    let again = builder.build();
    assert!(again.reused.contains(&StepId::Cargo), "{:?}", again.reused);

    // Without an app, nothing cargo read matters.
    std::fs::write(root.join("app/index.html"), "<head></head>").unwrap();
    std::fs::remove_file(root.join("app/Cargo.toml")).unwrap();
    builder.build();
    assert!(!builder.pipeline.reads(&config));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn old_wasm_bindgen_output_is_removed() {
    use sha2::{Digest, Sha256};
    let _lock = FULL_APP.lock().unwrap_or_else(|e| e.into_inner());
    let (root, mut builder) = full_app("pipeline-old-output", Some(""));
    let manifest = builder.request.root.join("Cargo.toml");
    let hash = Sha256::digest(
        manifest
            .canonicalize()
            .unwrap()
            .as_os_str()
            .as_encoded_bytes(),
    );
    let app: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    let app = trug::bindgen::dir(&work_dir().join("target")).join(app);
    let _ = std::fs::remove_dir_all(&app);
    let lib = builder.request.root.join("src/lib.rs");
    let source = std::fs::read_to_string(&lib).unwrap();
    for n in 0..5 {
        std::fs::write(
            &lib,
            source.replace("wasm ran 42", &format!("wasm ran {n}")),
        )
        .unwrap();
        let built = builder.build();
        assert!(built.ran.contains(&StepId::Bindgen), "{:?}", built.ran);
    }
    let kept = std::fs::read_dir(&app).unwrap();
    let kept = kept.filter(|entry| entry.as_ref().unwrap().path().is_dir());
    assert_eq!(kept.count(), 3);
    // What the last build used is among them.
    let again = builder.build();
    assert!(
        again.reused.contains(&StepId::Bindgen),
        "{:?}",
        again.reused
    );
    builder.assert_fresh();
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&app);
}

#[test]
#[ignore]
fn hooks_always_run_and_so_does_cargo() {
    let _lock = FULL_APP.lock().unwrap_or_else(|e| e.into_inner());
    let (root, mut builder) = full_app("pipeline-hooks", None);
    builder.build();
    let again = builder.build();
    assert_eq!(
        again.started,
        ["hooks", "cargo", "output", "swap"],
        "{:?}",
        again.ran
    );
    assert!(again.reused.contains(&StepId::Bindgen));
    assert!(again.reused.contains(&StepId::Style(0)));
    builder.assert_fresh();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn declared_hooks_leave_cargo_reused() {
    let _lock = FULL_APP.lock().unwrap_or_else(|e| e.into_inner());
    let toml = "[[hooks]]\nstage = \"pre_build\"\n\
                command = [\"sh\", \"-c\", \"cp hook-in.txt hook-ran\"]\n\
                inputs = [\"hook-in.txt\"]\noutputs = [\"hook-ran\"]\n";
    let (root, mut builder) = full_app_with("pipeline-declared-hooks", Some(toml), |app| {
        std::fs::write(app.join("hook-in.txt"), "a").unwrap();
    });
    builder.build();
    let again = builder.build();
    assert_eq!(again.started, ["output", "swap"], "{:?}", again.ran);
    assert!(again.reused.contains(&StepId::Hooks));
    assert!(again.reused.contains(&StepId::Cargo));
    std::fs::write(builder.request.root.join("hook-in.txt"), "b").unwrap();
    let edited = builder.build();
    assert_eq!(
        edited.started,
        ["hooks", "output", "swap"],
        "{:?}",
        edited.ran
    );
    builder.assert_fresh();
    let _ = std::fs::remove_dir_all(&root);
}

// A build script makes the app's package a watched tree, and dist and its staging sibling sit in
// that directory, moving its mtime as each build starts: with nothing before cargo, that falls
// within cargo's racy margin, yet an unchanged rebuild still reuses cargo.
#[test]
#[ignore]
fn dist_inside_a_built_package_leaves_cargo_reused() {
    let _lock = FULL_APP.lock().unwrap_or_else(|e| e.into_inner());
    let (root, mut builder) = full_app_with("pipeline-dist-inside", Some(""), |app| {
        std::fs::write(app.join("build.rs"), "fn main() {}\n").unwrap();
        let html = std::fs::read_to_string(app.join("index.html")).unwrap();
        let html: String = html
            .lines()
            .filter(|line| !line.contains("rel=\"scss\"") && !line.contains("rel=\"css\""))
            .map(|line| format!("{line}\n"))
            .collect();
        std::fs::write(app.join("index.html"), html).unwrap();
    });
    let dist = builder.request.config.paths(&builder.request.root).dist;
    assert_eq!(dist, root.join("app/dist"));
    builder.build();
    for _ in 0..3 {
        let again = builder.build();
        assert_eq!(again.started, ["output", "swap"], "{:?}", again.ran);
        assert!(again.reused.contains(&StepId::Cargo), "{:?}", again.reused);
    }
    builder.assert_fresh();
    let _ = std::fs::remove_dir_all(&root);
}

/// The bytes of the wasm in `dist`.
fn dist_wasm(dist: &Path) -> Vec<u8> {
    snapshot(dist)
        .into_iter()
        .find(|(path, _)| path.extension().is_some_and(|e| e == "wasm"))
        .map(|(_, bytes)| bytes)
        .unwrap()
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

// A module includes a file the app compiles in through `trug-include`: an edit to what the module
// reads reruns the module and cargo, and the new bytes reach the wasm.
#[test]
#[ignore]
fn module_includes_reach_the_app_build() {
    let _lock = FULL_APP.lock().unwrap_or_else(|e| e.into_inner());
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let includer = manifest.join("tests/modules/includer");
    let helper = manifest.join("crates/trug-include");
    let toml = format!(
        "[[module]]\npackage = \"includer-module\"\npath = {includer:?}\nroot = \"..\"\nread = [\"include.txt\"]\n"
    );
    let (root, mut builder) = full_app_with("pipeline-include", Some(&toml), |app| {
        append(
            &app.join("Cargo.toml"),
            &format!("\n[build-dependencies]\ntrug-include = {{ path = {helper:?} }}\n"),
        );
        std::fs::write(
            app.join("build.rs"),
            "fn main() -> Result<(), trug_include::Error> {\n    \
             trug_include::include(\"include.txt\", b\"fallback\")?;\n    Ok(())\n}\n",
        )
        .unwrap();
        let lib = std::fs::read_to_string(app.join("src/lib.rs")).unwrap();
        let lib = lib.replace(
            "show(\"wasm ran 42\");",
            "show(include_str!(concat!(env!(\"OUT_DIR\"), \"/include.txt\")));",
        );
        std::fs::write(app.join("src/lib.rs"), lib).unwrap();
        // Outside the app's package, which its build script makes a watched tree: only the
        // include set's hash in the cargo key reruns cargo.
        std::fs::write(app.join("../include.txt"), "marker-one").unwrap();
    });
    let first = builder.build();
    assert!(first.started.contains(&"modules"), "{:?}", first.started);
    let dist = builder.request.config.paths(&builder.request.root).dist;
    let wasm = dist_wasm(&dist);
    assert!(contains(&wasm, "marker-one"));
    assert!(!contains(&wasm, "fallback"));
    assert_eq!(std::fs::read(dist.join("included.txt")).unwrap(), b"yes");

    let again = builder.build();
    assert_eq!(again.started, ["output", "swap"]);
    assert!(again.reused.contains(&StepId::Cargo), "{:?}", again.reused);

    std::fs::write(root.join("include.txt"), "marker-two").unwrap();
    let included = builder.build();
    assert_eq!(
        included.started,
        ["modules", "cargo", "wasm-bindgen", "output", "swap"]
    );
    let wasm = dist_wasm(&dist);
    assert!(contains(&wasm, "marker-two"));
    assert!(!contains(&wasm, "marker-one"));
    builder.assert_fresh();

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn rebuilds_read_the_trunk_toml_in_place_of_a_missing_trug_toml() {
    setup();
    let site = work_dir().join("pipeline-trunk-toml");
    let _ = std::fs::remove_dir_all(&site);
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(
        site.join("index.html"),
        "<!DOCTYPE html>\n<html><head></head><body>hi</body></html>\n",
    )
    .unwrap();
    let trunk = site.join("Trunk.toml");
    let trug = site.join("Trug.toml");
    std::fs::write(&trunk, "[build]\ndist = \"out\"\npublic_url = \"/\"\n").unwrap();

    let warnings = Arc::new(Mutex::new(Vec::new()));
    let reporter = Reporter::new({
        let warnings = warnings.clone();
        move |event| {
            if let Event::Warning(text) = event {
                warnings.lock().unwrap().push(text.to_string());
            }
        }
    });
    let request = BuildRequest {
        fs: terrarium::Real::new().into(),
        config: Config::default(),
        root: site.clone(),
        query: Query {
            offline: true,
            ..Query::default()
        },
        release: false,
        jobs: None,
        public_url: None,
        quiet: true,
        color: false,
        reporter,
    };
    let mut pipeline = Pipeline::new(request).with_config_file(trug::build::ConfigFile {
        path: trug.clone(),
        dist: None,
        optional: true,
    });
    let take = || std::mem::take(&mut *warnings.lock().unwrap());

    pipeline.build().unwrap();
    assert!(site.join("out/index.html").is_file());
    assert_eq!(pipeline.config_read_path(), Some(trunk.as_path()));
    let first = take();
    assert_eq!(first.len(), 2, "{first:?}");
    assert!(first[0].contains("rename it to Trug.toml"), "{first:?}");
    assert!(first[1].contains("`build.public_url`"), "{first:?}");
    // Both files are watched: an edit to either is a change to the config.
    assert!(pipeline.reads(&trunk) && pipeline.reads(&trug));

    // A rebuild repeats no warning.
    pipeline.build().unwrap();
    assert!(take().is_empty());

    // Renamed, it is read as Trug.toml, strictly.
    std::fs::write(&trug, "[build]\ndist = \"out\"\n").unwrap();
    std::fs::remove_file(&trunk).unwrap();
    pipeline.build().unwrap();
    assert_eq!(pipeline.config_read_path(), Some(trug.as_path()));
    assert!(take().is_empty());

    let _ = std::fs::remove_dir_all(&site);
}

/// The file in `dist` named `<prefix>-<hash>.css`, and its contents.
fn hashed_css(dist: &Path, prefix: &str) -> (String, String) {
    let names: Vec<_> = std::fs::read_dir(dist)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(&format!("{prefix}-")) && n.ends_with(".css"))
        .collect();
    assert_eq!(names.len(), 1, "{prefix}-*.css: {names:?}");
    let name = names.into_iter().next().unwrap();
    let text = std::fs::read_to_string(dist.join(&name)).unwrap();
    (name, text)
}

// `data-cargo-out` links what a build script wrote to `OUT_DIR`: the app's own, and a
// dependency's by `data-cargo-package`. They are read after cargo on every build, so a reused
// cargo step still links them and a rerun build script's new output replaces them.
#[test]
#[ignore]
fn cargo_out_stylesheets_are_linked_and_follow_the_build_script() {
    let _lock = FULL_APP.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let root = work_dir().join("pipeline-cargo-out");
    let _ = std::fs::remove_dir_all(&root);
    copy_dir(&fixture("cargo-out-dep"), &root.join("cargo-out-dep"));
    let app = root.join("cargo-out-app");
    copy_dir(&fixture("cargo-out-app"), &app);
    let mut builder = Builder::new(&app, Config::default());
    let dist = builder.request.config.paths(&app).dist;

    builder.build();
    let (generated, text) = hashed_css(&dist, "generated");
    assert_eq!(text, ".generated { color: red }\n");
    let (dep, text) = hashed_css(&dist, "dep");
    assert_eq!(text, ".dep { color: blue }\n");
    let index = std::fs::read_to_string(dist.join("index.html")).unwrap();
    for name in [&generated, &dep] {
        let link = format!("<link rel=\"stylesheet\" href=\"/{name}\">");
        assert!(index.contains(&link), "{link} in {index}");
    }
    assert!(!index.contains("data-cargo"), "{index}");

    let again = builder.build();
    assert_eq!(again.started, ["output", "swap"]);
    assert_eq!(hashed_css(&dist, "generated").0, generated);
    builder.assert_fresh();

    let script = app.join("build.rs");
    let source = std::fs::read_to_string(&script).unwrap();
    std::fs::write(&script, source.replace("color: red", "color: green")).unwrap();
    let edited = builder.build();
    assert!(edited.started.contains(&"cargo"), "{:?}", edited.started);
    let (renamed, text) = hashed_css(&dist, "generated");
    assert_eq!(text, ".generated { color: green }\n");
    assert_ne!(renamed, generated);
    let index = std::fs::read_to_string(dist.join("index.html")).unwrap();
    assert!(index.contains(&renamed), "{renamed} in {index}");
    assert_eq!(hashed_css(&dist, "dep").0, dep);
    builder.assert_fresh();

    let _ = std::fs::remove_dir_all(&root);
}
