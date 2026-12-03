//! `trug check` on a fixture app: each finding, the allow-lists and the CLI.

mod common;

use std::path::{Path, PathBuf};

use common::fixture;
use trug::build::BuildRequest;
use trug::check::check;
use trug::config::Config;
use trug::{Query, Reporter};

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

/// A copy of the check-app fixture (and dep-a beside it), with its own `Trug.toml` if given.
fn app(name: &str, toml: Option<&str>) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/trug-tests/check")
        .join(name);
    let _ = std::fs::remove_dir_all(&root);
    copy_dir(&fixture("dep-a"), &root.join("dep-a"));
    let app = root.join("app");
    copy_dir(&fixture("check-app"), &app);
    if let Some(toml) = toml {
        std::fs::write(app.join("Trug.toml"), toml).unwrap();
    }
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

fn written(word: &str) -> (String, Vec<PathBuf>) {
    (word.to_owned(), vec![PathBuf::from("src/lib.rs")])
}

#[test]
fn finds_each_finding_in_an_app() {
    let app = app("findings", None);
    let report = check(&request(&app)).unwrap();
    // dep-a's `.a-base` is dep-a's, though the app styles it too.
    assert_eq!(
        report.uses.keys().collect::<Vec<_>>(),
        ["app-button", "app-dead", "app-live", "app-tone-warm"]
    );
    assert_eq!(report.uses["app-live"], 2);
    // Written only in a test module, and as a bare word.
    assert_eq!(report.dead, ["app-button", "app-dead"]);
    assert_eq!(report.unknown, [written("app-typo")].into());
    assert_eq!(report.unprefixed, [written("button")].into());
    assert_eq!(
        report.stale_file.as_deref(),
        Some(Path::new("src/style.rs"))
    );
    // The generated file is not a source: it would write every class.
    assert!(
        !report.files.iter().any(|f| f.ends_with("style.rs")),
        "{:?}",
        report.files
    );
    assert_eq!(report.findings().len(), 5, "{:?}", report.findings());
}

#[test]
fn a_clean_app_and_stale_allowances() {
    let app = app(
        "clean",
        Some(
            "[style]\nclasses = true\nprefix = \"app-\"\ndynamic = [\"app-tone-*\", \"app-gone-*\"]\n\
             foreign = [\"app-dead\", \"app-button\"]\nunprefixed = [\"button\"]\n",
        ),
    );
    std::fs::write(
        app.join("src/lib.rs"),
        "pub mod style;\npub fn live() -> &'static str { style::LIVE }\n",
    )
    .unwrap();
    let report = check(&request(&app)).unwrap();
    assert_eq!(report.stale, [("dynamic", "app-gone-*".to_owned())]);
    assert!(report.dead.is_empty() && report.unknown.is_empty());
    assert!(report.stale_file.is_some());

    // `trug build` would write this; with it in place the stale file is gone.
    let style = &request(&app).config.style;
    let naming = trug::classes::Naming {
        prefix: style.prefix.as_deref(),
        foreign: &style.foreign,
    };
    let contents = trug::classes::render(report.uses.keys().map(String::as_str), &naming).unwrap();
    std::fs::write(app.join("src/style.rs"), contents).unwrap();
    let mut request = request(&app);
    request.config.style.dynamic.pop();
    let report = check(&request).unwrap();
    assert!(report.is_clean(), "{:?}", report.findings());
}

#[test]
fn sources_and_crates_add_to_what_is_read() {
    let app = app(
        "sources",
        Some(
            "[style]\nprefix = \"app-\"\ndynamic = [\"app-tone-*\"]\nsources = [\"extra\"]\n\
             crates = [\"dep-a\"]\n",
        ),
    );
    std::fs::create_dir_all(app.join("extra")).unwrap();
    std::fs::write(
        app.join("extra/more.rs"),
        "const A: &str = style::DEAD; const B: &str = style::BUTTON;",
    )
    .unwrap();
    let report = check(&request(&app)).unwrap();
    assert!(report.dead.is_empty(), "{:?}", report.dead);
    assert!(report.files.iter().any(|f| f.ends_with("dep-a/src/lib.rs")));
    // No classes file, so nothing stale.
    assert_eq!(report.stale_file, None);

    let mut request = request(&app);
    request.config.style.crates = vec!["no-such-crate".into()];
    let error = check(&request).unwrap_err().to_string();
    assert!(error.contains("no-such-crate"), "{error}");
}

#[test]
fn a_stylesheet_over_budget_is_a_finding() {
    let app = app("budget", None);
    let mut request = request(&app);
    request.config.style.budget = Some(1_000_000);
    let under = check(&request).unwrap();
    assert!(under.over_budget.is_empty(), "{:?}", under.over_budget);

    request.config.style.budget = Some(1);
    let over = check(&request).unwrap();
    assert_eq!(over.findings().len(), under.findings().len() + 1);
    let finding = over.findings().pop().unwrap();
    assert!(
        finding.starts_with("budget: style/app.scss: the compiled stylesheet is ")
            && finding.ends_with(" bytes, over the [style] budget of 1 bytes"),
        "{finding}"
    );
}

#[test]
fn cli_fails_on_findings_and_writes_the_inventory() {
    let app = app("cli", None);
    let inventory = app.join("inventory.tsv");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_trug"))
        .args([
            "check",
            "-v",
            "--offline",
            "--color",
            "never",
            "--inventory",
        ])
        .arg(&inventory)
        .current_dir(&app)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    for line in [
        "error: dead: .app-dead is styled and written by no source",
        "error: unknown: \"app-typo\"",
        "error: unprefixed: \"button\"",
        "error: stale: src/style.rs is out of date",
        "trug check: 5 findings in 4 classes",
        "Uses    2 .app-live",
        "Uses    0 .app-tone-warm",
    ] {
        assert!(stderr.contains(line), "{line}\n{stderr}");
    }
    assert_eq!(
        std::fs::read_to_string(&inventory).unwrap(),
        "app-button\t0\napp-dead\t0\napp-live\t2\napp-tone-warm\t0\n"
    );
}
