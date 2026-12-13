use std::path::Path;

use serde_json::json;

use super::*;
use crate::config::Config;

fn modules(toml: &str) -> Vec<Module> {
    Config::parse(toml).unwrap().modules
}

fn resolved(source: SourceKind, wasm: Option<&Path>) -> Resolved {
    Resolved {
        name: "m".into(),
        version: "0.1.0".into(),
        manifest_path: "/m/Cargo.toml".into(),
        source,
        metadata: ModuleMetadata {
            abi: crate::module::ABI,
            wasm: wasm.map(Path::to_owned),
            capabilities: Vec::new(),
        },
    }
}

#[test]
fn manifest_has_one_dependency_per_package() {
    let modules = modules(
        r#"
[[module]]
package = "reg-mod"
version = "0.1"

[[module]]
package = "local"
path = "mods/local"

[[module]]
package = "reg-mod"
version = "0.1"
dir = "second"
"#,
    );
    let text = manifest(Path::new("/app"), &modules).unwrap();
    assert!(text.starts_with("# Written by trug"));
    let doc: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(doc["package"]["name"].as_str(), Some("trug-modules"));
    assert_eq!(doc["lib"]["path"].as_str(), Some("lib.rs"));
    assert!(doc["workspace"].as_table().unwrap().is_empty());
    let deps = doc["dependencies"].as_table().unwrap();
    assert_eq!(deps.len(), 2);
    assert_eq!(deps["reg-mod"]["version"].as_str(), Some("0.1"));
    let local = crate::inputs::absolute(Path::new("/app/mods/local"));
    assert_eq!(deps["local"]["path"].as_str(), local.to_str());
    let release = &doc["profile"]["release"];
    assert_eq!(release["opt-level"].as_str(), Some("s"));
    assert_eq!(release["lto"].as_bool(), Some(true));
    assert_eq!(release["codegen-units"].as_integer(), Some(1));
}

#[test]
fn manifest_rejects_conflicting_entries() {
    let root = Path::new("/app");
    for toml in [
        "[[module]]\npackage = \"a\"",
        "[[module]]\npackage = \"a\"\nversion = \"1\"\npath = \"a\"",
        "[[module]]\npackage = \"a\"\nversion = \"1\"\n[[module]]\npackage = \"a\"\nversion = \"2\"",
        "[[module]]\npackage = \"a\"\nversion = \"1\"\n[[module]]\npackage = \"a\"\npath = \"a\"",
        "[[module]]\npackage = \"a-b\"\nversion = \"1\"\n[[module]]\npackage = \"a_b\"\nversion = \"1\"",
    ] {
        assert!(
            matches!(manifest(root, &modules(toml)), Err(Error::Config(_))),
            "{toml}"
        );
    }
}

#[test]
fn reads_module_metadata() {
    let dir = Path::new("/crate");
    let metadata = json!({"trug": {"module": {"abi": "1.0", "wasm": "trug/m.wasm", "capabilities": ["read", "env"]}}});
    let m = module_metadata("m", dir, &metadata).unwrap();
    assert_eq!(m.abi, crate::module::Abi::new(1, 0));
    assert_eq!(m.wasm.as_deref(), Some(Path::new("/crate/trug/m.wasm")));
    assert_eq!(m.capabilities, ["read", "env"]);

    let error = |metadata: serde_json::Value| {
        module_metadata("m", dir, &metadata)
            .unwrap_err()
            .to_string()
    };
    assert!(error(json!({"trug": {"dir": "style"}})).contains("not a trug module"));
    assert!(error(json!({"trug": {"module": {}}})).contains("`abi`"));
    assert_eq!(
        error(json!({"trug": {"module": {"abi": "2.0"}}})),
        "m: [package.metadata.trug.module]: built for module ABI 2.0, but this trug speaks ABI 1.2; \
         the module is newer, upgrade trug"
    );
    assert!(error(json!({"trug": {"module": {"abi": "1.3"}}})).contains("newer, upgrade trug"));
    let m = module_metadata("m", dir, &json!({"trug": {"module": {"abi": "1.1"}}})).unwrap();
    assert_eq!(m.abi, crate::module::INCLUDE_ABI);
    assert!(error(json!({"trug": {"module": {"abi": "0.4"}}})).contains("older, rebuild it"));
    for bad in [json!(1), json!(2), json!("1"), json!("v1.0"), json!(1.0)] {
        assert!(
            error(json!({"trug": {"module": {"abi": bad}}})).contains("`major.minor` string"),
            "{bad}"
        );
    }
    assert!(
        error(json!({"trug": {"module": {"abi": "1.0", "wasm": "../x.wasm"}}})).contains("inside")
    );
    assert!(
        error(json!({"trug": {"module": {"abi": "1.0", "wasm": "/x.wasm"}}})).contains("inside")
    );
    assert!(
        error(json!({"trug": {"module": {"abi": "1.0", "capabilities": ["net"]}}})).contains("net")
    );
}

#[test]
fn prebuilt_or_source_precedence() {
    let wasm = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules/tiny/prebuilt.wasm");
    let prebuilt: Result<Obtain, String> = Ok(Obtain::Prebuilt(wasm.clone()));
    let build: Result<Obtain, String> = Ok(Obtain::Build);
    let w = Some(wasm.as_path());
    let cases = [
        (ModuleBuild::Auto, SourceKind::Registry, w, &prebuilt),
        (ModuleBuild::Auto, SourceKind::Git, w, &prebuilt),
        (ModuleBuild::Auto, SourceKind::Path, w, &build),
        (ModuleBuild::Auto, SourceKind::Registry, None, &build),
        (ModuleBuild::Source, SourceKind::Registry, w, &build),
        (ModuleBuild::Prebuilt, SourceKind::Path, w, &prebuilt),
    ];
    for (mode, source, wasm, want) in cases {
        let got = obtain(mode, &resolved(source, wasm)).map_err(|e| e.to_string());
        assert_eq!(&got, want, "{mode:?} {source:?} {wasm:?}");
    }
    let error = obtain(ModuleBuild::Prebuilt, &resolved(SourceKind::Registry, None)).unwrap_err();
    assert!(error.to_string().contains("no `wasm`"));
    let missing = Some(Path::new("/no/such.wasm"));
    let error = obtain(ModuleBuild::Auto, &resolved(SourceKind::Registry, missing)).unwrap_err();
    assert!(error.to_string().contains("does not exist"));
    assert_eq!(Obtain::Build.label(), "built");
    assert_eq!(Obtain::Prebuilt(wasm).label(), "prebuilt");
}

#[test]
fn style_opt_in_rule() {
    assert!(ships_styles(&json!({})));
    assert!(ships_styles(&json!({"gate": {}})));
    assert!(!ships_styles(&json!({"module": {"abi": "1.0"}})));
    // Keys a module reads, like trug-icons' `icons`, ship no styles either.
    assert!(!ships_styles(&json!({"icons": "icons"})));
    assert!(ships_styles(&json!({"icons": "icons", "dir": "style"})));
    assert!(ships_styles(
        &json!({"module": {"abi": "1.0"}, "dir": "style"})
    ));
    assert!(ships_styles(
        &json!({"module": {"abi": "1.0"}, "entry": "x.scss"})
    ));
}
