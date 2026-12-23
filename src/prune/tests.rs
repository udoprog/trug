use std::collections::BTreeSet;

use super::*;

fn set(classes: &[&str]) -> BTreeSet<String> {
    classes.iter().map(|class| (*class).to_owned()).collect()
}

#[test]
fn drops_rules_trims_lists_and_empties_groups() {
    let css = ".a {\n  x: 1;\n}\n.b {\n  x: 2;\n}\n\
               .a,\n.b > .c,\n.b:not(.a) {\n  x: 3;\n}\n\
               @media (width < 40rem) {\n  .b {\n    x: 4;\n  }\n}\n\
               @media (hover: none) {\n  .a,\n  .b {\n    x: 5;\n  }\n}\n\
               @keyframes b {\n  from {\n    opacity: 0;\n  }\n}\n\
               :root {\n  --b: 1;\n}\n\
               button:not(.b) {\n  x: 6;\n}\n";
    let (out, rules) = prune(css, &set(&["b", "c"]));
    assert_eq!(
        out,
        ".a {\n  x: 1;\n}\n\
         .a,\n.b:not(.a) {\n  x: 3;\n}\n\
         @media (hover: none) {\n  .a {\n    x: 5;\n  }\n}\n\
         @keyframes b {\n  from {\n    opacity: 0;\n  }\n}\n\
         :root {\n  --b: 1;\n}\n\
         button:not(.b) {\n  x: 6;\n}\n"
    );
    assert_eq!(rules, 2);
}

#[test]
fn a_dropped_first_rule_leaves_no_blank_start() {
    let (out, _) = prune(".b {\n  x: 1;\n}\n.a {\n  x: 2;\n}\n", &set(&["b"]));
    assert_eq!(out, ".a {\n  x: 2;\n}\n");
}

#[test]
fn nothing_unused_changes_nothing() {
    let css = ".a { x: 1; }\n/* .b { */\n@media print { .b { x: \"}\"; } }\n";
    assert_eq!(prune(css, &BTreeSet::new()), (css.to_owned(), 0));
}

#[test]
fn an_emptied_layer_keeps_its_place() {
    let unused = set(&["b"]);
    let pruned = |css: &str| prune(css, &unused).0;
    assert_eq!(
        pruned("@layer base { .b {} }\n@layer theme { .a {} }\n@layer base { .a {} .b {} }\n"),
        "@layer base;\n@layer theme { .a {} }\n@layer base { .a {} }\n"
    );
    // It has its place already.
    assert_eq!(
        pruned("@layer base, theme;\n@layer theme { .b {} }\n.a {}"),
        "@layer base, theme;\n.a {}"
    );
    assert_eq!(
        pruned("@layer base { .a {} }\n@layer base { .b {} }"),
        "@layer base { .a {} }"
    );
    // By a layer in it, too.
    assert_eq!(
        pruned("@layer lib.base { .a {} }\n@layer lib { @layer base { .b {} } }"),
        "@layer lib.base { .a {} }"
    );
    assert_eq!(
        pruned("@layer lib { @layer base { .b {} } }"),
        "@layer lib { @layer base; }"
    );
    // One in a condition has it only while that applies.
    assert_eq!(
        pruned("@media print { @layer base { .b {} } }\n@layer base { .b {} }"),
        "@media print { @layer base; }\n@layer base;"
    );
    // An anonymous one is never named again.
    assert_eq!(pruned("@layer { .b {} }\n.a {}"), ".a {}");
}

#[test]
fn escapes_and_strings_split_no_selector() {
    let unused = set(&["b"]);
    let pruned = |css: &str| prune(css, &unused).0;
    assert_eq!(pruned(".b, .w-1\\,5 { x: 1 }"), ".w-1\\,5 { x: 1 }");
    assert_eq!(
        pruned(".b, [title=\"\\\",\"] { x: 1 }"),
        "[title=\"\\\",\"] { x: 1 }"
    );
    let css = ".a\\{ { x: 1 }\n.a\\( .c:not(.b) { x: 1 }\n.a\\\" { x: 1 }\n";
    assert_eq!(pruned(&format!("{css}.b {{ x: 1 }}")), css.trim_end());
}

#[test]
fn odd_input_does_not_panic() {
    let unused = set(&["a", "é"]);
    for css in [
        "",
        "{",
        "}",
        ".a {",
        ".a { x: \"",
        "/* .a {",
        ".a, {}",
        "@media {",
        "@media { .a {",
        ".é { x: 1; }\n.a{}",
        "é.a{}ü",
        ".a { x: '\\",
        "((.a{",
    ] {
        let _ = prune(css, &unused);
    }
    assert_eq!(prune(".é { x: 1; }\n.b {}", &unused).0, ".b {}");
}

fn module(crate_name: &str, consts: &[(&str, &str)]) -> ClassModule {
    ClassModule {
        crate_name: crate_name.into(),
        module: vec!["class".into()],
        consts: consts
            .iter()
            .map(|(name, class)| ((*name).to_owned(), (*class).to_owned()))
            .collect(),
        ..ClassModule::default()
    }
}

/// The pruner for `libraries` whose crate roots lead to `modules`, all as text.
fn read(
    libraries: &[&ClassModule],
    modules: &[String],
    app: &[String],
    allowed: Vec<String>,
) -> Pruner {
    let files: Vec<(Role, &str)> = modules
        .iter()
        .map(|text| (Role::Module, text.as_str()))
        .collect();
    read_as(libraries, &files, app, allowed)
}

fn read_as(
    libraries: &[&ClassModule],
    files: &[(Role, &str)],
    app: &[String],
    allowed: Vec<String>,
) -> Pruner {
    let source = |text: &str| Arc::new(Source::new(Path::new("lib.rs"), text));
    let files: Vec<(Role, Arc<Source>)> = files
        .iter()
        .map(|(role, text)| (*role, source(text)))
        .collect();
    let app: Vec<Arc<Source>> = app.iter().map(|text| source(text)).collect();
    Pruner::read(libraries, &files, &app, allowed)
}

/// The classes dropped from a library naming `consts`, with `files`, for `app`.
fn dropped(consts: &[(&str, &str)], files: &[(Role, &str)], app: &str) -> BTreeSet<String> {
    let module = module("lib", consts);
    let pruner = read_as(&[&module], files, &[app.to_owned()], Vec::new());
    pruner.unreached(&module.classes())
}

/// The library of sockel-build's prune test: its modules, but the root and the class module.
fn library() -> (ClassModule, Vec<String>) {
    let module = module(
        "lib",
        &[
            ("ALPHA", "lib-alpha"),
            ("ALPHA_EXTRA", "lib-alpha-extra"),
            ("BETA", "lib-beta"),
            ("DELTA", "lib-delta"),
            ("GAMMA", "lib-gamma"),
            ("LOOSE", "lib-loose"),
            ("OWN", "lib-own"),
            ("SHARED", "lib-shared"),
            ("TONE_WARM", "lib-tone-warm"),
        ],
    );
    let modules = [
        "pub fn Alpha() -> Classes {\n    classes!(class::ALPHA, \"lib-alpha-extra\")\n}\n",
        "use crate::Alpha;\n\npub struct Beta;\n\n#[cfg(feature = \"delta\")]\nfn tuned() {}\n\n\
         fn view(tone: &str) -> Html {\n    let tone = format!(\"lib-tone-{tone}\");\n    \
         html! { <div class={classes!(class::BETA, tone)}><Alpha /></div> }\n}\n",
        "pub(crate) fn delta() -> Classes {\n    classes!(class::DELTA, class::SHARED)\n}\n",
        "pub struct Gamma;\n\nfn view() -> Classes {\n    \
         classes!(class::GAMMA, class::SHARED, class::OWN, class::TONE_WARM)\n}\n",
    ]
    .map(str::to_owned)
    .to_vec();
    (module, modules)
}

const APP: &str = "fn main() {\n    let _ = (lib::Beta, lib::class::OWN);\n}\n\n\
                   #[cfg(test)]\nmod tests {\n    fn gamma() -> lib::Gamma {\n        lib::Gamma\n    }\n}\n";

#[test]
fn finds_the_classes_only_unreached_modules_write() {
    let (module, modules) = library();
    let styled = module.classes();
    // Beta, reached, has `#[cfg(feature = "delta")]`: the literal does not reach `delta`.
    // `lib-loose` is written by no module, so it is kept; `lib-tone-warm` is built by Beta's
    // `format!`, `lib-own` written by the app.
    let pruner = read(&[&module], &modules, &[APP.to_owned()], Vec::new());
    assert_eq!(
        pruner.unreached(&styled),
        set(&["lib-delta", "lib-gamma", "lib-shared"])
    );
    let allowed = vec!["lib-gam*".to_owned(), "lib-delta".to_owned()];
    let pruner = read(&[&module], &modules, &[APP.to_owned()], allowed);
    assert_eq!(pruner.unreached(&styled), set(&["lib-shared"]));
    // Only classes in the CSS are dropped.
    assert_eq!(pruner.unreached(&set(&["lib-alpha"])), BTreeSet::new());
}

#[test]
fn a_literal_reaches_no_module_and_writes_its_class() {
    let (module, modules) = library();
    let app = "fn main() { let _ = (\"Gamma\", \"lib-delta\"); }".to_owned();
    let pruner = read(&[&module], &modules, &[app], Vec::new());
    assert_eq!(
        pruner.unreached(&module.classes()),
        set(&[
            "lib-alpha",
            "lib-alpha-extra",
            "lib-beta",
            "lib-gamma",
            "lib-own",
            "lib-shared",
            "lib-tone-warm",
        ])
    );
}

#[test]
fn a_prefix_literal_keeps_only_what_it_narrows_to() {
    let (module, modules) = library();
    // `lib-` is the whole library's stem: it builds no particular class.
    let app = "fn f(t: &str) -> String { format!(\"lib-{t}\") }".to_owned();
    let pruner = read(&[&module], &modules, &[app], Vec::new());
    assert!(pruner.unreached(&module.classes()).contains("lib-alpha"));
    let app = "fn f(t: &str) -> String { format!(\"lib-alpha-{t}\") }".to_owned();
    let pruner = read(&[&module], &modules, &[app], Vec::new());
    let unreached = pruner.unreached(&module.classes());
    assert!(!unreached.contains("lib-alpha-extra"));
    assert!(unreached.contains("lib-alpha"));
}

const CARD: &[(&str, &str)] = &[("CARD", "lib-card"), ("DIALOG", "lib-dialog")];
const DIALOG: (Role, &str) = (
    Role::Module,
    "pub struct Dialog;\nfn view() { class::DIALOG; }\n",
);

#[test]
fn a_file_of_impls_is_reached_by_its_type() {
    let files = |view: &'static str| {
        [
            (
                Role::Root,
                "mod card;\nmod view;\nmod dialog;\npub use card::Card;\npub use dialog::Dialog;\n",
            ),
            (Role::Module, "pub struct Card;\n"),
            (Role::Module, view),
            DIALOG,
        ]
    };
    let view = files("use super::Card;\nimpl Card { fn view() { class::CARD; } }\n");
    assert_eq!(dropped(CARD, &view, "lib::Card"), set(&["lib-dialog"]));
    assert_eq!(dropped(CARD, &view, "lib::Dialog"), set(&["lib-card"]));
    // Not by what its bounds name.
    let view = files("impl<T: Into<Dialog>> View<T> for Card { fn view() { class::CARD; } }\n");
    assert_eq!(dropped(CARD, &view, "lib::Dialog"), set(&["lib-card"]));
}

#[test]
fn an_impl_for_a_foreign_type_is_reached_by_its_argument() {
    let files = [
        (Role::Module, "pub struct Card;\n"),
        (
            Role::Module,
            "impl From<Card> for Html { fn from() { class::CARD; } }\n",
        ),
        DIALOG,
    ];
    assert_eq!(dropped(CARD, &files, "lib::Card"), set(&["lib-dialog"]));
    assert_eq!(
        dropped(CARD, &files, "Html; lib::Dialog"),
        set(&["lib-card"])
    );
}

#[test]
fn a_file_without_an_export_is_reached() {
    let private = "fn view() { class::CARD; }\n";
    let files = [(Role::Module, private), DIALOG];
    assert_eq!(dropped(CARD, &files, ""), set(&["lib-dialog"]));
    // Not one the crate root does not lead to, such as a binary beside it.
    let files = [(Role::Loose, private), DIALOG];
    assert_eq!(dropped(CARD, &files, ""), set(&["lib-card", "lib-dialog"]));
    // Listing the modules reaches none of them.
    let files = [
        (Role::Module, "mod dialog;\npub use dialog::Dialog;\n"),
        DIALOG,
    ];
    assert_eq!(dropped(CARD, &files, ""), set(&["lib-dialog"]));
}

#[test]
fn every_form_of_pub_exports() {
    let card = "pub struct Card;\nfn view() { super::shell(); }\n";
    for helper in [
        "pub(super) fn shell() { class::CARD; }",
        "pub(in crate::ui) fn shell() { class::CARD; }",
        "pub(crate) const unsafe fn shell() { class::CARD; }",
        "#[inline]\n  pub\n  fn shell() { class::CARD; }",
    ] {
        let files = [(Role::Module, card), (Role::Module, helper), DIALOG];
        assert_eq!(
            dropped(CARD, &files, "lib::Card"),
            set(&["lib-dialog"]),
            "{helper}"
        );
    }
}

#[test]
fn a_function_component_exports_its_component() {
    for attribute in ["function_component(Card)", "yew::component( Card )"] {
        let card = format!("#[{attribute}]\npub fn card() {{ class::CARD; }}\n");
        let files = [(Role::Module, card.as_str()), DIALOG];
        assert_eq!(
            dropped(CARD, &files, "lib::Card"),
            set(&["lib-dialog"]),
            "{attribute}"
        );
        assert!(dropped(CARD, &files, "lib::Dialog").contains("lib-card"));
    }
}

#[test]
fn an_inline_module_exports_its_items() {
    let files = [
        (
            Role::Module,
            "pub mod ui {\n    pub struct Card;\n    impl Card { pub fn view() { class::CARD; } }\n}\n",
        ),
        DIALOG,
    ];
    assert_eq!(dropped(CARD, &files, "lib::Card"), set(&["lib-dialog"]));
    // A method is no item.
    assert!(dropped(CARD, &files, "x.view()").contains("lib-card"));
}

#[test]
fn a_renamed_re_export_reaches_what_it_names() {
    let files = [
        (
            Role::Root,
            "mod dialog;\npub use dialog::Dialog as Modal;\n",
        ),
        DIALOG,
    ];
    assert!(dropped(CARD, &files, "lib::Modal").is_empty());
    assert_eq!(dropped(CARD, &files, "lib::Card"), set(&["lib-dialog"]));
}

#[test]
fn the_crate_root_and_the_class_module_write_classes() {
    let other = (
        Role::Module,
        "pub struct Other;\nfn view() { class::CARD; class::DIALOG; }\n",
    );
    let root = "mod other;\npub use other::Other;\npub fn card() { class::CARD; }\n";
    assert_eq!(
        dropped(CARD, &[(Role::Root, root), other], ""),
        set(&["lib-dialog"])
    );
    let class = "pub const CARD: &str = \"lib-card\";\npub const DIALOG: &str = \"lib-dialog\";\n\
                 pub const ALL: &[&str] = &[CARD, DIALOG];\n\
                 pub fn of(card: bool) -> &'static str { if card { CARD } else { \"\" } }\n";
    let files = [(Role::ClassModule, class), other];
    assert_eq!(dropped(CARD, &files, ""), set(&["lib-dialog"]));
    // A list of classes writes them once it is named.
    assert!(dropped(CARD, &files, "lib::class::ALL").is_empty());
}

#[test]
fn finds_the_crates_between_the_app_and_a_library() {
    let two = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/two");
    let json = std::fs::read_to_string(two.join("metadata.json")).unwrap();
    let metadata: Metadata = serde_json::from_str(&json.replace("{two}", "/two")).unwrap();
    let id = |name: &str, version: &str| {
        let package = metadata
            .packages
            .iter()
            .find(|p| p.name.as_str() == name && p.version.to_string() == version);
        package.unwrap().id.repr.clone()
    };
    let app = id("app", "0.1.0");
    let dirs = |app: Option<&str>, name: &str, version: &str| {
        let library = id(name, version);
        between(&metadata, app, &[library.as_str()].into())
            .iter()
            .map(|dir| dir.strip_prefix("/two").unwrap().display().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(dirs(Some(&app), "x", "1.0.0"), ["mid-a/src"]);
    assert_eq!(dirs(None, "x", "1.0.0"), ["mid-a/src"]);
    // However deep.
    assert_eq!(dirs(Some(&app), "w", "2.0.0"), ["deep/src", "mid-b/src"]);
}

#[test]
fn a_class_with_escapes_is_written_by_its_name() {
    let consts = [("HALF", "lib-w-1/2"), ("THIRD", "lib-w-1/3")];
    let files = [(
        Role::Module,
        "pub struct W;\nfn w() { class::HALF; class::THIRD; }\n",
    )];
    let unreached = dropped(&consts, &files, "let class = \"a lib-w-1/2\";");
    assert_eq!(unreached, set(&["lib-w-1/3"]));
    let css = ".lib-w-1\\/2 { a: b }\n.lib-w-1\\/3 { a: b }";
    assert_eq!(prune(css, &unreached).0, ".lib-w-1\\/2 { a: b }");
}

#[test]
fn stems() {
    assert_eq!(common_stem(["sockel-a", "sockel-b-c"].into_iter()), 7);
    assert_eq!(common_stem(["sockel-a"].into_iter()), 7);
    assert_eq!(common_stem(["a", "b"].into_iter()), 0);
    assert_eq!(common_stem(["é-a", "é-b"].into_iter()), 3);
    assert_eq!(common_stem(std::iter::empty()), 0);
}
