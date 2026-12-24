#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]

mod common;

use std::process::Command;

use common::fixture;

fn trug() -> Command {
    Command::new(env!("CARGO_BIN_EXE_trug"))
}

fn cargo_args(command: &mut Command) -> &mut Command {
    command
        .arg("--manifest-path")
        .arg(fixture("app").join("Cargo.toml"))
        .arg("--offline")
}

#[test]
fn css_to_stdout() {
    let output = cargo_args(trug().arg("css").arg(fixture("app").join("style/app.scss")))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let css = String::from_utf8(output.stdout).unwrap();
    assert!(
        css.contains(".a-base") && !css.contains(".a-extra"),
        "{css}"
    );
}

#[test]
fn css_to_stdout_matches_the_file() {
    let out = std::env::temp_dir().join(format!("trug-cli-same-{}/app.css", std::process::id()));
    let entry = fixture("app").join("style/app.scss");
    let output = cargo_args(trug().arg("css").arg(&entry)).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let written = cargo_args(trug().arg("css").arg(&entry).arg("-o").arg(&out))
        .output()
        .unwrap();
    assert!(written.status.success(), "{written:?}");
    let file = std::fs::read_to_string(&out).unwrap();
    assert!(file.lines().count() > 1, "{file}");
    assert_eq!(
        stdout.strip_suffix('\n').unwrap_or(&stdout),
        file.strip_suffix('\n').unwrap_or(&file)
    );
}

#[test]
fn css_to_file_with_features() {
    let out = std::env::temp_dir().join(format!("trug-cli-{}/out/app.css", std::process::id()));
    let output = cargo_args(trug().arg("css").arg(fixture("app").join("style/app.scss")))
        .args(["-F", "extra", "--style", "compressed", "-o"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let css = std::fs::read_to_string(&out).unwrap();
    assert!(css.contains(".a-extra{"), "{css}");
}

#[test]
fn failed_build_keeps_the_old_file() {
    let dir = std::env::temp_dir().join(format!("trug-cli-keep-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("bad.scss");
    std::fs::write(&entry, "@use \"pkg:nope\" as x;").unwrap();
    let out = dir.join("out.css");
    std::fs::write(&out, "old").unwrap();
    let output = cargo_args(trug().arg("css").arg(&entry))
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no package named nope"));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "old");
}

#[test]
fn packages_lists_features() {
    let output = cargo_args(trug().arg("packages")).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    let rows: Vec<Vec<&str>> = text
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    assert!(
        rows.iter()
            .any(|r| r.starts_with(&["dep-a", "1.0.0", "base"])),
        "{text}"
    );
    assert!(
        rows.iter().any(|r| r.starts_with(&["custom-b", "0.3.0"])),
        "{text}"
    );
}

#[test]
fn missing_explicit_config_fails_build() {
    let dir = std::env::temp_dir().join(format!("trug-cli-cfg-build-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let output = trug()
        .current_dir(&dir)
        .args(["build", "-c", "missing.toml"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing.toml"));
    assert!(!dir.join("index.html").exists());
}

#[test]
fn missing_explicit_config_keeps_dist_on_clean() {
    let dir = std::env::temp_dir().join(format!("trug-cli-cfg-clean-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("dist")).unwrap();
    std::fs::write(dir.join("dist/keep.txt"), "x").unwrap();
    let output = trug()
        .current_dir(&dir)
        .args(["clean", "-c", "missing.toml"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(dir.join("dist/keep.txt").exists());
}

/// A fresh directory holding `files` and a `dist` and `out` to clean.
fn project(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("trug-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for out in ["dist", "out"] {
        std::fs::create_dir_all(dir.join(out)).unwrap();
    }
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir
}

#[test]
fn clean_reads_trunk_toml_with_warnings() {
    let dir = project(
        "trunk",
        &[(
            "Trunk.toml",
            "[build]\ndist = \"out\"\npublic_url = \"/app/\"\n\n[tools]\nsass = \"1.0\"\n",
        )],
    );
    let output = trug()
        .current_dir(&dir)
        .args(["--color", "never", "clean"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("reading trunk's Trunk.toml; rename it to Trug.toml"),
        "{stderr}"
    );
    assert!(
        stderr.contains("Trunk.toml: `build.public_url` is not supported by trug"),
        "{stderr}"
    );
    assert!(stderr.contains("`tools`"), "{stderr}");
    // `[build] dist` kept its meaning.
    assert!(!dir.join("out").exists());
    assert!(dir.join("dist").exists());

    // Named with `-c`, it is read the same way.
    std::fs::create_dir_all(dir.join("out")).unwrap();
    let output = trug()
        .current_dir(&dir)
        .args(["--color", "never", "clean", "-c", "Trunk.toml"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("rename it to Trug.toml"), "{stderr}");
    assert!(!dir.join("out").exists());
}

#[test]
fn clean_prefers_trug_toml_and_warns_trunk_toml_is_ignored() {
    let dir = project(
        "both",
        &[
            ("Trug.toml", "[build]\ndist = \"out\"\n"),
            ("Trunk.toml", "[build]\ndist = \"dist\"\n"),
        ],
    );
    let output = trug()
        .current_dir(&dir)
        .args(["--color", "never", "clean"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ignoring Trunk.toml: Trug.toml is used instead"),
        "{stderr}"
    );
    assert!(!dir.join("out").exists());
    assert!(dir.join("dist").exists());
}

#[test]
fn clean_removes_kept_wasm_bindgen_output() {
    let dir = project("bindgen", &[]);
    let output = "target/trug/bindgen/00000000000000aa/00000000000000bb";
    std::fs::create_dir_all(dir.join(output)).unwrap();
    std::fs::write(dir.join("target/trug/bindgen/00000000000000aa/lock"), "").unwrap();
    std::fs::write(dir.join("target/kept"), "").unwrap();
    let output = trug()
        .current_dir(&dir)
        .args(["--color", "never", "clean"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let shown = format!("{output:?}");
    assert!(shown.contains("bindgen"), "{shown}");
    assert!(!dir.join("target/trug/bindgen").exists());
    assert!(dir.join("target/kept").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn trug_toml_still_rejects_unknown_keys() {
    let dir = project(
        "strict",
        &[("Trug.toml", "[build]\ndist = \"out\"\npublic_url = \"/\"\n")],
    );
    let output = trug().current_dir(&dir).arg("clean").output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("public_url"), "{stderr}");
    assert!(dir.join("out").exists());
}
