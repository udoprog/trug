#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use trug::module::{Grants, Level, Limits, Loaded, Runtime, Sandbox};

fn work_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/trug-tests/module")
}

#[test]
fn runs_a_module_built_with_trug_module() {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules/hello");
    let target = work_dir().join("target");
    let status = Command::new(env!("CARGO"))
        .args([
            "build",
            "--lib",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .arg("--manifest-path")
        .arg(crate_dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success());
    let wasm =
        std::fs::read(target.join("wasm32-unknown-unknown/release/hello_module.wasm")).unwrap();

    let root = work_dir().join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("name.txt"), "world\n").unwrap();
    std::fs::write(root.join("secret.txt"), "hidden").unwrap();

    let grants = Grants {
        read: vec!["name.txt".into()],
        env: vec!["HELLO_USER".into()],
    };
    let sandbox = Sandbox::new(&terrarium::Real::new().into(), &root, &grants)
        .unwrap()
        .with_env_lookup(|name| (name == "HELLO_USER").then(|| "ann".to_string()));
    let runtime = Runtime::new(None).unwrap();
    let loaded = runtime.load("hello-module", &wasm).unwrap();
    let input = br#"{"config":{"greeting":"Hello"},"package":null,"release":true}"#;
    let outcome = runtime.run(&loaded, &Arc::new(sandbox), input).unwrap();

    assert_eq!(
        String::from_utf8(outcome.files["hello.txt"].clone()).unwrap(),
        "Hello, world! ann name.txt"
    );
    assert_eq!(outcome.logs.len(), 1);
    assert_eq!(outcome.logs[0].0, Level::Warning);
    assert!(outcome.logs[0].1.contains("secret.txt"));
    assert_eq!(outcome.denied.len(), 1);
    assert_eq!(outcome.trace.len(), 4);

    let error = runtime
        .run(
            &loaded,
            &Arc::new(Sandbox::new(&terrarium::Real::new().into(), &root, &grants).unwrap()),
            b"{}",
        )
        .unwrap_err();
    let error = error.to_string();
    assert!(
        error.starts_with("module hello-module failed: bad config:") && error.contains("greeting"),
        "{error}"
    );
}

fn build_manual_module(runtime: &Runtime) -> Loaded {
    let target = work_dir().join("target");
    let status = Command::new(env!("CARGO"))
        .args(["build", "-p", "trug-manual", "--lib", "--release"])
        .args(["--target", "wasm32-unknown-unknown"])
        .arg("--manifest-path")
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success());
    let wasm =
        std::fs::read(target.join("wasm32-unknown-unknown/release/trug_manual.wasm")).unwrap();
    runtime.load("trug-manual", &wasm).unwrap()
}

/// A manual of `chapters` chapters of about 3 KiB each, linking to each other's headings.
#[allow(clippy::arithmetic_side_effects)]
fn write_manual(root: &std::path::Path, chapters: usize) -> u64 {
    let manual = root.join("manual");
    let _ = std::fs::remove_dir_all(root);
    std::fs::create_dir_all(manual.join("reference")).unwrap();
    let mut readme = String::from("# The manual\n\nIntro.\n\n## Chapters\n\n");
    for n in 1..chapters {
        readme.push_str(&format!("{n}. [Chapter {n}](chapter-{n}.md): about {n}.\n"));
    }
    readme.push_str("\n## Reference\n\n* [Reference](reference/)\n");
    std::fs::write(manual.join("README.md"), readme).unwrap();
    std::fs::write(
        manual.join("reference/README.md"),
        "# Reference\n\nSee [the source](../../src/lib.rs) and [chapter 1](../chapter-1.md#section-1).\n",
    )
    .unwrap();
    for n in 1..chapters {
        let mut page = format!("# Chapter {n}\n\n");
        for s in 1..=6 {
            page.push_str(&format!(
                "## Section {s}\n\nSome *text* with `code`, a [link](chapter-{}.md#section-{s}) \
                 and [one back](README.md).\n\n| a | b |\n|---|---|\n| {n} | {s} |\n\n\
                 ```toml\n[[module]]\npackage = \"trug-manual\"\n```\n\n{}\n\n",
                n % (chapters - 1) + 1,
                "Lorem ipsum dolor sit amet. ".repeat(10),
            ));
        }
        std::fs::write(manual.join(format!("chapter-{n}.md")), page).unwrap();
    }
    let mut bytes = 0;
    for entry in std::fs::read_dir(&manual)
        .unwrap()
        .chain(std::fs::read_dir(manual.join("reference")).unwrap())
    {
        let meta = entry.unwrap().metadata().unwrap();
        if meta.is_file() {
            bytes += meta.len();
        }
    }
    bytes
}

fn manual_sandbox(root: &std::path::Path) -> Sandbox {
    let grants = Grants {
        read: vec!["manual/**/*.md".into()],
        env: Vec::new(),
    };
    Sandbox::new(&terrarium::Real::new().into(), root, &grants).unwrap()
}

const MANUAL_INPUT: &[u8] =
    br#"{"config":{"source":"manual","blob":"https://example.com/blob/main/"},"package":null,"release":true}"#;

const MANUAL_DIST_INPUT: &[u8] =
    br#"{"config":{"source":"manual","blob":"https://example.com/blob/main/","deliver":"dist"},"package":null,"release":true}"#;

#[test]
fn runs_trug_manual() {
    let runtime = Runtime::new(None).unwrap();
    let loaded = build_manual_module(&runtime);
    let root = work_dir().join("manual");
    write_manual(&root, 20);

    let sandbox = Arc::new(manual_sandbox(&root));
    let outcome = runtime.run(&loaded, &sandbox, MANUAL_INPUT).unwrap();
    assert!(outcome.denied.is_empty(), "{:?}", outcome.denied);
    // Delivered through the include set by default, as Rust, not dist.
    assert!(!outcome.files.contains_key("manual.json"));
    let rust = std::str::from_utf8(&outcome.includes["manual.rs"]).unwrap();
    assert!(
        rust.contains("pub(super) static MANUAL: Manual = Manual {"),
        "{rust}"
    );
    assert!(rust.contains(r#"route: "reference/""#), "{rust}");
    let outcome = runtime.run(&loaded, &sandbox, MANUAL_DIST_INPUT).unwrap();
    let manual: serde_json::Value = serde_json::from_slice(&outcome.files["manual.json"]).unwrap();
    assert_eq!(manual["prefix"], "#/manual/");
    let pages = manual["pages"].as_array().unwrap();
    assert_eq!(pages.len(), 21);
    let reference = pages.iter().find(|p| p["route"] == "reference/").unwrap();
    let html = reference["html"].as_str().unwrap();
    assert!(
        html.contains(r#"href="https://example.com/blob/main/src/lib.rs""#),
        "{html}"
    );
    assert!(
        html.contains(r##"href="#/manual/chapter-1#section-1""##),
        "{html}"
    );
    assert_eq!(manual["navigation"][0]["title"], "Chapters");
    assert_eq!(manual["navigation"][1]["items"][0]["route"], "reference/");

    std::fs::write(
        root.join("manual/chapter-3.md"),
        "# Three\n\n[gone](gone.md)\n",
    )
    .unwrap();
    let error = runtime
        .run(&loaded, &Arc::new(manual_sandbox(&root)), MANUAL_INPUT)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains(
            "manual/chapter-3.md: broken link `gone.md`: there is no such page in the manual"
        ),
        "{error}"
    );

    let error = runtime
        .run(
            &loaded,
            &Arc::new(manual_sandbox(&root)),
            br#"{"config":{"deliver":"inline"},"package":null,"release":true}"#,
        )
        .unwrap_err()
        .to_string();
    assert!(
        error.contains(r#"deliver = "inline": expected "include" or "dist""#),
        "{error}"
    );

    let error = runtime
        .run(
            &loaded,
            &Arc::new(manual_sandbox(&root)),
            br#"{"config":{"sorce":"manual"},"package":null,"release":true}"#,
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("bad config: unknown key `sorce`"), "{error}");

    write_manual(&root, 20);
    let outcome = runtime
        .run(
            &loaded,
            &Arc::new(manual_sandbox(&root)),
            br#"{"config":{"deliver":"dist"},"package":{"name":"app","version":"1.0.0","repository":"https://example.com/o/r.git"},"release":true}"#,
        )
        .unwrap();
    let manual: serde_json::Value = serde_json::from_slice(&outcome.files["manual.json"]).unwrap();
    let pages = manual["pages"].as_array().unwrap();
    let reference = pages.iter().find(|p| p["route"] == "reference/").unwrap();
    let html = reference["html"].as_str().unwrap();
    assert!(
        html.contains(r#"href="https://example.com/o/r/blob/HEAD/src/lib.rs""#),
        "{html}"
    );
}

#[test]
fn trug_manual_reads_pages_with_headers() {
    let runtime = Runtime::new(None).unwrap();
    let loaded = build_manual_module(&runtime);
    let root = work_dir().join("manual-headers");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("help")).unwrap();
    std::fs::create_dir_all(root.join("icons")).unwrap();
    std::fs::write(
        root.join("help/00-intro.md"),
        "id: intro\ntitle: Welcome\nkind: tutorial\n\nPress ![Save](icon:check), then read [the mixer](mixer).\n\n```app\nfaders\n```\n",
    )
    .unwrap();
    std::fs::write(
        root.join("help/10-mixer.md"),
        "id: mixer\ntitle: The mixer\nkind: reference\n\nBack to [the start](intro).\n",
    )
    .unwrap();
    std::fs::write(root.join("icons/check.svg"), "<svg/>").unwrap();

    let sandbox = Arc::new(
        Sandbox::new(
            &terrarium::Real::new().into(),
            &root,
            &Grants {
                read: vec!["help/**".into(), "icons/**".into()],
                env: Vec::new(),
            },
        )
        .unwrap(),
    );

    const HEADER: &str = r#"{"group":"kind"}"#;
    const FENCES: &str = r#"{"app":{"html":"<aside data-demo=\"{name}\"></aside>"}}"#;
    let input = |header: &str, fences: &str| {
        format!(
            r#"{{"config":{{"source":"help","deliver":"dist","blob":"https://example.com/blob/main/","header":{header},"groups":[{{"value":"tutorial","title":"Getting started"}},{{"value":"reference","title":"Reference"}}],"fences":{fences},"schemes":{{"icon":{{"html":"<i>{{file}}</i>","file":"icons/{{name}}.svg"}}}}}},"package":null,"release":true}}"#
        )
    };

    let outcome = runtime
        .run(&loaded, &sandbox, input(HEADER, FENCES).as_bytes())
        .unwrap();
    let manual: serde_json::Value = serde_json::from_slice(&outcome.files["manual.json"]).unwrap();
    assert_eq!(manual["navigation"][0]["title"], "Getting started");
    assert_eq!(manual["navigation"][0]["items"][0]["route"], "intro");
    assert_eq!(manual["navigation"][0]["items"][0]["label"], "Welcome");
    assert_eq!(manual["navigation"][1]["items"][0]["route"], "mixer");
    let intro = &manual["pages"][0];
    assert_eq!(intro["route"], "intro");
    assert_eq!(intro["title"], "Welcome");
    let html = intro["html"].as_str().unwrap();
    assert!(html.contains("Press <i><svg/></i>, then"), "{html}");
    assert!(html.contains(r##"href="#/manual/mixer""##), "{html}");
    assert!(
        html.contains(r#"<aside data-demo="faders"></aside>"#),
        "{html}"
    );

    for (header, fences, expected) in [
        (
            r#"{"group":"kind","id":"x"}"#,
            FENCES,
            "bad config: unknown key `id` in header, expected one of `route`, `title`, `group`",
        ),
        (
            HEADER,
            r#"{"app":{"htm":"x"}}"#,
            "bad config: unknown key `htm` in fences.app, expected one of `html`, `file`",
        ),
        ("{}", FENCES, "bad config: `groups` needs `header.group`"),
    ] {
        let error = runtime
            .run(&loaded, &sandbox, input(header, fences).as_bytes())
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn trug_manual_ships_images() {
    let runtime = Runtime::new(None).unwrap();
    let loaded = build_manual_module(&runtime);
    let root = work_dir().join("manual-images");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("manual")).unwrap();
    std::fs::create_dir_all(root.join("images")).unwrap();
    std::fs::create_dir_all(root.join("secret")).unwrap();
    let gif = b"GIF89a\x20\x00\x10\x00\x00\x00\x00;".to_vec();
    std::fs::write(root.join("images/demo.gif"), &gif).unwrap();
    std::fs::write(root.join("secret/x.gif"), &gif).unwrap();
    std::fs::write(
        root.join("manual/README.md"),
        "# Manual\n\n![demo](../images/demo.gif) [file](../images/demo.gif)\n\n\
         <img src=\"../images/raw.gif\">\n",
    )
    .unwrap();

    let sandbox = |root: &std::path::Path| {
        let grants = Grants {
            read: vec!["manual/**/*.md".into(), "images/**".into()],
            env: Vec::new(),
        };
        Arc::new(Sandbox::new(&terrarium::Real::new().into(), root, &grants).unwrap())
    };

    // Images go to dist whichever way the JSON is delivered.
    let outcome = runtime.run(&loaded, &sandbox(&root), MANUAL_INPUT).unwrap();
    assert_eq!(outcome.files["images/demo.gif"], gif);
    assert_eq!(outcome.includes.keys().collect::<Vec<_>>(), ["manual.rs"]);
    let (level, warning) = &outcome.logs[0];
    assert_eq!(*level, Level::Warning);
    assert!(
        warning.starts_with("manual/README.md: `src=\"../images/raw.gif\"` in raw HTML"),
        "{warning}"
    );
    let outcome = runtime
        .run(&loaded, &sandbox(&root), MANUAL_DIST_INPUT)
        .unwrap();
    assert!(outcome.includes.is_empty());
    assert_eq!(outcome.files["images/demo.gif"], gif);
    let manual: serde_json::Value = serde_json::from_slice(&outcome.files["manual.json"]).unwrap();
    let html = manual["pages"][0]["html"].as_str().unwrap();
    assert!(
        html.contains(r#"<img src="images/demo.gif" alt="demo" width="32" height="16" />"#),
        "{html}"
    );
    assert!(
        html.contains(r#"href="https://example.com/blob/main/images/demo.gif""#),
        "{html}"
    );

    std::fs::write(
        root.join("manual/README.md"),
        "# Manual\n\n![x](../secret/x.gif) ![gone](../images/gone.png)\n",
    )
    .unwrap();
    let error = runtime
        .run(&loaded, &sandbox(&root), MANUAL_INPUT)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("manual/README.md: broken link `../secret/x.gif`"),
        "{error}"
    );
    assert!(
        error.contains(r#"add "secret/**" to the module's `read`"#),
        "{error}"
    );
    assert!(
        error.contains("manual/README.md: broken link `../images/gone.png`"),
        "{error}"
    );
}

/// Prints the fuel and read quota a 20-page manual uses; run with `--ignored --nocapture`.
#[test]
#[ignore]
fn measure_trug_manual() {
    let runtime = Runtime::new(None).unwrap();
    let loaded = build_manual_module(&runtime);
    let root = work_dir().join("measure");
    let read = write_manual(&root, 20);

    let runs = |fuel| {
        let limits = Limits {
            fuel,
            ..Limits::default()
        };
        let sandbox = Arc::new(manual_sandbox(&root).with_limits(limits));
        runtime.run(&loaded, &sandbox, MANUAL_INPUT).is_ok()
    };
    let (mut low, mut high) = (0u64, Limits::default().fuel);
    assert!(runs(high));
    while high - low > high / 1000 {
        let mid = low + (high - low) / 2;
        if runs(mid) { high = mid } else { low = mid }
    }
    let sandbox = Arc::new(manual_sandbox(&root));
    let outcome = runtime.run(&loaded, &sandbox, MANUAL_INPUT).unwrap();
    println!(
        "21 pages: {read} bytes read, {} bytes written, fuel {high} of {}",
        outcome.includes["manual.rs"].len(),
        Limits::default().fuel
    );
}
