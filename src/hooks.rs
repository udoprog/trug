//! What a `[[hooks]]` entry declares it reads and writes, so it can be skipped when its inputs
//! are unchanged and its outputs are kept out of the watcher.

use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher};

use crate::config::Hook;
use crate::inputs::normalize;
use crate::stamp::Walk;

/// A hook's `inputs` and `outputs`, resolved against the project root.
#[derive(Clone, Debug)]
pub(crate) struct Declared {
    /// Each glob's literal leading directory (absolute) and the rest of it; `None` when the
    /// glob is a plain path, which matches the path and everything below it.
    patterns: Vec<(PathBuf, Option<GlobMatcher>)>,
    /// Absolute.
    outputs: Vec<PathBuf>,
}

impl Declared {
    /// `None` for a hook without `inputs`, which runs on every build. A glob that does not
    /// parse is an error naming it.
    pub fn new(hook: &Hook, root: &Path) -> Result<Option<Self>, String> {
        let Some(inputs) = &hook.inputs else {
            return Ok(None);
        };
        let mut patterns = Vec::with_capacity(inputs.len());
        for pattern in inputs {
            let (base, rest) = split(pattern);
            let base = normalize(&root.join(base));
            let matcher = match rest {
                Some(rest) => Some(
                    GlobBuilder::new(&rest)
                        .literal_separator(true)
                        .build()
                        .map_err(|e| format!("invalid input `{pattern}`: {e}"))?
                        .compile_matcher(),
                ),
                None => None,
            };
            patterns.push((base, matcher));
        }
        Ok(Some(Self {
            patterns,
            outputs: outputs(hook, root),
        }))
    }

    /// Whether the absolute `path` is one of the hook's inputs: matched by a glob and not one
    /// of its outputs.
    pub fn matches(&self, path: &Path) -> bool {
        !self.is_output(path)
            && self.patterns.iter().any(|(base, matcher)| {
                path.strip_prefix(base).is_ok_and(|rest| match matcher {
                    Some(matcher) => !rest.as_os_str().is_empty() && matcher.is_match(rest),
                    None => true,
                })
            })
    }

    fn is_output(&self, path: &Path) -> bool {
        self.outputs.iter().any(|output| path.starts_with(output))
    }

    /// Whether every output exists.
    pub fn outputs_exist(&self) -> bool {
        self.outputs.iter().all(|output| output.exists())
    }

    /// The files that match now, sorted, skipping what `walk` skips and the outputs.
    pub fn files(&self, walk: &Walk) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut pending: Vec<PathBuf> = self.bases();
        while let Some(at) = pending.pop() {
            if walk.skipped(&at) || self.is_output(&at) {
                continue;
            }
            if at.is_file() {
                if self.matches(&at) {
                    files.push(at);
                }
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&at) else {
                continue;
            };
            pending.extend(entries.flatten().map(|entry| entry.path()));
        }
        files.sort();
        files.dedup();
        files
    }

    /// The directories (or files) the globs start from, none below another.
    pub fn bases(&self) -> Vec<PathBuf> {
        let mut bases: Vec<PathBuf> = self.patterns.iter().map(|(b, _)| b.clone()).collect();
        bases.sort();
        bases.dedup();
        let all = bases.clone();
        bases.retain(|b| !all.iter().any(|other| other != b && b.starts_with(other)));
        bases
    }
}

/// The absolute `outputs` of `hook`.
pub(crate) fn outputs(hook: &Hook, root: &Path) -> Vec<PathBuf> {
    hook.outputs
        .iter()
        .map(|o| normalize(&root.join(o)))
        .collect()
}

/// Every hook's absolute outputs: what the watcher ignores.
pub fn all_outputs(hooks: &[Hook], root: &Path) -> Vec<PathBuf> {
    hooks.iter().flat_map(|hook| outputs(hook, root)).collect()
}

/// Where the declared hooks' inputs may appear: the watcher watches them.
pub fn watch_paths(hooks: &[Hook], root: &Path) -> Vec<PathBuf> {
    hooks
        .iter()
        .filter_map(|hook| Declared::new(hook, root).ok().flatten())
        .flat_map(|declared| declared.bases())
        .collect()
}

/// Splits `pattern` into its leading components without glob syntax and the rest, `None`
/// when it has none.
fn split(pattern: &str) -> (PathBuf, Option<String>) {
    let mut base = PathBuf::new();
    let mut parts = pattern.split('/').filter(|p| !p.is_empty()).peekable();
    while let Some(part) = parts.peek() {
        if part.contains(['*', '?', '[', '{']) {
            break;
        }
        base.push(part);
        parts.next();
    }
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        (base, None)
    } else {
        (base, Some(rest.join("/")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hook(inputs: &[&str], outputs: &[&str]) -> Hook {
        Hook {
            stage: crate::config::Stage::PreBuild,
            command: "true".into(),
            command_arguments: Vec::new(),
            inputs: Some(inputs.iter().map(|s| (*s).to_owned()).collect()),
            outputs: outputs.iter().map(PathBuf::from).collect(),
        }
    }

    #[test]
    fn splits_the_literal_base() {
        assert_eq!(
            split("style/**/*.scss"),
            ("style".into(), Some("**/*.scss".into()))
        );
        assert_eq!(
            split("../shared/*.scss"),
            ("../shared".into(), Some("*.scss".into()))
        );
        assert_eq!(split("tools/src"), ("tools/src".into(), None));
        assert_eq!(split("*.toml"), ("".into(), Some("*.toml".into())));
    }

    #[test]
    fn matches_globs_below_their_base_but_not_outputs() {
        let root = Path::new("/app");
        let declared = Declared::new(
            &hook(
                &["style/**/*.scss", "tools/src", "*.toml", "../shared/*.scss"],
                &["style/_generated.scss"],
            ),
            root,
        )
        .unwrap()
        .unwrap();
        let yes = [
            "/app/style/a.scss",
            "/app/style/deep/b.scss",
            "/app/tools/src/main.rs",
            "/app/Cargo.toml",
            "/shared/x.scss",
        ];
        for path in yes {
            assert!(declared.matches(Path::new(path)), "{path}");
        }
        let no = [
            "/app/style/a.css",
            "/app/style/_generated.scss",
            "/app/tools/Cargo.toml",
            "/app/sub/Cargo.toml",
            "/app/data.db",
            "/shared/deep/x.scss",
        ];
        for path in no {
            assert!(!declared.matches(Path::new(path)), "{path}");
        }
        assert_eq!(
            declared.bases(),
            [PathBuf::from("/app"), PathBuf::from("/shared")]
        );
        assert!(Declared::new(&hook(&["a/[b"], &[]), root).is_err());
        let mut undeclared = hook(&[], &[]);
        undeclared.inputs = None;
        assert!(Declared::new(&undeclared, root).unwrap().is_none());
    }

    #[test]
    fn lists_matching_files_skipping_outputs_and_build_dirs() {
        let root = std::env::temp_dir().join(format!("trug-hooks-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["style/deep", "dist", "target"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            "style/a.scss",
            "style/deep/b.scss",
            "style/_gen.scss",
            "style/c.css",
            "dist/d.scss",
            "target/e.scss",
        ] {
            std::fs::write(root.join(file), "").unwrap();
        }
        let declared = Declared::new(&hook(&["**/*.scss"], &["style/_gen.scss"]), &root)
            .unwrap()
            .unwrap();
        let walk = Walk {
            skip: vec![root.join("dist"), root.join("target")],
            staging_prefix: ".dist.trug-".into(),
            beside: None,
        };
        assert_eq!(
            declared.files(&walk),
            [root.join("style/a.scss"), root.join("style/deep/b.scss")]
        );
        assert!(declared.outputs_exist());
        std::fs::remove_file(root.join("style/_gen.scss")).unwrap();
        assert!(!declared.outputs_exist());
        let _ = std::fs::remove_dir_all(&root);
    }
}
