//! `dist/.trug/manifest.json`: what a build put in dist, for tools that build around it.

use std::path::{Path, PathBuf};

use musli::Encode;
use sha2::{Digest, Sha256};

use crate::build::{Assets, Error, Output, OutputKind};

/// The manifest's directory inside dist.
pub const DIR: &str = ".trug";

/// The manifest's path inside dist.
pub const PATH: &str = ".trug/manifest.json";

/// The manifest's format version; raised when a field changes meaning or goes away.
pub const VERSION: u32 = 1;

#[derive(Debug, Encode)]
#[musli(name_all = "snake_case")]
pub struct Manifest {
    pub version: u32,
    /// The prefix of every URL in the built page.
    pub public_url: String,
    /// The built page, relative to dist.
    pub index: String,
    /// The copy of the page from `[build] not_found`, relative to dist.
    pub not_found: Option<String>,
    /// What is between the built page's `<head>` and `</head>`, trimmed.
    pub head: String,
    /// The app's entry files, when the page is an app.
    pub app: Option<App>,
    /// Every file in dist but the manifest, in path order.
    pub files: Vec<File>,
}

#[derive(Debug, Encode)]
#[musli(name_all = "snake_case")]
pub struct App {
    /// The wasm-bindgen JavaScript, relative to dist.
    pub js: String,
    /// The wasm, relative to dist.
    pub wasm: String,
}

#[derive(Debug, Encode)]
#[musli(name_all = "snake_case")]
pub struct File {
    /// Relative to dist, with `/` separators.
    pub path: String,
    /// What wrote it: `html`, `js`, `wasm`, `style`, `icon`, `asset` (from a copied directory),
    /// `file` (a copied file or a hook's) or `module`.
    pub kind: &'static str,
    pub size: u64,
    /// The SHA-256 of its contents, in hex.
    pub sha256: String,
}

/// What the build knows when it writes the manifest.
pub(crate) struct Input<'a> {
    pub public_url: &'a str,
    pub html: &'a str,
    pub not_found: Option<&'a Path>,
    pub assets: Option<&'a Assets>,
    /// What the steps wrote.
    pub outputs: &'a [Output],
}

/// Writes the manifest into `staging`, which holds everything else the build wrote.
pub(crate) fn write(staging: &Path, input: &Input<'_>) -> Result<(), Error> {
    let dir = staging.join(DIR);
    if dir.exists() {
        return Err(Error::Html(format!(
            "dist/{DIR} is trug's, for its manifest, but a build step wrote it"
        )));
    }
    let mut files = Vec::new();
    for path in crate::stage::files_under(staging)? {
        let from = staging.join(&path);
        let bytes = std::fs::read(&from).map_err(|e| Error::Io(from, e))?;
        files.push(File {
            kind: kind_of(&path, input.outputs),
            path: slashed(&path),
            size: bytes.len() as u64,
            sha256: hex(&Sha256::digest(&bytes)),
        });
    }
    let manifest = Manifest {
        version: VERSION,
        public_url: input.public_url.to_owned(),
        index: "index.html".to_owned(),
        not_found: input.not_found.map(slashed),
        head: crate::html::head_inner(input.html)
            .unwrap_or_default()
            .to_owned(),
        app: input.assets.map(|assets| App {
            js: assets.js.clone(),
            wasm: assets.wasm.clone(),
        }),
        files,
    };
    let bytes = musli::json::to_vec(&manifest).map_err(|e| Error::Html(e.to_string()))?;
    std::fs::create_dir(&dir).map_err(|e| Error::Io(dir.clone(), e))?;
    let to = staging.join(PATH);
    std::fs::write(&to, bytes).map_err(|e| Error::Io(to, e))
}

/// The kind of the output `path` is, or is inside.
fn kind_of(path: &Path, outputs: &[Output]) -> &'static str {
    let Some(output) = outputs.iter().find(|o| path.starts_with(&o.path)) else {
        return "file";
    };
    match output.kind {
        OutputKind::Html => "html",
        OutputKind::Wasm => "wasm",
        OutputKind::Js => "js",
        OutputKind::Style => "style",
        OutputKind::Icon => "icon",
        OutputKind::Assets(_) => "asset",
        OutputKind::File => "file",
        OutputKind::Module => "module",
    }
}

fn slashed(path: &Path) -> String {
    let parts: Vec<_> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    parts.join("/")
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// A `[build] not_found` path checked: relative, inside dist, not the page itself nor the
/// manifest's directory.
pub(crate) fn not_found_path(path: &Path) -> Result<PathBuf, Error> {
    use std::path::Component;
    let bad = |why: &str| {
        Error::Html(format!(
            "`[build] not_found = {:?}` {why}",
            path.display().to_string()
        ))
    };
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => return Err(bad("must be a relative path inside dist")),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(bad("names no file"));
    }
    if clean == Path::new("index.html") {
        return Err(bad("would replace index.html"));
    }
    if clean.starts_with(DIR) {
        return Err(bad("is inside trug's .trug directory"));
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_found_paths() {
        assert_eq!(
            not_found_path(Path::new("404.html")).unwrap(),
            Path::new("404.html")
        );
        assert_eq!(
            not_found_path(Path::new("./e/404.html")).unwrap(),
            Path::new("e/404.html")
        );
        for bad in ["/404.html", "../404.html", "index.html", "./", ".trug/x"] {
            assert!(not_found_path(Path::new(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn writes_the_manifest() {
        let staging = std::env::temp_dir().join(format!("trug-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(staging.join("static/icons")).unwrap();
        let html = "<html><head>\n<title>t</title>\n</head><body></body></html>";
        std::fs::write(staging.join("index.html"), html).unwrap();
        std::fs::write(staging.join("404.html"), html).unwrap();
        std::fs::write(staging.join("app-1.js"), "js").unwrap();
        std::fs::write(staging.join("static/icons/a.svg"), "a").unwrap();
        let outputs = [
            Output {
                kind: OutputKind::Js,
                path: "app-1.js".into(),
                size: 2,
            },
            Output {
                kind: OutputKind::Assets(1),
                path: "static/icons".into(),
                size: 1,
            },
            Output {
                kind: OutputKind::Html,
                path: "index.html".into(),
                size: 0,
            },
            Output {
                kind: OutputKind::Html,
                path: "404.html".into(),
                size: 0,
            },
        ];
        let assets = Assets {
            js: "app-1.js".into(),
            wasm: "app_bg-1.wasm".into(),
        };
        write(
            &staging,
            &Input {
                public_url: "/x/",
                html,
                not_found: Some(Path::new("404.html")),
                assets: Some(&assets),
                outputs: &outputs,
            },
        )
        .unwrap();
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(staging.join(PATH)).unwrap()).unwrap();
        assert_eq!(json["version"], 1);
        assert_eq!(json["public_url"], "/x/");
        assert_eq!(json["index"], "index.html");
        assert_eq!(json["not_found"], "404.html");
        assert_eq!(json["head"], "<title>t</title>");
        assert_eq!(json["app"]["js"], "app-1.js");
        assert_eq!(json["app"]["wasm"], "app_bg-1.wasm");
        let files = json["files"].as_array().unwrap();
        let paths: Vec<_> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
        assert_eq!(
            paths,
            ["404.html", "app-1.js", "index.html", "static/icons/a.svg"]
        );
        assert_eq!(files[1]["kind"], "js");
        assert_eq!(files[1]["size"], 2);
        assert_eq!(files[1]["sha256"], hex(&Sha256::digest(b"js")));
        assert_eq!(files[3]["kind"], "asset");
        let again = Input {
            public_url: "/",
            html,
            not_found: None,
            assets: None,
            outputs: &[],
        };
        assert!(
            write(&staging, &again).is_err(),
            "a second manifest is refused"
        );
        std::fs::remove_dir_all(&staging).unwrap();
    }
}
