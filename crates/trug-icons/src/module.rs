//! The module's run: reads the icon folder and the sets of other crates
//! through trug's context, writes the hashed files and sends the style
//! section.

use std::collections::BTreeMap;

use musli::Decode;
use trug_module::{Context, Error, Input, Kind};

use crate::{Options, Svg, matches, plan, unmatched};

#[derive(Decode)]
struct Config {
    #[musli(default)]
    dir: Option<String>,
    #[musli(default)]
    out: Option<String>,
    #[musli(default)]
    dynamic: Vec<String>,
    /// For each crate shipping icons, the stems to take from it.
    #[musli(default)]
    sets: BTreeMap<String, Vec<String>>,
}

/// What trug-icons reads of a crate's `[package.metadata.trug]`.
#[derive(Decode)]
struct Metadata {
    /// The crate's icon folder, relative to its `Cargo.toml`.
    #[musli(default)]
    icons: Option<String>,
}

fn run(input: Input, ctx: &mut Context) -> Result<(), String> {
    let config: Config = input.config()?;
    let dir = config.dir.as_deref().unwrap_or("icons").trim_matches('/');
    let mut svgs = match folder(ctx, None, dir, None)? {
        Some(svgs) => svgs,
        // With sets, a project may have no icons of its own.
        None if !config.sets.is_empty() => Vec::new(),
        None => return Err(format!("cannot list {dir:?}: it does not exist")),
    };
    for (name, filter) in &config.sets {
        svgs.extend(set(ctx, &input, name, filter)?);
    }
    let stems: Vec<&str> = svgs.iter().map(|svg| svg.stem.as_str()).collect();
    for pattern in unmatched(&config.dynamic, &stems) {
        ctx.warn(&format!("dynamic pattern {pattern:?} matches no icon"));
    }
    let planned = plan(
        svgs,
        &Options {
            dir: &input.dir,
            out: config.out.as_deref().unwrap_or("icons"),
            dynamic: &config.dynamic,
        },
    )?;
    for (path, bytes) in &planned.files {
        ctx.write(path, bytes).map_err(|e| e.to_string())?;
    }
    ctx.style_section(&planned.section)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// The icons `filter` picks from the set crate `name` ships; none when the
/// app's dependency graph lacks the crate (an optional dependency turned off).
fn set(
    ctx: &mut Context,
    input: &Input,
    name: &str,
    filter: &[String],
) -> Result<Vec<Svg>, String> {
    let key = name.replace('_', "-");
    let Some(package) = input.packages.get(&key) else {
        ctx.info(&format!(
            "set {name}: the app's dependency graph has no crate {key} shipping icons; skipped"
        ));
        return Ok(Vec::new());
    };
    let metadata: Metadata = package.metadata().map_err(|e| format!("set {name}: {e}"))?;
    let icons = metadata.icons.ok_or_else(|| {
        format!("set {name}: the crate's [package.metadata.trug] has no `icons` folder")
    })?;
    let dir = format!("pkg:{key}/{}", icons.trim_matches('/'));
    // The crate is in the graph, so a missing folder is the crate's mistake, not a
    // feature turned off: an empty set would hide it.
    folder(ctx, Some(name), &dir, Some(filter))?.ok_or_else(|| {
        format!(
            "set {name}: cannot list {dir:?}: the crate's [package.metadata.trug] icons \
             names a folder that does not exist"
        )
    })
}

/// The `.svg` files directly in `dir`, read through the context, those whose
/// stem matches `filter` when there is one; `None` when `dir` does not exist.
fn folder(
    ctx: &mut Context,
    set: Option<&str>,
    dir: &str,
    filter: Option<&[String]>,
) -> Result<Option<Vec<Svg>>, String> {
    let entries = match ctx.list(dir) {
        Ok(entries) => entries,
        Err(Error::Denied(_)) => {
            return Err(format!(
                "cannot list {dir:?}: grant it with read = [\"{dir}/*.svg\"] in the [[module]]"
            ));
        }
        Err(Error::NotFound(_)) => return Ok(None),
        Err(e) => return Err(format!("cannot list {dir:?}: {e}")),
    };
    let stems: Vec<&str> = entries
        .iter()
        .filter(|entry| entry.kind == Kind::File)
        .filter_map(|entry| entry.name.strip_suffix(".svg"))
        .collect();
    if let Some(filter) = filter {
        for pattern in unmatched(filter, &stems) {
            ctx.warn(&format!(
                "set {}: {pattern:?} matches no icon in {dir}",
                set.unwrap_or_default()
            ));
        }
    }
    let mut svgs = Vec::new();
    for entry in &entries {
        if entry.kind != Kind::File {
            continue;
        }
        let Some(stem) = entry.name.strip_suffix(".svg") else {
            continue;
        };
        if let Some(filter) = filter
            && !filter.iter().any(|pattern| matches(pattern, stem))
        {
            continue;
        }
        let path = format!("{dir}/{}", entry.name);
        let bytes = ctx.read(&path).map_err(|e| format!("{path}: {e}"))?;
        svgs.push(Svg {
            set: set.map(str::to_owned),
            stem: stem.to_owned(),
            path,
            bytes,
        });
    }
    Ok(Some(svgs))
}

trug_module::export!(run);
