//! The trug-icons module end to end on the `icons-app` fixture: the generated `style::Icon`,
//! the hashed files in dist, rustc's warnings for the unused variants, the output cache and
//! rebuilds after icons are added, edited and removed.
//!
//! Each builds a Rust app, so like `tests/build.rs` they are ignored by default: they need
//! wasm-bindgen 0.2.130 in `target/trug-tests/cache`, which the first run downloads.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};

use common::fixture;
use trug::build::{BuildRequest, Pipeline, Report, StepId};
use trug::config::Config;
use trug::{Query, Reporter};

fn work_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/trug-tests")
}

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

/// One app build at a time: they share the target dir.
static APP: Mutex<()> = Mutex::new(());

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

fn icons_module() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("crates/trug-icons")
}

/// The `Trug.toml` of the icons app, with `entry` added to its `[[module]]`.
fn trug_toml(entry: &str) -> String {
    format!(
        "[style]\nclasses = true\n\n\
         [[module]]\npackage = \"trug-icons\"\npath = {:?}\nread = [\"icons/*.svg\"]\n{entry}\n\
         [module.config]\ndynamic = [\"flag-*\"]\n",
        icons_module()
    )
}

/// A copy of the icons app under `name`, with `Trug.toml` from [`trug_toml`].
fn app(name: &str, entry: &str) -> PathBuf {
    setup();
    let app = work_dir().join(name);
    let _ = std::fs::remove_dir_all(&app);
    copy_dir(&fixture("icons-app"), &app);
    std::fs::write(app.join("Trug.toml"), trug_toml(entry)).unwrap();
    app
}

fn request(app: &Path) -> BuildRequest {
    BuildRequest {
        config: Config::load(&app.join("Trug.toml")).unwrap(),
        root: app.to_owned(),
        query: Query {
            offline: true,
            ..Query::default()
        },
        release: false,
        jobs: None,
        public_url: None,
        quiet: true,
        color: false,
        reporter: Reporter::default(),
    }
}

fn build(pipeline: &mut Pipeline) -> Report {
    // As `trug serve`'s debounce: an input written moments before a step counts again.
    std::thread::sleep(std::time::Duration::from_millis(50));
    match pipeline.build() {
        Ok(report) => report,
        Err(error) => panic!("{}", error.detail()),
    }
}

/// Each `Self::Name => "url"` arm of the generated `url()`.
fn urls(style: &str) -> Vec<(String, String)> {
    style
        .lines()
        .filter_map(|line| {
            let arm = line.trim().strip_prefix("Self::")?;
            let (name, url) = arm.split_once(" => \"")?;
            Some((name.to_owned(), url.strip_suffix("\",")?.to_owned()))
        })
        .collect()
}

/// The files under `dir`, relative to it, `/`-separated.
fn files(dir: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(at) = pending.pop() {
        for entry in std::fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let rel = path.strip_prefix(dir).unwrap();
                out.insert(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out
}

/// The dead-code warnings `cargo check` gives for the app, as rustc words them.
fn dead_code(app: &Path) -> Vec<String> {
    let output = std::process::Command::new(env!("CARGO"))
        .args([
            "check",
            "--offline",
            "--message-format=short",
            "--manifest-path",
        ])
        .arg(app.join("Cargo.toml"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    stderr
        .lines()
        .filter(|line| line.contains("never constructed") || line.contains("never used"))
        .filter_map(|line| line.split_once("warning: "))
        .map(|(_, warning)| warning.to_owned())
        .collect()
}

#[test]
#[ignore]
fn icons_reach_dist_and_style_rs() {
    let _lock = APP.lock().unwrap_or_else(|e| e.into_inner());
    let app = app("icons-flow", "");
    let mut pipeline = Pipeline::new(request(&app));
    let first = build(&mut pipeline);
    assert!(first.ran.contains(&StepId::Module(0)), "{:?}", first.ran);

    let style_rs = app.join("src/style.rs");
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert!(style.starts_with("// @generated by trug"), "{style}");
    // The class constants first, then the module's section.
    let (classes, section) = style.split_once("\n// trug module `trug-icons`\n").unwrap();
    assert!(
        classes.contains("pub const ICON: &str = \"icon\";"),
        "{style}"
    );
    assert!(section.contains("pub(crate) enum Icon {"), "{style}");
    assert!(section.contains("pub(crate) fn from_name"), "{style}");

    // Every icon in the folder is bundled under a hashed name, at the URL the enum gives.
    let dist = request(&app).config.paths(&app).dist;
    let in_dist = files(&dist);
    let urls = urls(section);
    let names: Vec<&str> = urls.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        ["Check", "FlagBlue", "FlagRed", "UnusedThing", "XMark"]
    );
    for (name, url) in &urls {
        assert!(in_dist.contains(url), "{name}: {url} not in {in_dist:?}");
        let stem = url
            .strip_prefix("icons/")
            .and_then(|f| f.strip_suffix(".svg"))
            .unwrap();
        let (stem, hash) = stem.rsplit_once('-').unwrap();
        assert_eq!(hash.len(), 16, "{url}");
        let source = std::fs::read(app.join("icons").join(format!("{stem}.svg"))).unwrap();
        assert_eq!(std::fs::read(dist.join(url)).unwrap(), source);
    }
    let svgs = in_dist.iter().filter(|f| f.ends_with(".svg")).count();
    assert_eq!(svgs, 5, "{in_dist:?}");

    // rustc warns of exactly the variant no code constructs: the dynamic ones are reached
    // through `from_name`, the rest by name.
    assert_eq!(
        dead_code(&app),
        ["variant `UnusedThing` is never constructed"]
    );

    // A rebuild with nothing changed reuses the module step and leaves style.rs alone, once
    // the first build's lock files have settled.
    let mtime = || std::fs::metadata(&style_rs).unwrap().modified().unwrap();
    let before = mtime();
    build(&mut pipeline);
    assert_eq!(mtime(), before);
    let again = build(&mut pipeline);
    assert!(again.reused.contains(&StepId::Module(0)), "{:?}", again.ran);
    assert!(again.reused.contains(&StepId::Cargo), "{:?}", again.ran);
    assert_eq!(mtime(), before);

    // A fresh pipeline replays the module's trace from the output cache: same section.
    let mut fresh = Pipeline::new(request(&app));
    let replayed = build(&mut fresh);
    assert!(
        replayed.modules.iter().all(|run| run.cached),
        "{:?}",
        replayed.modules
    );
    assert_eq!(std::fs::read_to_string(&style_rs).unwrap(), style);
    assert_eq!(mtime(), before);

    // Editing an icon reruns the module: a new hash, a new URL, the old file gone.
    std::fs::write(
        app.join("icons/check.svg"),
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M1 1\"/></svg>\n",
    )
    .unwrap();
    let edited = build(&mut pipeline);
    assert!(edited.ran.contains(&StepId::Module(0)), "{:?}", edited.ran);
    assert!(edited.ran.contains(&StepId::Cargo), "{:?}", edited.ran);
    let after = std::fs::read_to_string(&style_rs).unwrap();
    let old = urls.iter().find(|(n, _)| n == "Check").unwrap().1.clone();
    let new = self::urls(&after)
        .into_iter()
        .find(|(n, _)| n == "Check")
        .unwrap()
        .1;
    assert_ne!(old, new);
    let in_dist = files(&dist);
    assert!(
        in_dist.contains(&new) && !in_dist.contains(&old),
        "{in_dist:?}"
    );

    // Adding one adds a variant; removing one drops it.
    std::fs::copy(app.join("icons/x-mark.svg"), app.join("icons/plus.svg")).unwrap();
    std::fs::remove_file(app.join("icons/unused-thing.svg")).unwrap();
    let changed = build(&mut pipeline);
    assert!(
        changed.ran.contains(&StepId::Module(0)),
        "{:?}",
        changed.ran
    );
    let after = std::fs::read_to_string(&style_rs).unwrap();
    let names: Vec<String> = self::urls(&after).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["Check", "FlagBlue", "FlagRed", "Plus", "XMark"]);
    assert_eq!(dead_code(&app), ["variant `Plus` is never constructed"]);

    // `--locked` fails on a stale style.rs instead of writing it.
    std::fs::remove_file(app.join("icons/plus.svg")).unwrap();
    let mut locked = request(&app);
    locked.query.locked = true;
    let error = Pipeline::new(locked).build().unwrap_err().to_string();
    assert!(
        error.contains("src/style.rs") && error.contains("--locked"),
        "{error}"
    );
    assert_eq!(std::fs::read_to_string(&style_rs).unwrap(), after);

    // `trug check` compares only the class part: the sections it cannot run are not stale.
    build(&mut pipeline);
    let check = trug::check::check(&request(&app)).unwrap();
    assert!(check.stale_file.is_none(), "{:?}", check.stale_file);

    let _ = std::fs::remove_dir_all(&app);
}

#[test]
#[ignore]
fn the_entry_dir_prefixes_files_and_urls() {
    let _lock = APP.lock().unwrap_or_else(|e| e.into_inner());
    let app = app("icons-dir", "dir = \"static/app\"\n");
    let mut pipeline = Pipeline::new(request(&app));
    build(&mut pipeline);
    let style = std::fs::read_to_string(app.join("src/style.rs")).unwrap();
    let dist = request(&app).config.paths(&app).dist;
    let in_dist = files(&dist);
    let urls = urls(&style);
    assert_eq!(urls.len(), 5);
    for (name, url) in &urls {
        assert!(url.starts_with("static/app/icons/"), "{name}: {url}");
        assert!(in_dist.contains(url), "{url} not in {in_dist:?}");
    }
    let _ = std::fs::remove_dir_all(&app);
}
