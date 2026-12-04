//! The generated style module is what rustfmt (default config, edition 2024) makes of it, so
//! `cargo fmt` never changes it and `trug build --locked` stays fresh after formatting.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Write as _;
use std::process::{Command, Stdio};

use trug::classes::{self, Naming};
use trug_icons::{Options, Svg};

/// `rustfmt --edition 2024 --emit stdout` of `text`, or `None` without rustfmt on `PATH`.
fn rustfmt(text: &str) -> Option<String> {
    let mut child = match Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => panic!("rustfmt: {e}"),
    };
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "rustfmt failed on:\n{text}");
    Some(String::from_utf8(output.stdout).unwrap())
}

fn svg(stem: &str) -> Svg {
    Svg {
        set: None,
        stem: stem.to_owned(),
        path: format!("icons/{stem}.svg"),
        bytes: stem.as_bytes().to_vec(),
    }
}

/// The generated file with a class and an icon whose names are `len` characters long, beside
/// short ones, under the core's header and a module section.
fn generated(len: usize) -> String {
    let long = "a".repeat(len);
    let mut out = classes::render([long.as_str(), "short"], &Naming::default()).unwrap();
    let dynamic = ["*".to_owned()];
    let planned = trug_icons::plan(
        vec![svg(&long), svg("x-mark")],
        &Options {
            dir: "app",
            out: "icons",
            dynamic: &dynamic,
        },
    )
    .unwrap();
    classes::render_sections(&mut out, &[("trug-icons".to_owned(), &planned.section)]);
    out
}

#[test]
fn generated_style_module_is_rustfmt_stable() {
    let mut failed = Vec::new();
    for len in 1..=120 {
        let text = generated(len);
        let Some(formatted) = rustfmt(&text) else {
            println!("rustfmt is not on PATH; skipping");
            return;
        };
        if formatted != text {
            failed.push((len, text, formatted));
        }
    }
    if let Some((len, text, formatted)) = failed.first() {
        let lens: Vec<_> = failed.iter().map(|(len, ..)| *len).collect();
        panic!(
            "rustfmt changes the generated file for names of lengths {lens:?}; at {len}:\n\
             --- generated\n{text}\n--- rustfmt\n{formatted}"
        );
    }
}
