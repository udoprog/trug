//! Cargo's dep-info (`.d`) files: the sources and `rerun-if-changed` paths behind an artifact.

use terrarium_core::Filesystem;

use std::path::{Path, PathBuf};

/// The prerequisites of every rule in a dep-info file, in order; targets are left out.
///
/// A rule is `target: prerequisite...`. A space escaped as `\ ` is part of a path, and a `\` at
/// the end of a line continues the rule on the next.
pub fn parse(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut in_target = true;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.peek() {
                Some(' ') => {
                    word.push(' ');
                    chars.next();
                }
                Some('\n') => {
                    chars.next();
                    end_word(&mut word, in_target, &mut out);
                }
                Some('\r') => {
                    chars.next();
                    chars.next_if_eq(&'\n');
                    end_word(&mut word, in_target, &mut out);
                }
                _ => word.push('\\'),
            },
            ':' if in_target && chars.peek().is_none_or(|c| c.is_whitespace()) => {
                word.clear();
                in_target = false;
            }
            '\n' => {
                end_word(&mut word, in_target, &mut out);
                in_target = true;
            }
            c if c.is_whitespace() => end_word(&mut word, in_target, &mut out),
            c => word.push(c),
        }
    }
    end_word(&mut word, in_target, &mut out);
    out
}

fn end_word(word: &mut String, in_target: bool, out: &mut Vec<PathBuf>) {
    if word.is_empty() {
        return;
    }
    let word = std::mem::take(word);
    if !in_target {
        out.push(PathBuf::from(word));
    }
}

/// The dep-info file cargo writes beside `artifact`, its prerequisites made absolute against
/// `base` and those under any of `dropped` left out. `None` when there is none to read.
pub fn read(
    fs: &Filesystem,
    artifact: &Path,
    base: &Path,
    dropped: &[&Path],
) -> Option<Vec<PathBuf>> {
    let text = fs.read_to_string(artifact.with_extension("d")).ok()?;
    Some(
        parse(&text)
            .into_iter()
            .map(|path| base.join(path))
            .filter(|path| !dropped.iter().any(|dir| path.starts_with(dir)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rules_escapes_and_continuations() {
        let text = "/t/app.wasm: /app/src/lib.rs /my\\ app/a\\ b.rs \\\n  /app/style/ \\\r\n /x.txt\n\
                    \n/t/other.d: /dep/lib.rs\n";
        assert_eq!(
            parse(text),
            [
                "/app/src/lib.rs",
                "/my app/a b.rs",
                "/app/style/",
                "/x.txt",
                "/dep/lib.rs"
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn keeps_colons_and_backslashes_inside_paths() {
        assert_eq!(
            parse("C:\\t\\app.wasm: C:\\app\\lib.rs D:\\x"),
            ["C:\\app\\lib.rs", "D:\\x"].map(PathBuf::from)
        );
        assert_eq!(parse("app.wasm:"), Vec::<PathBuf>::new());
        assert_eq!(parse(""), Vec::<PathBuf>::new());
    }

    #[test]
    fn reads_beside_the_artifact_and_drops_paths() {
        let fs = &crate::testing::memory();
        let dir = crate::testing::temp(fs, "depinfo");
        fs.write(
            dir.join("app.d"),
            "app.wasm: src/lib.rs /target/out/gen.rs /home/.cargo/registry/x.rs\n",
        )
        .unwrap();
        let found = read(
            fs,
            &dir.join("app.wasm"),
            Path::new("/ws"),
            &[Path::new("/target"), Path::new("/home/.cargo")],
        );
        assert_eq!(found, Some(vec![PathBuf::from("/ws/src/lib.rs")]));
        assert_eq!(
            read(fs, &dir.join("none.wasm"), Path::new("/ws"), &[]),
            None
        );
    }
}
