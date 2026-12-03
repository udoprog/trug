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
    let pruner = Pruner::read(&[&module], &modules, &[APP.to_owned()], Vec::new());
    assert_eq!(
        pruner.unreached(&styled),
        set(&["lib-delta", "lib-gamma", "lib-shared"])
    );
    let allowed = vec!["lib-gam*".to_owned(), "lib-delta".to_owned()];
    let pruner = Pruner::read(&[&module], &modules, &[APP.to_owned()], allowed);
    assert_eq!(pruner.unreached(&styled), set(&["lib-shared"]));
    // Only classes in the CSS are dropped.
    assert_eq!(pruner.unreached(&set(&["lib-alpha"])), BTreeSet::new());
}

#[test]
fn a_literal_reaches_no_module_and_writes_its_class() {
    let (module, modules) = library();
    let app = "fn main() { let _ = (\"Gamma\", \"lib-delta\"); }".to_owned();
    let pruner = Pruner::read(&[&module], &modules, &[app], Vec::new());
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
    let pruner = Pruner::read(&[&module], &modules, &[app], Vec::new());
    assert!(pruner.unreached(&module.classes()).contains("lib-alpha"));
    let app = "fn f(t: &str) -> String { format!(\"lib-alpha-{t}\") }".to_owned();
    let pruner = Pruner::read(&[&module], &modules, &[app], Vec::new());
    let unreached = pruner.unreached(&module.classes());
    assert!(!unreached.contains("lib-alpha-extra"));
    assert!(unreached.contains("lib-alpha"));
}

#[test]
fn stems() {
    assert_eq!(common_stem(["sockel-a", "sockel-b-c"].into_iter()), 7);
    assert_eq!(common_stem(["sockel-a"].into_iter()), 7);
    assert_eq!(common_stem(["a", "b"].into_iter()), 0);
    assert_eq!(common_stem(["é-a", "é-b"].into_iter()), 3);
    assert_eq!(common_stem(std::iter::empty()), 0);
}
