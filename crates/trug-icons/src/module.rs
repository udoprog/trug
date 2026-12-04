//! The module's run: reads the icon folder through trug's context, writes the
//! hashed files and sends the style section.

use musli::Decode;
use trug_module::{Context, Error, Input, Kind};

use crate::{Options, Svg, plan};

#[derive(Decode)]
struct Config {
    #[musli(default)]
    dir: Option<String>,
    #[musli(default)]
    out: Option<String>,
    #[musli(default)]
    dynamic: Vec<String>,
}

fn run(input: Input, ctx: &mut Context) -> Result<(), String> {
    let config: Config = input.config()?;
    let dir = config.dir.as_deref().unwrap_or("icons").trim_matches('/');
    let svgs = folder(ctx, None, dir)?;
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

/// The `.svg` files directly in `dir`, read through the context.
fn folder(ctx: &mut Context, set: Option<&str>, dir: &str) -> Result<Vec<Svg>, String> {
    let entries = match ctx.list(dir) {
        Ok(entries) => entries,
        Err(Error::Denied(_)) => {
            return Err(format!(
                "cannot list {dir:?}: grant it with read = [\"{dir}/*.svg\"] in the [[module]]"
            ));
        }
        Err(e) => return Err(format!("cannot list {dir:?}: {e}")),
    };
    let mut svgs = Vec::new();
    for entry in entries {
        if entry.kind != Kind::File {
            continue;
        }
        let Some(stem) = entry.name.strip_suffix(".svg") else {
            continue;
        };
        let path = format!("{dir}/{}", entry.name);
        let bytes = ctx.read(&path).map_err(|e| format!("{path}: {e}"))?;
        svgs.push(Svg {
            set: set.map(str::to_owned),
            stem: stem.to_owned(),
            path,
            bytes,
        });
    }
    Ok(svgs)
}

trug_module::export!(run);
