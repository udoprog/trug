#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]

mod common;

use common::{fixture, query};
use trug::packages::{Unresolved, normalize};

#[test]
fn opted_in_packages_only() {
    let packages = query("app")
        .packages(&terrarium::Real::new().into())
        .unwrap();
    let names: Vec<_> = packages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["custom-b", "dep-a"]);
}

#[test]
fn defaults_and_custom_dir_entry() {
    let packages = query("app")
        .packages(&terrarium::Real::new().into())
        .unwrap();
    let a = packages.iter().find(|p| p.name == "dep-a").unwrap();
    assert_eq!(a.version, "1.0.0");
    assert_eq!(a.dir, fixture("dep-a").join("style"));
    assert_eq!(a.entry, fixture("dep-a").join("style/_index.scss"));
    let b = packages.iter().find(|p| p.name == "custom-b").unwrap();
    assert_eq!(b.dir, fixture("custom_b").join("css"));
    assert_eq!(b.entry, fixture("custom_b").join("css/main.scss"));
}

#[test]
fn virtual_manifest_walks_members() {
    let packages = query("ws")
        .packages(&terrarium::Real::new().into())
        .unwrap();
    let names: Vec<_> = packages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["dep-a"]);
}

#[test]
fn two_versions_are_both_found() {
    let packages = query("dup")
        .packages(&terrarium::Real::new().into())
        .unwrap();
    let versions: Vec<_> = packages.iter().map(|p| p.version.as_str()).collect();
    assert_eq!(versions, ["1.0.0", "2.0.0"]);
    // The app depends on both directly, so `pkg:dep-a` from its files is a tie.
    let error = packages.resolve("dep-a", None).unwrap_err();
    assert!(matches!(error, Unresolved::Ambiguous { .. }), "{error}");
}

/// `cargo metadata` joins the features each member and dev-dependency of a workspace enables.
#[test]
fn features_of_the_apps_build_alone() {
    let features = |member: &str| {
        let packages = query(&format!("joined/{member}"))
            .packages(&terrarium::Real::new().into())
            .unwrap();
        let lib = packages.iter().find(|p| p.name == "lib").unwrap();
        lib.features.iter().cloned().collect::<Vec<_>>()
    };
    // Its neighbour `b` enables `table`, and its own dev-dependency `chart`.
    assert_eq!(features("a"), ["base", "default"]);
    assert_eq!(features("b"), ["base", "default", "table"]);
    // Through a dependency, under the app's own flag.
    let mut on = query("joined/a");
    on.features = vec!["chart".to_owned()];
    let packages = on.packages(&terrarium::Real::new().into()).unwrap();
    let lib = packages.iter().find(|p| p.name == "lib").unwrap();
    assert_eq!(
        lib.features.iter().collect::<Vec<_>>(),
        ["base", "chart", "default"]
    );
}

#[test]
fn names_normalise() {
    assert_eq!(normalize("custom_b"), "custom-b");
    assert_eq!(normalize("dep-a"), "dep-a");
}

#[test]
fn features_follow_the_app_flags() {
    let features = |q: trug::Query| {
        let packages = q.packages(&terrarium::Real::new().into()).unwrap();
        let a = packages.iter().find(|p| p.name == "dep-a").unwrap();
        a.features.iter().cloned().collect::<Vec<_>>()
    };
    assert_eq!(features(query("app")), ["base"]);

    let mut on = query("app");
    on.features = vec!["extra".to_owned()];
    assert_eq!(features(on), ["base", "extra"]);

    let mut all = query("app");
    all.all_features = true;
    assert_eq!(features(all), ["base", "extra"]);

    let mut none = query("ws");
    none.no_default_features = true;
    assert_eq!(features(none), ["base", "default"]);

    assert_eq!(features(query("ws")), ["base", "default", "extra"]);
}
