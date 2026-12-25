//! The trug-icons module end to end on the `icons-app` fixture: the generated `style::Icon`,
//! the hashed files in dist, rustc's warnings for the unused variants, the output cache and
//! rebuilds after icons are added, edited and removed.
//!
//! Each builds a Rust app, so like `tests/build.rs` they are ignored by default: they need
//! wasm-bindgen 0.2.130 in `target/trug-tests/cache`, which the first run downloads.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]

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
        fs: terrarium::Real::new().into(),
        config: Config::load(&terrarium::Real::new().into(), &app.join("Trug.toml")).unwrap(),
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
        .flat_map(|(_, warning)| one_per_item(warning))
        .collect()
}

/// rustc folds several dead variants of one enum into one warning
/// (``variants `A`, `B`, and `C` are never constructed``): split it back.
fn one_per_item(warning: &str) -> Vec<String> {
    let Some(rest) = warning.strip_prefix("variants ") else {
        return vec![warning.to_owned()];
    };
    let (names, tail) = rest.split_once(" are ").unwrap();
    let mut out: Vec<String> = names
        .split('`')
        .skip(1)
        .step_by(2)
        .map(|name| format!("variant `{name}` is {tail}"))
        .collect();
    out.sort();
    out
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
    let file = Path::new("src").join("style.rs").display().to_string();
    assert!(
        error.contains(&file) && error.contains("--locked"),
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

/// A copy of the icons app under `name` pulling the `icon-kit` fixture's set: the kit
/// (copied beside it) an optional dependency behind the default feature `kit`, and
/// `Trug.toml` from [`kit_toml`].
fn kit_app(name: &str, read: &str, filter: &str) -> (PathBuf, PathBuf) {
    let app = app(name, "");
    let kit = work_dir().join(format!("{name}-kit"));
    let _ = std::fs::remove_dir_all(&kit);
    copy_dir(&fixture("icon-kit"), &kit);
    let manifest = std::fs::read_to_string(app.join("Cargo.toml")).unwrap();
    let manifest = format!(
        "{manifest}icon-kit = {{ path = {:?}, optional = true }}\n\n\
         [features]\ndefault = [\"kit\"]\nkit = [\"dep:icon-kit\"]\n",
        kit.to_string_lossy()
    );
    std::fs::write(app.join("Cargo.toml"), manifest).unwrap();
    std::fs::write(app.join("Trug.toml"), kit_toml(read, filter)).unwrap();
    (app, kit)
}

/// The icons app's `Trug.toml` with `read` grants and the `icon-kit` set's `filter`.
fn kit_toml(read: &str, filter: &str) -> String {
    format!(
        "[style]\nclasses = true\n\n\
         [[module]]\npackage = \"trug-icons\"\npath = {:?}\nread = [{read}]\n\n\
         [module.config]\ndynamic = [\"flag-*\"]\nsets = {{ icon-kit = [{filter}] }}\n",
        icons_module()
    )
}

const KIT_READ: &str = "\"icons/*.svg\", \"pkg:icon-kit/svg/*.svg\"";

/// A request whose warnings and infos land in the returned list.
fn logged(app: &Path) -> (BuildRequest, std::sync::Arc<Mutex<Vec<String>>>) {
    let lines = std::sync::Arc::new(Mutex::new(Vec::new()));
    let mut request = request(app);
    request.reporter = Reporter::new({
        let lines = lines.clone();
        move |event| match event {
            trug::Event::Warning(text) => lines.lock().unwrap().push(format!("warning: {text}")),
            trug::Event::Info(text) => lines.lock().unwrap().push(format!("info: {text}")),
            _ => {}
        }
    });
    (request, lines)
}

fn names(style: &str) -> Vec<String> {
    urls(style).into_iter().map(|(name, _)| name).collect()
}

fn sorted(mut items: Vec<String>) -> Vec<String> {
    items.sort();
    items
}

#[test]
#[ignore]
fn pulled_sets_come_through_pkg_grants_and_the_filter() {
    let _lock = APP.lock().unwrap_or_else(|e| e.into_inner());
    let (app, kit) = kit_app("icons-kit", KIT_READ, "\"chevron-*\", \"bell\", \"nope-*\"");
    let style_rs = app.join("src/style.rs");
    let (request, lines) = logged(&app);
    let mut pipeline = Pipeline::new(request);
    build(&mut pipeline);

    // The filter picks bell and the chevrons from the kit, not its x-mark; the project's
    // own icons all come along.
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert_eq!(
        names(&style),
        [
            "Bell",
            "Check",
            "ChevronDown",
            "ChevronUp",
            "FlagBlue",
            "FlagRed",
            "UnusedThing",
            "XMark"
        ]
    );
    assert!(style.contains("/// `pkg:icon-kit/svg/bell.svg`"), "{style}");
    let dist = request_dist(&app);
    for (name, url) in urls(&style) {
        let from = match name.as_str() {
            "Bell" => kit.join("svg/bell.svg"),
            "ChevronUp" => kit.join("svg/chevron-up.svg"),
            "ChevronDown" => kit.join("svg/chevron-down.svg"),
            _ => continue,
        };
        assert_eq!(
            std::fs::read(dist.join(&url)).unwrap(),
            std::fs::read(from).unwrap(),
            "{name}"
        );
    }
    // A filter pattern matching nothing is a warning, so a typo isn't silent.
    let logged = lines.lock().unwrap().clone();
    assert!(
        logged
            .iter()
            .any(|l| l.starts_with("warning: ") && l.contains("\"nope-*\" matches no icon")),
        "{logged:?}"
    );
    assert_eq!(
        sorted(dead_code(&app)),
        [
            "variant `Bell` is never constructed",
            "variant `ChevronDown` is never constructed",
            "variant `ChevronUp` is never constructed",
            "variant `UnusedThing` is never constructed",
        ]
    );

    // A fresh pipeline replays the trace, pkg: reads included.
    let mut fresh = Pipeline::new(self::request(&app));
    let replayed = build(&mut fresh);
    assert!(
        replayed.modules.iter().all(|run| run.cached),
        "{:?}",
        replayed.modules
    );

    // Editing a kit icon reruns the module: the kit's files are inputs of the step.
    let old = url_of(&style, "Bell");
    std::fs::write(kit.join("svg/bell.svg"), "<svg><!-- rung --></svg>\n").unwrap();
    let edited = build(&mut pipeline);
    assert!(edited.ran.contains(&StepId::Module(0)), "{:?}", edited.ran);
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert_ne!(url_of(&style, "Bell"), old);
    // So does adding one the filter takes.
    std::fs::write(kit.join("svg/chevron-left.svg"), "<svg/>\n").unwrap();
    build(&mut pipeline);
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert!(names(&style).contains(&"ChevronLeft".to_owned()), "{style}");

    // Turning the optional dependency off drops the set: its pkg: paths read as not found.
    let manifest = std::fs::read_to_string(app.join("Cargo.toml")).unwrap();
    std::fs::write(
        app.join("Cargo.toml"),
        manifest.replace("default = [\"kit\"]", "default = []"),
    )
    .unwrap();
    let off = build(&mut pipeline);
    assert!(off.ran.contains(&StepId::Module(0)), "{:?}", off.ran);
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert_eq!(
        names(&style),
        ["Check", "FlagBlue", "FlagRed", "UnusedThing", "XMark"]
    );
    let in_dist = files(&dist);
    assert!(
        !in_dist.iter().any(|f| f.starts_with("icons/bell-")),
        "{in_dist:?}"
    );
    assert_eq!(
        dead_code(&app),
        ["variant `UnusedThing` is never constructed"]
    );

    let _ = std::fs::remove_dir_all(&app);
    let _ = std::fs::remove_dir_all(&kit);
}

#[test]
#[ignore]
fn pulled_set_clashes_and_missing_grants_fail_naming_the_fix() {
    let _lock = APP.lock().unwrap_or_else(|e| e.into_inner());
    // The kit's x-mark against the project's.
    let (app, kit) = kit_app("icons-kit-bad", KIT_READ, "\"x-mark\"");
    let error = Pipeline::new(request(&app))
        .build()
        .unwrap_err()
        .detail()
        .to_string();
    assert!(
        error.contains(
            "icons/x-mark.svg and pkg:icon-kit/svg/x-mark.svg both give the variant Icon::XMark"
        ),
        "{error}"
    );

    // No pkg: grant: the read is refused, and the error names the grant to add.
    std::fs::write(
        app.join("Trug.toml"),
        kit_toml("\"icons/*.svg\"", "\"bell\""),
    )
    .unwrap();
    let error = Pipeline::new(request(&app))
        .build()
        .unwrap_err()
        .detail()
        .to_string();
    assert!(
        error.contains("grant it with read = [\"pkg:icon-kit/svg/*.svg\"]"),
        "{error}"
    );

    // The grant, but a grant that doesn't cover the kit's folder, is refused the same way.
    std::fs::write(
        app.join("Trug.toml"),
        kit_toml("\"icons/*.svg\", \"pkg:icon-kit/other/*.svg\"", "\"bell\""),
    )
    .unwrap();
    let error = Pipeline::new(request(&app))
        .build()
        .unwrap_err()
        .detail()
        .to_string();
    assert!(
        error.contains("grant it with read = [\"pkg:icon-kit/svg/*.svg\"]"),
        "{error}"
    );

    // The kit's metadata names a folder it lacks: an error naming the folder, not a
    // silently empty set.
    let manifest = std::fs::read_to_string(kit.join("Cargo.toml")).unwrap();
    std::fs::write(
        kit.join("Cargo.toml"),
        manifest.replace("icons = \"svg\"", "icons = \"gone\""),
    )
    .unwrap();
    std::fs::write(
        app.join("Trug.toml"),
        kit_toml("\"icons/*.svg\", \"pkg:icon-kit/gone/*.svg\"", "\"bell\""),
    )
    .unwrap();
    let error = Pipeline::new(request(&app))
        .build()
        .unwrap_err()
        .detail()
        .to_string();
    assert!(
        error.contains("set icon-kit: cannot list \"pkg:icon-kit/gone\""),
        "{error}"
    );

    let _ = std::fs::remove_dir_all(&app);
    let _ = std::fs::remove_dir_all(&kit);
}

/// The icons app's `Trug.toml` with `read` grants and `sets` as an inline table's body.
fn sets_toml(read: &str, sets: &str) -> String {
    format!(
        "[style]\nclasses = true\n\n\
         [[module]]\npackage = \"trug-icons\"\npath = {:?}\nread = [{read}]\n\n\
         [module.config]\ndynamic = [\"flag-*\"]\nsets = {{ {sets} }}\n",
        icons_module()
    )
}

#[test]
#[ignore]
fn named_sets_come_from_icon_sets_beside_the_default_one() {
    let _lock = APP.lock().unwrap_or_else(|e| e.into_inner());
    let (app, kit) = kit_app("icons-named", KIT_READ, "\"bell\"");
    let read = "\"icons/*.svg\", \"pkg:icon-kit/svg/*.svg\", \"pkg:icon-kit/brands/acme/*.svg\"";
    std::fs::write(
        app.join("Trug.toml"),
        sets_toml(
            read,
            "icon-kit = [\"bell\"], \"icon-kit:acme\" = [\"acme-*\"]",
        ),
    )
    .unwrap();
    let style_rs = app.join("src/style.rs");
    let (request, lines) = logged(&app);
    build(&mut Pipeline::new(request));

    // The default set and the named one come through side by side; the README beside the
    // logos is no icon.
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert_eq!(
        names(&style),
        [
            "AcmeLockup",
            "AcmeMark",
            "Bell",
            "Check",
            "FlagBlue",
            "FlagRed",
            "UnusedThing",
            "XMark"
        ]
    );
    assert!(
        style.contains("/// `pkg:icon-kit/brands/acme/acme-mark.svg`"),
        "{style}"
    );
    let dist = request_dist(&app);
    assert_eq!(
        std::fs::read(dist.join(url_of(&style, "AcmeMark"))).unwrap(),
        std::fs::read(kit.join("brands/acme/acme-mark.svg")).unwrap()
    );
    let log = lines.lock().unwrap().clone();
    assert!(!log.iter().any(|l| l.starts_with("warning: ")), "{log:?}");

    // With sets, no grant on the default folder is needed: the module runs and leaves it
    // out, so only the app's own uses of those icons fail to compile.
    std::fs::write(
        app.join("Trug.toml"),
        sets_toml(
            "\"pkg:icon-kit/brands/acme/*.svg\"",
            "\"icon-kit:acme\" = [\"acme-*\"]",
        ),
    )
    .unwrap();
    let error = Pipeline::new(self::request(&app))
        .build()
        .unwrap_err()
        .detail()
        .to_string();
    assert!(!error.contains("grant it"), "{error}");
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert_eq!(names(&style), ["AcmeLockup", "AcmeMark"]);

    // A filter that matches nothing in the named set warns naming it.
    std::fs::write(
        app.join("Trug.toml"),
        sets_toml(read, "\"icon-kit:acme\" = [\"nope\"]"),
    )
    .unwrap();
    let (request, lines) = logged(&app);
    build(&mut Pipeline::new(request));
    let log = lines.lock().unwrap().clone();
    assert!(
        log.iter().any(|l| l.starts_with("warning: ")
            && l.ends_with(
                "set icon-kit:acme: \"nope\" matches no icon in pkg:icon-kit/brands/acme"
            )),
        "{log:?}"
    );

    // An unknown set fails listing those the crate ships.
    std::fs::write(
        app.join("Trug.toml"),
        sets_toml(read, "\"icon-kit:globex\" = [\"*\"]"),
    )
    .unwrap();
    let error = Pipeline::new(self::request(&app))
        .build()
        .unwrap_err()
        .detail()
        .to_string();
    assert!(
        error.contains(
            "set icon-kit:globex: the crate's [package.metadata.trug.icon-sets] has no set \
             \"globex\"; it ships icon-kit, icon-kit:acme"
        ),
        "{error}"
    );

    // Without the named set's grant, the error names the set and the grant.
    std::fs::write(
        app.join("Trug.toml"),
        sets_toml(KIT_READ, "\"icon-kit:acme\" = [\"*\"]"),
    )
    .unwrap();
    let error = Pipeline::new(self::request(&app))
        .build()
        .unwrap_err()
        .detail()
        .to_string();
    assert!(
        error.contains(
            "set icon-kit:acme: cannot list \"pkg:icon-kit/brands/acme\": grant it with read = \
             [\"pkg:icon-kit/brands/acme/*.svg\"]"
        ),
        "{error}"
    );

    // A named set whose folder is missing fails naming the folder and the key.
    std::fs::remove_dir_all(kit.join("brands/acme")).unwrap();
    std::fs::write(
        app.join("Trug.toml"),
        sets_toml(read, "\"icon-kit:acme\" = [\"*\"]"),
    )
    .unwrap();
    let error = Pipeline::new(self::request(&app))
        .build()
        .unwrap_err()
        .detail()
        .to_string();
    assert!(
        error.contains(
            "set icon-kit:acme: cannot list \"pkg:icon-kit/brands/acme\": the crate's \
             [package.metadata.trug.icon-sets] acme names a folder that does not exist"
        ),
        "{error}"
    );

    let _ = std::fs::remove_dir_all(&app);
    let _ = std::fs::remove_dir_all(&kit);
}

#[test]
#[ignore]
fn a_denied_folder_warns_only_once_it_exists() {
    let _lock = APP.lock().unwrap_or_else(|e| e.into_inner());
    let (app, kit) = kit_app("icons-denied", KIT_READ, "\"bell\"");
    std::fs::write(
        app.join("Trug.toml"),
        kit_toml("\"pkg:icon-kit/svg/*.svg\"", "\"bell\""),
    )
    .unwrap();
    std::fs::remove_dir_all(app.join("icons")).unwrap();
    let (request, lines) = logged(&app);
    let mut pipeline = Pipeline::new(request);
    let denied = |lines: &Mutex<Vec<String>>| {
        lines
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains("was denied: \"icons\""))
            .count()
    };

    // The app still names icons of the folder it lacks, so cargo fails; the module has run.
    std::thread::sleep(std::time::Duration::from_millis(50));
    pipeline.build().unwrap_err();
    assert_eq!(denied(&lines), 0, "{:?}", lines.lock().unwrap());

    std::fs::create_dir(app.join("icons")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    pipeline.build().unwrap_err();
    assert_eq!(denied(&lines), 1, "{:?}", lines.lock().unwrap());

    let _ = std::fs::remove_dir_all(&app);
    let _ = std::fs::remove_dir_all(&kit);
}

fn request_dist(app: &Path) -> PathBuf {
    request(app).config.paths(app).dist
}

fn url_of(style: &str, name: &str) -> String {
    urls(style)
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, url)| url)
        .unwrap()
}

// `trug serve` watches the icon folder and the pulled set's crate through the module's read
// grants: adding or removing an SVG in either reruns the module and rewrites `style.rs`, with
// no `[watch]` entry, and its own write of `style.rs` doesn't start another rebuild.
#[test]
#[ignore]
fn serve_picks_up_added_and_removed_icons_without_watch_config() {
    let _lock = APP.lock().unwrap_or_else(|e| e.into_inner());
    let (app, kit) = kit_app("icons-serve", KIT_READ, "\"chevron-*\"");
    let style_rs = app.join("src/style.rs");
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_trug"));
    command
        .current_dir(&app)
        .env("CARGO_TARGET_DIR", work_dir().join("target"))
        .env("TRUG_CACHE_DIR", work_dir().join("cache"))
        .args(["serve", "--offline", "--port", "0"]);
    let mut serve = common::Serve::spawn(command);
    serve.wait_for("info watching");
    serve.wait_for("trug serve ·");
    let quiet = std::time::Duration::from_secs(3);
    serve.expect_none(" changed", quiet);
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert!(!names(&style).contains(&"Plus".to_owned()), "{style}");

    std::fs::write(app.join("icons/plus.svg"), "<svg><!-- plus --></svg>\n").unwrap();
    let line = serve.wait_for("reloaded");
    assert!(line.contains("plus.svg"), "{line}");
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert!(names(&style).contains(&"Plus".to_owned()), "{style}");
    let plus = url_of(&style, "Plus");
    assert!(app.join("dist").join(&plus).is_file(), "{plus}");
    serve.expect_none(" changed", quiet);

    std::fs::remove_file(app.join("icons/unused-thing.svg")).unwrap();
    let line = serve.wait_for("reloaded");
    assert!(line.contains("unused-thing.svg"), "{line}");
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert!(
        !names(&style).contains(&"UnusedThing".to_owned()),
        "{style}"
    );
    serve.expect_none(" changed", quiet);

    // The kit sits outside the app: its directory is watched because of the pkg: grant.
    std::fs::write(
        kit.join("svg/chevron-left.svg"),
        "<svg><!-- left --></svg>\n",
    )
    .unwrap();
    let line = serve.wait_for("reloaded");
    assert!(line.contains("chevron-left.svg"), "{line}");
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert!(names(&style).contains(&"ChevronLeft".to_owned()), "{style}");
    std::fs::remove_file(kit.join("svg/chevron-up.svg")).unwrap();
    serve.wait_for("reloaded");
    let style = std::fs::read_to_string(&style_rs).unwrap();
    assert!(!names(&style).contains(&"ChevronUp".to_owned()), "{style}");
    serve.expect_none(" changed", quiet);

    drop(serve);
    let _ = std::fs::remove_dir_all(&app);
    let _ = std::fs::remove_dir_all(&kit);
}
