use super::*;
use crate::source::{CLOSE, OPEN, code, identifiers, rust_paths};

/// The words inside [`code`]'s string literals, in order.
fn literals(code: &str) -> Vec<&str> {
    code.split([OPEN, CLOSE])
        .skip(1)
        .step_by(2)
        .flat_map(|literal| literal.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_')))
        .filter(|word| !word.is_empty())
        .collect()
}

fn read(files: &[(PathBuf, String)]) -> Vec<(PathBuf, Arc<Source>)> {
    files
        .iter()
        .map(|(path, text)| (path.clone(), Arc::new(Source::new(path, text))))
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn prefixed() -> Style {
    Style {
        prefix: Some("app-".into()),
        ..Style::default()
    }
}

fn file(text: &str) -> Vec<(PathBuf, String)> {
    vec![(PathBuf::from("src/lib.rs"), text.to_owned())]
}

/// [`super::analyze`] without a library, and with a page writing nothing.
fn analyze(classes: &BTreeSet<String>, files: &[(PathBuf, String)], style: &Style) -> Report {
    let page = (Path::new("index.html"), [].as_slice());
    super::analyze(classes, &BTreeSet::new(), page, &read(files), style)
}

#[test]
fn skips_only_the_items_marked_for_tests() {
    let source = "#[cfg(test)]\nuse a::B;\nfn f() { \"kept\" }\n\
                  #[cfg(test)]\nmod tests { fn g() { \"}\" ; \"gone\" } }\n\
                  const C: &str = \"after\";\n";
    assert_eq!(literals(&code(source)), ["kept", "after"]);
}

#[test]
fn skips_what_only_tests_compile() {
    let kept = |source: &str| {
        literals(&code(&format!("{source}\nconst Z: &str = \"after\";")))
            .iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>()
    };
    for source in [
        "#[cfg(all(test, feature = \"x\"))]\nmod tests { const A: &str = \"no\"; }",
        "#[cfg(all(unix, all(test)))]\nfn f() { \"no\" }",
        "#[cfg(any(all(test, unix), all(windows, test)))]\nfn f() { \"no\" }",
        "#[ cfg ( test ) ]\n#[allow(dead_code)]\nmod tests { const A: &str = \"no\"; }",
        "#[cfg(test)]\nconst X: [&str; 1] = [\"no\"];",
        "#[cfg(test)]\nconst X: S = S { a: \"no\" };",
        "#[cfg(test)]\nfn f(x: [u8; 2]) -> [u8; 2] { \"no\" }",
        "#[cfg(test)]\nfn f<A, B>() where A: X, B: Y { \"no\" }",
        "mod a { #![cfg(test)]\nfn f() { \"no\" } fn g() { \"no\" } }",
    ] {
        assert_eq!(kept(source), ["after"], "{source}");
    }
    // A field, an argument and an arm end with their `,` or group.
    for source in [
        "struct A { #[cfg(test)] a: [B; 1], b: C } fn f() { \"yes\" }",
        "fn f(#[cfg(test)] a: B) { \"yes\" }",
        "match x { #[cfg(test)] A { b } => \"no\", B => \"yes\" }",
        "#[cfg(any(test, unix))]\nfn f() { \"yes\" }",
        "#[cfg(not(test))]\nfn f() { \"yes\" }",
        "#[cfg_attr(test, x)]\nfn f() { \"yes\" }",
    ] {
        assert_eq!(kept(source), ["yes", "after"], "{source}");
    }
    assert_eq!(
        literals(&code("#![cfg(test)]\nfn f() { \"no\" } fn g() { \"no\" }")),
        [""; 0]
    );
}

#[test]
fn reads_c_strings() {
    let source = "let a = c\"one\"; let b = cr#\"two \" three\"#; let c = cr\"four\"; f(\"five\")";
    assert_eq!(
        literals(&code(source)),
        ["one", "two", "three", "four", "five"]
    );
}

#[test]
fn strips_comments_char_literals_and_raw_strings() {
    let source = "/* a /* nested */ \"no\" */ let q = '\"'; let e = '\\''; \
                  fn f<'a>(x: &'a str) {} // \"no\"\n\
                  let r = r#\"raw \"x\" y\"#; let b = b\"bytes\"; let s = \"a\\\"b\\nc\";";
    let code = code(source);
    assert_eq!(literals(&code), ["raw", "x", "y", "bytes", "a", "b", "c"]);
    assert!(identifiers(&code).contains_key("a"), "{code:?}");
}

#[test]
fn counts_constants_and_literals() {
    let classes = set(&["app-side-bar", "app-once", "app-dead", "app-tone-warm"]);
    let files = file(
        "fn view() { html! { <nav class={style::SIDE_BAR}><b class=\"app-side-bar app-once\" /></nav> } }\n\
         // style::DEAD is only named in this comment\n\
         fn tone(t: &str) -> String { format!(\"app-tone-{t}\") }\n",
    );
    let report = analyze(&classes, &files, &prefixed());
    assert_eq!(report.uses.get("app-side-bar"), Some(&2));
    assert_eq!(report.single_use(), ["app-once"]);
    assert_eq!(report.dead, ["app-dead", "app-tone-warm"]);
    assert!(!report.is_clean());
    assert_eq!(
        report.inventory(),
        "app-dead\t0\napp-once\t1\napp-side-bar\t2\napp-tone-warm\t0\n"
    );

    let style = Style {
        dynamic: strings(&["app-tone-*"]),
        foreign: strings(&["app-dead"]),
        ..prefixed()
    };
    let report = analyze(&classes, &files, &style);
    assert!(report.is_clean(), "{:?}", report.findings());
}

#[test]
fn without_a_prefix_the_constant_is_the_whole_class() {
    let classes = set(&["main", "side-bar"]);
    let report = analyze(
        &classes,
        &file("const A: &str = style::MAIN;"),
        &Style::default(),
    );
    assert_eq!(report.dead, ["side-bar"]);
    assert!(report.without_prefix.is_empty() && report.unknown.is_empty());
}

#[test]
fn finds_unknown_prefixed_classes() {
    let classes = set(&["app-live"]);
    let files = file(
        "fn view() { html! { <b class=\"app-live app-typo\" title=\"app-title\" /> } }\n\
         fn tone(t: &str) { let class = \"app-tone-\"; }\n",
    );
    let report = analyze(&classes, &files, &prefixed());
    assert_eq!(
        report.unknown,
        BTreeMap::from([("app-typo".to_owned(), vec![PathBuf::from("src/lib.rs")])])
    );
    let line = &report.findings()[0];
    assert!(line.starts_with("unknown: \"app-typo\""), "{line}");
    // Not without a prefix.
    let report = analyze(&classes, &files, &Style::default());
    assert!(report.unknown.is_empty());
}

#[test]
fn finds_class_words_written_without_the_prefix() {
    let classes = set(&["app-live", "app-once", "app-dead", "app-button", "button"]);
    let files = vec![
        (
            PathBuf::from("src/a.rs"),
            "fn view() { html! { <b class={style::LIVE} /> } } const X: &str = style::ONCE; \
             const Y: &str = style::DEAD; const Z: &str = style::BUTTON;"
                .to_owned(),
        ),
        (
            PathBuf::from("src/renamed.rs"),
            r#"
fn link(name: &str, class: Option<&'static str>) -> Html {
    html! { <a class={classes!(class)} title={name}>{ name }</a> }
}
fn view(severity: Severity) -> Html {
    let (class, text) = match severity {
        Severity::Error => ("live", "app-live-error"),
        Severity::Warning => ("app-live", "warning"),
    };
    html! {
        <div class={classes!(class)} role="once">
            { link("once", Some("dead")) }
            <span kind="dead" class={classes!(if wide { "once" } else { "app-once" }, "button")}>{ text }</span>
        </div>
    }
}
fn matches(kind: &str) -> bool {
    kind == "dead" || matches!(kind, "live")
}
"#
            .to_owned(),
        ),
    ];
    let style = prefixed();
    let report = analyze(&classes, &files, &style);
    let renamed = vec![PathBuf::from("src/renamed.rs")];
    // `button` is a class of its own.
    assert_eq!(
        report.unprefixed,
        BTreeMap::from(["dead", "live", "once"].map(|word| (word.to_owned(), renamed.clone())))
    );
    assert!(
        report
            .findings()
            .iter()
            .any(|line| line.starts_with("unprefixed: \"dead\" is written as a class"))
    );
    let style = Style {
        unprefixed: strings(&["dead", "live", "on*"]),
        ..style
    };
    let report = analyze(&classes, &files, &style);
    assert!(report.unprefixed.is_empty(), "{:?}", report.unprefixed);
}

#[test]
fn reads_class_positions_only() {
    let source = "fn pill(class: &str, label: &str) {}\n\
                  fn f() {\n\
                  pill(\"in-call\", \"label\");\n\
                  let (class, key) = match x { A => (\"in-arm\", \"key\") };\n\
                  const TONE_CLASSES: &[(&str, &str)] = &[(\"label\", class::A)];\n\
                  html! { <b class=\"in-attr\" type=\"button\" /> };\n\
                  }\n";
    assert_eq!(words(source), ["in-call", "in-arm", "in-attr"]);
}

/// The words [`bare_words`] finds in `source`.
fn words(source: &str) -> Vec<String> {
    let code = code(source);
    let mut known = Helpers::new();
    helpers(&code, &mut known);
    bare_words(&code, &known)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[test]
fn patterns_are_no_classes() {
    for pattern in [
        "\"button\" | \"link\"",
        "Some(\"reset\")",
        "(\"a\", _) | (_, \"b\")",
        "(\"a\", Kind { x: 1 }) | (Kind { name: \"b\" }, _)",
        "Kind { name: \"a\", .. } if wide",
        "\"button\" if wide",
        "\"button\" if matches!(wide, Wide { x: true })",
        "[\"a\", ..]",
        "_ if is(\"a\")",
    ] {
        let source = format!(
            "let class = match kind {{ {pattern} => \"yes\", _ => other }};\n\
             let class = match kind {{ A if wide => \"arm\", {pattern} => style::B }};"
        );
        assert_eq!(words(&source), ["yes", "arm"], "{pattern}");
    }
    // The literal of a body before another arm is none.
    let source = "let class = match kind {\n\
                  A => if wide { \"a\" } else { \"b\" }\n\
                  B => pick(\"c\", |x| x),\n\
                  C => Some(\"d\"),\n\
                  | D | E => \"e\",\n};";
    assert_eq!(words(source), ["a", "b", "c", "d", "e"]);
}

#[test]
fn a_condition_is_no_class() {
    for condition in [
        "if matches!(kind, \"submit\")",
        "if is(kind, \"submit\") && other",
        "if let Some(x) = map.get(\"key\")",
        "if let Some(\"key\") = kind",
        "if open && let Some(x) = map.get(\"key\")",
    ] {
        let source = format!(
            "let class = {condition} {{ \"yes\" }} else {condition} {{ \"also\" }} else {{ \"no\" }};"
        );
        assert_eq!(words(&source), ["yes", "also", "no"], "{condition}");
    }
    assert_eq!(
        words("let class = match kind(\"x\") { A if wide => \"a\", _ => \"b\" };"),
        ["a", "b"]
    );
    // A class given to something named for one is still a class.
    assert_eq!(
        words("let x = if has_class(\"a\") { 1 } else { 2 };"),
        ["a"]
    );
}

#[test]
fn literals_split_at_any_space() {
    assert_eq!(
        words("let class = \"app-typo  app-button \"; let class = \"app-a \\\n    app-b\";"),
        ["app-typo", "app-button", "app-a", "app-b"]
    );
}

#[test]
fn finds_classes_without_the_prefix() {
    let classes = set(&["app-x", "auth-form", "other"]);
    let style = Style {
        foreign: strings(&["auth-*"]),
        ..prefixed()
    };
    let report = analyze(&classes, &file("\"app-x\" \"auth-form\" \"other\""), &style);
    assert_eq!(report.without_prefix, ["other"]);
    assert!(report.findings()[0].starts_with("prefix: .other does not start with"));
}

#[test]
fn flags_an_allowance_that_matches_nothing() {
    let classes = set(&["app-tone-warm", "app-button"]);
    let style = Style {
        dynamic: strings(&["app-tone-*", "app-gone"]),
        foreign: strings(&["auth-*"]),
        unprefixed: strings(&["button", "nothing"]),
        ..prefixed()
    };
    let report = analyze(&classes, &file("style::BUTTON"), &style);
    assert_eq!(
        report.stale,
        [
            ("dynamic", "app-gone".to_owned()),
            ("foreign", "auth-*".to_owned()),
            ("unprefixed", "nothing".to_owned())
        ]
    );
    assert!(report.dead.is_empty());
}

#[test]
fn classes_with_escapes_are_written_by_their_names() {
    let classes = crate::classes::css_classes(".sm\\:p-4, .w-1\\/2, .\\32 xl, .w-1\\/3 { a: b }");
    let report = analyze(
        &classes,
        &file("let class = \"sm:p-4 w-1/2\"; f(\"2xl\")"),
        &Style::default(),
    );
    assert_eq!(report.dead, ["w-1/3"]);
    assert_eq!(report.uses.get("sm:p-4"), Some(&1));
    let findings = report.findings();
    assert!(findings[0].starts_with("dead: .w-1\\/3 is"), "{findings:?}");
}

#[test]
fn a_librarys_classes_are_known() {
    let style = Style {
        dynamic: strings(&["lib-*"]),
        foreign: strings(&["other-x", "gone-*"]),
        ..prefixed()
    };
    let report = super::analyze(
        &set(&["app-x"]),
        &set(&["lib-card", "other-x", "app-card"]),
        (Path::new("index.html"), &[]),
        &read(&file("let class = \"app-x app-card app-typo\";")),
        &style,
    );
    assert_eq!(report.stale, [("foreign", "gone-*".to_owned())]);
    assert_eq!(report.unknown.keys().collect::<Vec<_>>(), ["app-typo"]);
    assert_eq!(report.uses.keys().collect::<Vec<_>>(), ["app-x"]);
}

#[test]
fn the_page_writes_its_classes() {
    let page = Path::new("index.html");
    let words = strings(&["app-body", "app-typo", "app-boot", "button", "wide"]);
    let report = super::analyze(
        &set(&["app-body", "app-button"]),
        &set(&["app-boot"]),
        (page, &words),
        &read(&file("style::BUTTON")),
        &prefixed(),
    );
    assert!(report.dead.is_empty(), "{:?}", report.dead);
    assert_eq!(
        report.unknown,
        BTreeMap::from([("app-typo".to_owned(), vec![page.to_owned()])])
    );
    // The page's `button` may be its own.
    assert!(report.unprefixed.is_empty(), "{:?}", report.unprefixed);
}

#[test]
fn odd_sources_do_not_panic() {
    let classes = set(&["app-x"]);
    for text in [
        "",
        "\"",
        "'",
        "r#\"",
        "b'",
        "fn",
        "fn (",
        "fn x(",
        "#[cfg(test)]",
        "#[cfg(test)] {",
        "#[cfg(test)",
        "#[cfg(all(test",
        "#![cfg(test)]}",
        "#[cfg(test)] é",
        "cr#\"",
        "/*",
        "x = \"a\"",
        "(\"a\"",
        "é\"app-x\"é",
        "'\\u{1F600}' \"app-x\"",
        "=\"a\"",
        "class: \"app-x\" ,",
        "\u{1}\u{2}\u{1}",
        "fn f(a: [u8; 2], -> x",
        "\"a\" if",
        "\"a\" } | é {",
        "if let = \"a\" let",
        "\"a\" }}} =>",
    ] {
        let _ = analyze(&classes, &file(text), &prefixed());
    }
}

fn joined(paths: Vec<Vec<String>>) -> Vec<String> {
    paths.into_iter().map(|path| path.join("::")).collect()
}

#[test]
fn paths_expand_use_groups_and_aliases() {
    let source = "use sockel::{class, Button as B, ui::{self, Card}};\n\
                  use other::*;\nuse ::lib::x as y;\nuse _ignored as _;\n\
                  fn f() { class::BUSY; ui::thing(); y::Z; ::abs::path; \"a::b\"; let c: u8 = 1; }\n";
    let paths = joined(rust_paths(&code(source)));
    for expected in [
        "sockel::class",
        "sockel::Button",
        "sockel::ui",
        "sockel::ui::Card",
        "lib::x",
        "sockel::class::BUSY",
        "sockel::ui::thing",
        "lib::x::Z",
        "abs::path",
        "c",
        "u8",
    ] {
        assert!(paths.iter().any(|p| p == expected), "{expected}: {paths:?}");
    }
    assert!(!paths.iter().any(|p| p == "a::b"), "{paths:?}");
    assert!(!paths.iter().any(|p| p.starts_with("other")), "{paths:?}");
}

#[test]
fn odd_paths_do_not_panic() {
    for source in [
        "use",
        "use {",
        "use a::{",
        "use a::{b,",
        "use a::{{{{",
        "::",
        ":::",
        "use a as",
        "a::",
        "use a::{b}::c;",
        "}}}",
        "use a::*::b;",
    ] {
        let _ = rust_paths(&code(source));
    }
    let deep = format!("use {};", "a::{".repeat(100));
    let _ = rust_paths(&code(&deep));
}

fn module() -> ClassModule {
    ClassModule {
        crate_name: "lib".into(),
        module: vec!["class".into()],
        consts: [
            ("BUSY", "lib-busy"),
            ("BUTTON", "lib-button"),
            ("HOOK", "lib-hook"),
        ]
        .iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect(),
        unstyled: vec!["lib-hook".into()],
        ..ClassModule::default()
    }
}

#[test]
fn omitted_classes_written_by_constant_or_literal() {
    let module = module();
    let styled = set(&["lib-button"]);
    let files = vec![
        (
            PathBuf::from("src/a.rs"),
            "use lib::class;\nfn f() -> &'static str { class::BUSY }\n".to_owned(),
        ),
        (
            PathBuf::from("src/b.rs"),
            "fn g() -> &'static str { \"x lib-busy\" }\n".to_owned(),
        ),
        (
            PathBuf::from("src/c.rs"),
            // Styled, a hook, someone else's BUSY, a comment and a test.
            "fn h() { lib::class::BUTTON; lib::class::HOOK; app::BUSY; }\n\
             // lib::class::BUSY\n#[cfg(test)]\nmod t { const X: &str = \"lib-busy\"; }\n"
                .to_owned(),
        ),
    ];
    let files = read(&files);
    let found = omitted(&[&module], &styled, &files);
    assert_eq!(
        found,
        [Omitted {
            class: "lib-busy".into(),
            constants: strings(&["lib::class::BUSY"]),
            files: vec![PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")],
            pruned: false,
        }]
    );
    let mut pruned = found.clone();
    let report = Report {
        omitted: found,
        ..Report::default()
    };
    let findings = report.findings();
    assert_eq!(findings.len(), 1);
    assert!(
        findings[0]
            .starts_with("omitted: .lib-busy (lib::class::BUSY) is written (src/a.rs, src/b.rs)"),
        "{findings:?}"
    );
    assert!(findings[0].ends_with("its feature is off or the library's Sass drops it"));
    if let Some(first) = pruned.first_mut() {
        first.pruned = true;
    }
    let report = Report {
        omitted: pruned,
        ..Report::default()
    };
    let findings = report.findings();
    assert!(
        findings[0]
            .ends_with("[style] prune drops it: no reached code writes it as the source does"),
        "{findings:?}"
    );
    // Everything styled: nothing omitted.
    assert!(omitted(&[&module], &set(&["lib-button", "lib-busy"]), &files).is_empty());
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

#[test]
fn reads_a_registry_dependency_shipping_styles() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.join("target/trug-tests/unit/registry-dependency");
    let _ = std::fs::remove_dir_all(&root);
    copy_dir(&manifest.join("tests/fixtures/dep-a"), &root.join("dep-a"));
    copy_dir(
        &manifest.join("tests/fixtures/check-app"),
        &root.join("app"),
    );
    let mut metadata = cargo_metadata::MetadataCommand::new()
        .manifest_path(root.join("app/Cargo.toml"))
        .other_options(vec!["--offline".to_owned()])
        .exec()
        .unwrap();
    // As cargo lists a crate from crates.io.
    let dep = metadata
        .packages
        .iter_mut()
        .find(|p| p.name.as_str() == "dep-a")
        .unwrap();
    dep.source = Some(cargo_metadata::Source {
        repr: "registry+https://github.com/rust-lang/crates.io-index".into(),
    });
    let packages =
        crate::packages::style_packages(&terrarium::Real::new().into(), &metadata).unwrap();
    let dirs = style_package_dirs(&metadata, &packages);
    assert!(
        dirs.iter().any(|dir| dir.ends_with("dep-a/src")),
        "{dirs:?}"
    );
}
