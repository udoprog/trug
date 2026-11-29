use musli::Decode;
use trug_module::{Context, Input, Kind};

use crate::render::{self, Options};

#[derive(Decode)]
struct Config {
    #[musli(default)]
    source: Option<String>,
    #[musli(default)]
    route: Option<String>,
    #[musli(default)]
    blob: Option<String>,
    #[musli(default)]
    out: Option<String>,
    #[musli(default)]
    more: Option<String>,
    #[musli(default)]
    deliver: Option<String>,
}

/// Where the manual goes.
enum Deliver {
    /// The include set, as Rust for the app to compile in.
    Include,
    /// `dist`, for the app to fetch.
    Dist,
}

/// Directories nested deeper than this are taken for a symlink loop.
const DEPTH: usize = 32;

fn run(input: Input, ctx: &mut Context) -> Result<(), String> {
    let config: Config = input.config()?;
    let deliver = match config.deliver.as_deref() {
        None | Some("include") => Deliver::Include,
        Some("dist") => Deliver::Dist,
        Some(other) => {
            return Err(format!(
                "deliver = {other:?}: expected \"include\" or \"dist\""
            ));
        }
    };
    let source = match config
        .source
        .as_deref()
        .unwrap_or("manual")
        .trim_matches('/')
    {
        "." => "",
        source => source,
    };

    let mut files = Vec::new();
    collect(ctx, source, "", DEPTH, &mut files)?;

    let options = Options {
        prefix: config.route.as_deref().unwrap_or("#/manual/"),
        source,
        blob: config.blob.as_deref(),
        more: config.more.as_deref().unwrap_or("More pages"),
    };

    let render::Rendered { manual, files } = render::manual(&files, &options, &mut |path| {
        ctx.read(path).map_err(String::from)
    })?;

    for (path, data) in &files {
        ctx.write(path, data)?;
    }

    let to = match deliver {
        Deliver::Include => {
            let out = config.out.as_deref().unwrap_or("manual.rs");
            ctx.include(out, crate::__include::generate(&manual))?;
            format!("{out} in the include set")
        }
        Deliver::Dist => {
            let out = config.out.as_deref().unwrap_or("manual.json");
            ctx.write(out, manual.to_json().map_err(|e| e.to_string())?)?;
            format!("{out} in dist")
        }
    };
    ctx.info(&format!(
        "rendered {} pages into {to} with {} images",
        manual.pages.len(),
        files.len()
    ));
    Ok(())
}

/// Every markdown file under `dir` of `source`, by its path relative to `source`.
fn collect(
    ctx: &mut Context,
    source: &str,
    dir: &str,
    depth: usize,
    files: &mut Vec<(String, String)>,
) -> Result<(), String> {
    let full = render::join(source, dir);
    let depth = depth
        .checked_sub(1)
        .ok_or_else(|| format!("{full}: nested too deep"))?;
    let entries = ctx
        .list(&full)
        .map_err(|e| format!("listing the manual's {full:?}: {e}"))?;

    for entry in entries {
        let path = render::join(dir, &entry.name);

        match entry.kind {
            Kind::Dir => collect(ctx, source, &path, depth, files)?,
            Kind::File if entry.name.ends_with(".md") => {
                let text = ctx.read_to_string(&render::join(source, &path))?;
                files.push((path, text));
            }
            _ => {}
        }
    }

    Ok(())
}

trug_module::export!(run, abi = (1, 1));
