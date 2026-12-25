//! `trug check` on a fixture app: each finding, the allow-lists and the CLI.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]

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
fn custom_properties_used_without_a_definition_are_undefined() {
    let app = app(
        "properties",
        Some(
            "[style]\nprefix = \"app-\"\ndynamic = [\"app-tone-*\"]\n\
             foreign = [\"app-dead\", \"app-button\"]\nunprefixed = [\"button\"]\n\
             properties = [\"--popover-*\", \"--gone\"]\n",
        ),
    );
    let root = app.parent().unwrap();
    let base = root.join("dep-a/style/_base.scss");
    let mut sass = std::fs::read_to_string(&base).unwrap();
    sass.push_str(".a-base { --a-gap: 1px; top: var(--popover-max-height); }\n");
    std::fs::write(&base, sass).unwrap();
    let entry = app.join("style/app.scss");
    let mut sass = std::fs::read_to_string(&entry).unwrap();
    sass.push_str(
        ".app-live {\n  --app-own: 1;\n  margin: var(--a-gap) var(--app-own) var(--fallback, 0);\n  \
         // var(--commented)\n  padding: var(--a-gapp);\n  width: var(--inline);\n}\n",
    );
    std::fs::write(&entry, sass).unwrap();
    let lib = app.join("src/lib.rs");
    let mut rust = std::fs::read_to_string(&lib).unwrap();
    rust.push_str("pub const INLINE: &str = \"--inline: 2px\";\n// --a-gapp\n");
    std::fs::write(&lib, rust).unwrap();

    let report = check(&request(&app)).unwrap();
    let undefined: Vec<_> = report
        .undefined
        .iter()
        .map(|u| (u.name.as_str(), u.at.clone()))
        .collect();
    let sass = std::path::Path::new("style").join("app.scss");
    let at = format!("{}:13", sass.display());
    assert_eq!(undefined, [("--a-gapp", vec![at.clone()])]);
    assert_eq!(report.stale, [("properties", "--gone".to_owned())]);
    let findings = report.findings();
    assert!(
        findings
            .iter()
            .any(|f| f.starts_with("undefined: var(--a-gapp)") && f.contains(&at)),
        "{findings:?}"
    );
}

#[test]
fn a_dependency_shipping_styles_defines_properties_in_its_rust() {
    // dep-a is not in `[style] crates`: its Rust is read for the properties it sets inline,
    // not for classes.
    let app = app(
        "dependency-properties",
        Some(
            "[style]\nprefix = \"app-\"\ndynamic = [\"app-tone-*\"]\n\
             foreign = [\"app-dead\", \"app-button\"]\nunprefixed = [\"button\"]\n",
        ),
    );
    let root = app.parent().unwrap();
    let base = root.join("dep-a/style/_base.scss");
    let mut sass = std::fs::read_to_string(&base).unwrap();
    sass.push_str(".a-base { width: var(--a-chars); height: var(--a-unset); }\n");
    std::fs::write(&base, sass).unwrap();
    let lib = root.join("dep-a/src/lib.rs");
    let mut rust = std::fs::read_to_string(&lib).unwrap();
    rust.push_str("pub fn chars(n: u8) -> String { format!(\"--a-chars: {n}\") }\n");
    std::fs::write(&lib, rust).unwrap();

    let report = check(&request(&app)).unwrap();
    let undefined: Vec<_> = report.undefined.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(undefined, ["--a-unset"]);
    assert!(
        !report.files.iter().any(|f| f.ends_with("dep-a/src/lib.rs")),
        "{:?}",
        report.files
    );
}

#[test]
fn a_style_directory_beside_the_crate_is_the_crates() {
    let app = app("dir-beside", None);
    let root = app.parent().unwrap();
    copy_dir(&root.join("dep-a/style"), &root.join("shared/style"));
    std::fs::remove_dir_all(root.join("dep-a/style")).unwrap();
    let manifest = root.join("dep-a/Cargo.toml");
    let toml = std::fs::read_to_string(&manifest).unwrap();
    let toml = toml.replace(
        "[package.metadata.trug]\n",
        "[package.metadata.trug]\ndir = \"../shared/style\"\n",
    );
    std::fs::write(&manifest, toml).unwrap();
    let report = check(&request(&app)).unwrap();
    // As in `finds_each_finding_in_an_app`.
    assert!(!report.uses.contains_key("a-base"), "{:?}", report.uses);
    assert_eq!(report.findings().len(), 5, "{:?}", report.findings());
}

#[test]
fn a_file_of_tests_writes_no_class() {
    let app = app("test-file", None);
    let lib = app.join("src/lib.rs");
    let rust = std::fs::read_to_string(&lib).unwrap();
    let (rust, _) = rust.split_once("#[cfg(test)]").unwrap();
    std::fs::write(&lib, format!("{rust}#[cfg(test)]\nmod tests;\n")).unwrap();
    std::fs::write(
        app.join("src/tests.rs"),
        "const CLASS: &str = \"app-dead\";\nconst OTHER_CLASS: &str = \"app-made-up\";\n",
    )
    .unwrap();
    let report = check(&request(&app)).unwrap();
    assert_eq!(report.dead, ["app-button", "app-dead"]);
    assert_eq!(report.unknown, [written("app-typo")].into());
    assert_eq!(report.files, [PathBuf::from("src/lib.rs")]);
}

#[test]
fn a_library_class_kept_by_dynamic_is_no_stale_pattern() {
    let (_, app) = with_lib("prune-dynamic", "prune-app");
    let toml = "[style]\nprune = true\ndynamic = [\"lc-fancy\"]\n";
    std::fs::write(app.join("Trug.toml"), toml).unwrap();
    let mut request = request_at(&app);
    request.config = Config::load(&terrarium::Real::new().into(), &app.join("Trug.toml")).unwrap();
    let report = check(&request).unwrap();
    assert!(report.pruned.is_empty(), "{:?}", report.pruned);
    assert!(report.is_clean(), "{:?}", report.findings());
}

#[test]
fn a_dependency_may_share_the_apps_prefix() {
    let app = app("shared-prefix", None);
    let base = app.parent().unwrap().join("dep-a/style/_base.scss");
    let mut sass = std::fs::read_to_string(&base).unwrap();
    sass.push_str(".app-card { color: red; }\n");
    std::fs::write(&base, sass).unwrap();
    let lib = app.join("src/lib.rs");
    let mut rust = std::fs::read_to_string(&lib).unwrap();
    rust.push_str("pub fn card() { let class = \"app-card\"; }\n");
    std::fs::write(&lib, rust).unwrap();
    let report = check(&request(&app)).unwrap();
    assert_eq!(report.unknown, [written("app-typo")].into());
}

/// Puts `head` and a `<body>` with `class` into the page of `app`.
fn write_page(app: &Path, head: &str, class: &str) {
    let page = app.join("index.html");
    let html = std::fs::read_to_string(&page).unwrap();
    let html = html
        .replace("</head>", &format!("{head}</head>"))
        .replace("<body>", &format!("<body class=\"{class}\">"));
    std::fs::write(&page, html).unwrap();
}

#[test]
fn the_page_writes_classes_and_properties() {
    let app = app("page", None);
    let entry = app.join("style/app.scss");
    let mut sass = std::fs::read_to_string(&entry).unwrap();
    sass.push_str(".app-live { color: var(--brand); top: var(--gone); }\n");
    std::fs::write(&entry, sass).unwrap();
    write_page(
        &app,
        "<style>:root { --brand: red } .app-boot { top: 0 }</style>",
        "app-dead app-boot app-made-up",
    );
    let report = check(&request(&app)).unwrap();
    assert_eq!(report.dead, ["app-button"]);
    assert_eq!(report.uses["app-dead"], 1);
    let page = vec![PathBuf::from("index.html")];
    assert_eq!(
        report.unknown,
        [written("app-typo"), ("app-made-up".to_owned(), page)].into()
    );
    let undefined: Vec<_> = report.undefined.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(undefined, ["--gone"]);
}

#[test]
fn the_page_writes_library_classes() {
    let (_, app) = with_lib("page-prune", "prune-app");
    write_page(&app, "", "lc-fancy lc-extra");
    let mut request = request_at(&app);
    request.config = Config::load(&terrarium::Real::new().into(), &app.join("Trug.toml")).unwrap();
    let report = check(&request).unwrap();
    assert!(report.pruned.is_empty(), "{:?}", report.pruned);
    let omitted: Vec<_> = report
        .omitted
        .iter()
        .map(|omitted| (omitted.class.as_str(), omitted.files.clone()))
        .collect();
    assert_eq!(omitted, [("lc-extra", vec![PathBuf::from("index.html")])]);
}

#[test]
fn prune_reads_no_file_of_tests() {
    let (lib, app) = with_lib("prune-test-file", "prune-app");
    let root = lib.join("src/lib.rs");
    let mut rust = std::fs::read_to_string(&root).unwrap();
    rust.push_str("#[cfg(test)]\nmod tests;\n");
    std::fs::write(&root, rust).unwrap();
    std::fs::write(
        lib.join("src/tests.rs"),
        "fn all() { let _ = (crate::Button, crate::Fancy); }\n",
    )
    .unwrap();
    let mut request = request_at(&app);
    request.config = Config::load(&terrarium::Real::new().into(), &app.join("Trug.toml")).unwrap();
    let report = check(&request).unwrap();
    assert_eq!(report.pruned, ["lc-fancy"]);
}

#[test]
fn a_class_nested_in_a_dependencys_sass_is_its_own() {
    let app = app("nested", None);
    let base = app.parent().unwrap().join("dep-a/style/_base.scss");
    let mut sass = std::fs::read_to_string(&base).unwrap();
    sass.push_str(".a-card { &-header { color: red; } }\n");
    std::fs::write(&base, sass).unwrap();
    let report = check(&request(&app)).unwrap();
    assert!(
        report.without_prefix.is_empty(),
        "{:?}",
        report.without_prefix
    );
    assert!(!report.uses.contains_key("a-card-header"));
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
        "dead: .app-dead is styled and written by no source",
        "unknown: \"app-typo\"",
        "unprefixed: \"button\"",
        "stale: src/style.rs is out of date",
        "5 errors",
    ] {
        assert!(stderr.contains(line), "{line}\n{stderr}");
    }
    // `-v` adds a table of the classes and their uses to stdout.
    let stdout = String::from_utf8(output.stdout).unwrap();
    let rows: Vec<Vec<&str>> = stdout
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    for row in [[".app-live", "2"], [".app-tone-warm", "0"]] {
        assert!(
            rows.iter().any(|r| r.starts_with(&row)),
            "{row:?}\n{stdout}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(&inventory).unwrap(),
        "app-button\t0\napp-dead\t0\napp-live\t2\napp-tone-warm\t0\n"
    );
}

/// A copy of fixture `name` (with lib-classes beside it), at `target/trug-tests/check/<test>`.
fn with_lib(test: &str, name: &str) -> (PathBuf, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/trug-tests/check")
        .join(test);
    let _ = std::fs::remove_dir_all(&root);
    let lib = root.join("lib-classes");
    copy_dir(&fixture("lib-classes"), &lib);
    let app = root.join(name);
    if name != "lib-classes" {
        copy_dir(&fixture(name), &app);
    }
    (lib, app)
}

fn library_request(lib: &Path) -> BuildRequest {
    BuildRequest {
        fs: terrarium::Real::new().into(),
        config: Config::default(),
        ..request_at(lib)
    }
}

fn request_at(root: &Path) -> BuildRequest {
    BuildRequest {
        fs: terrarium::Real::new().into(),
        config: Config::default(),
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
        reporter: Reporter::default(),
    }
}

#[test]
fn a_library_checks_its_class_module_with_every_feature() {
    let (lib, _) = with_lib("library", "lib-classes");
    let report = check(&library_request(&lib)).unwrap();
    let library = report.library.as_ref().unwrap();
    // `extra` is off by default, and on for the check.
    assert_eq!(
        library.styled.iter().collect::<Vec<_>>(),
        ["lc-built", "lc-button", "lc-extra", "lc-fancy"]
    );
    assert_eq!(library.module, "src/class.rs");
    assert_eq!(library.constants, 5);
    assert!(report.is_clean(), "{:?}", report.findings());

    std::fs::write(
        lib.join("src/class.rs"),
        "pub const BUTTON: &str = \"lc-button\";\npub const AGAIN: &str = \"lc-button\";\n\
         pub const EXTRA: &str = \"lc-extra\";\npub const GONE: &str = \"lc-gone\";\n",
    )
    .unwrap();
    let report = check(&library_request(&lib)).unwrap();
    let library = report.library.as_ref().unwrap();
    assert_eq!(library.unnamed, ["lc-built", "lc-fancy"]);
    assert_eq!(
        library.unstyled,
        [("GONE".to_owned(), "lc-gone".to_owned())]
    );
    assert_eq!(
        library.shared,
        [(
            "lc-button".to_owned(),
            vec!["BUTTON".to_owned(), "AGAIN".to_owned()]
        )]
    );
    assert_eq!(library.stale, ["lc-hook"]);
    assert_eq!(report.findings().len(), 5, "{:?}", report.findings());
}

#[test]
fn a_crate_without_a_page_or_class_module_says_so() {
    let (_, app) = with_lib("no-module", "omit-app");
    std::fs::remove_file(app.join("index.html")).unwrap();
    let error = check(&request_at(&app)).unwrap_err().to_string();
    assert!(
        error.contains("declares no [package.metadata.trug] classes"),
        "{error}"
    );
}

#[test]
fn an_app_writing_a_class_its_build_leaves_out_is_omitted() {
    let (_, app) = with_lib("omitted", "omit-app");
    let report = check(&request_at(&app)).unwrap();
    // `.lc-built`, built by interpolation, is the library's by its class module.
    assert_eq!(report.uses.keys().collect::<Vec<_>>(), ["app-main"]);
    assert_eq!(report.omitted.len(), 1, "{:?}", report.omitted);
    let omitted = &report.omitted[0];
    assert_eq!(omitted.class, "lc-extra");
    assert_eq!(omitted.constants, ["lib_classes::class::EXTRA"]);
    assert_eq!(omitted.files, [PathBuf::from("src/lib.rs")]);
    assert_eq!(report.findings().len(), 1, "{:?}", report.findings());

    // With the feature on, it is styled.
    let mut request = request_at(&app);
    request.query.features = vec!["lib-classes/extra".into()];
    let report = check(&request).unwrap();
    assert!(report.is_clean(), "{:?}", report.findings());
}

#[test]
fn cli_checks_a_library() {
    let (lib, _) = with_lib("library-cli", "lib-classes");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_trug"))
        .args(["check", "--offline", "--color", "never"])
        .current_dir(&lib)
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("5 constants in src/class.rs against 4 classes of lib-classes"),
        "{stderr}"
    );
}

#[test]
fn prune_checks_the_pruned_css() {
    let (_, app) = with_lib("prune", "prune-app");
    let loaded = |app: &Path| BuildRequest {
        fs: terrarium::Real::new().into(),
        config: Config::load(&terrarium::Real::new().into(), &app.join("Trug.toml")).unwrap(),
        ..request_at(app)
    };
    let report = check(&request_at(&app)).unwrap();
    assert!(report.pruned.is_empty());
    let report = check(&loaded(&app)).unwrap();
    assert!(report.is_clean(), "{:?}", report.findings());
    assert_eq!(report.pruned, ["lc-fancy"]);

    // A source writing the class keeps it.
    std::fs::write(
        app.join("src/other.rs"),
        "pub fn fancy() -> &'static str { lib_classes::class::FANCY }\n",
    )
    .unwrap();
    let report = check(&loaded(&app)).unwrap();
    assert!(report.pruned.is_empty(), "{:?}", report.pruned);
    assert!(report.is_clean(), "{:?}", report.findings());
}

#[test]
fn prune_keeps_a_class_the_apps_sass_nests() {
    let (_, app) = with_lib("prune-nested", "prune-app");
    std::fs::write(
        app.join("style/app.scss"),
        "@use \"pkg:lib-classes\" as lc;\n\n.app-main { color: black; }\n\
         .lc { &-fancy { color: red; } }\n",
    )
    .unwrap();
    let mut request = request_at(&app);
    request.config = Config::load(&terrarium::Real::new().into(), &app.join("Trug.toml")).unwrap();
    let report = check(&request).unwrap();
    // Nothing the app reaches writes `.lc-built` either, and its Sass no longer spells it out.
    assert_eq!(report.pruned, ["lc-built"]);
}

#[test]
fn prune_reads_the_crates_between_the_app_and_a_library() {
    let (lib, app) = with_lib("prune-between", "prune-app");
    let wrap = lib.parent().unwrap().join("wrap");
    std::fs::create_dir_all(wrap.join("src")).unwrap();
    std::fs::write(
        wrap.join("Cargo.toml"),
        "[package]\nname = \"wrap\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
         [dependencies]\nlib-classes = { path = \"../lib-classes\" }\n",
    )
    .unwrap();
    std::fs::write(
        wrap.join("src/lib.rs"),
        "pub fn wrapped() -> lib_classes::Fancy { lib_classes::Fancy }\n",
    )
    .unwrap();
    let manifest = app.join("Cargo.toml");
    let mut toml = std::fs::read_to_string(&manifest).unwrap();
    toml.push_str("wrap = { path = \"../wrap\" }\n");
    std::fs::write(&manifest, toml).unwrap();

    let mut request = request_at(&app);
    request.config = Config::load(&terrarium::Real::new().into(), &app.join("Trug.toml")).unwrap();
    let report = check(&request).unwrap();
    assert!(report.pruned.is_empty(), "{:?}", report.pruned);
}

#[test]
fn build_prunes_unreached_library_rules_only() {
    let (_, app) = with_lib("prune-build", "prune-app");
    // A page without a Rust app, styled with the app's packages: no cargo build or wasm.
    std::fs::create_dir_all(app.join("site")).unwrap();
    std::fs::write(
        app.join("site/index.html"),
        "<html><head><link data-trug rel=\"scss\" href=\"../style/app.scss\"></head></html>",
    )
    .unwrap();
    let toml = |prune: bool| {
        format!(
            "[build]\ntarget = \"site/index.html\"\n[style]\nprune = {prune}\nsources = [\"src\"]\n"
        )
    };
    let build = |prune: bool| {
        std::fs::write(app.join("Trug.toml"), toml(prune)).unwrap();
        let config = Config::load(&terrarium::Real::new().into(), &app.join("Trug.toml")).unwrap();
        let mut request = request_at(&app);
        request.config = config;
        request.query.manifest_path = Some(app.join("Cargo.toml"));
        // No source map in either: the sizes compare.
        request.release = true;
        let report = trug::build::build(&request).unwrap();
        let css = std::fs::read_dir(&report.dist)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "css"))
            .unwrap();
        (report, std::fs::read_to_string(css).unwrap())
    };

    let (plain, full) = build(false);
    assert!(full.contains(".lc-fancy {"), "{full}");
    assert_eq!(plain.stylesheets[0].pruned, None);

    let (report, css) = build(true);
    let stylesheet = &report.stylesheets[0];
    let pruned = stylesheet.pruned.as_ref().unwrap();
    assert_eq!(pruned.classes, ["lc-fancy"]);
    assert_eq!(pruned.rules, 1);
    assert_eq!(pruned.bytes, (full.len() - css.len()) as u64, "{css}");
    assert_eq!(stylesheet.size, css.len() as u64);
    assert!(!css.contains("lc-fancy"), "{css}");
    assert!(css.contains(".lc-button {"), "{css}");
    assert!(css.contains("@media print {\n  .lc-button {"), "{css}");
    // Fancy writes `.lc-built` too, and the app's own Sass styles it: kept.
    assert!(css.contains(".lc-built {"), "{css}");
    assert!(css.contains(".lc-built:hover {"), "{css}");
    assert!(css.contains(".app-main {"), "{css}");

    // The budget measures the pruned stylesheet.
    std::fs::write(
        app.join("Trug.toml"),
        format!("{}budget = {}\n", toml(true), css.len()),
    )
    .unwrap();
    let config = Config::load(&terrarium::Real::new().into(), &app.join("Trug.toml")).unwrap();
    let mut request = request_at(&app);
    request.config = config;
    request.query.manifest_path = Some(app.join("Cargo.toml"));
    assert!(trug::build::build(&request).is_ok());
}
