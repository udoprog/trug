//! The module's run: reads the icon folder and the sets of other crates
//! through trug's context, writes the hashed files and sends the style
//! section.

use std::collections::BTreeMap;

use musli::Decode;
use trug_module::{Context, Entry, Error, Input, Kind};

use crate::{Options, Svg, folder_path, in_folder, matches, plan, set_folder, set_key, unmatched};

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
    /// The crate's default icon folder, relative to its `Cargo.toml`.
    #[musli(default)]
    icons: Option<String>,
    /// The crate's named icon folders, by set name.
    #[musli(Text, name = "icon-sets", default)]
    icon_sets: BTreeMap<String, String>,
}

/// What the run asks of trug to find icons.
pub(crate) trait Files {
    fn list(&mut self, dir: &str) -> Result<Vec<Entry>, Error>;
    fn read(&mut self, path: &str) -> Result<Vec<u8>, Error>;
    fn warn(&mut self, message: &str);
}

impl Files for Context {
    fn list(&mut self, dir: &str) -> Result<Vec<Entry>, Error> {
        Context::list(self, dir)
    }

    fn read(&mut self, path: &str) -> Result<Vec<u8>, Error> {
        Context::read(self, path)
    }

    fn warn(&mut self, message: &str) {
        Context::warn(self, message);
    }
}

/// The project's own icons, from `dir` or `icons` when it is left out.
pub(crate) fn own_folder(
    files: &mut impl Files,
    dir: Option<&str>,
    has_sets: bool,
) -> Result<Vec<Svg>, String> {
    // With sets, a project may have no icons of its own, and so no reason to
    // grant the default folder. trug refuses an ungranted folder whether or not
    // it exists.
    let skip_denied = has_sets && dir.is_none();
    let dir = folder_path(dir.unwrap_or("icons"));
    match folder_svgs(files, None, &dir, None, skip_denied)? {
        Some(svgs) => Ok(svgs),
        None if has_sets => Ok(Vec::new()),
        None => Err(format!("cannot list {dir:?}: it does not exist")),
    }
}

fn run(input: Input, ctx: &mut Context) -> Result<(), String> {
    let config: Config = input.config()?;
    let mut svgs = own_folder(ctx, config.dir.as_deref(), !config.sets.is_empty())?;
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

/// The icons `filter` picks from the set `name` (`<crate>` or
/// `<crate>:<set>`) names; none when the app's dependency graph lacks the
/// crate (an optional dependency turned off).
fn set(
    ctx: &mut Context,
    input: &Input,
    name: &str,
    filter: &[String],
) -> Result<Vec<Svg>, String> {
    let (key, named) = set_key(name)?;
    let Some(package) = input.packages.get(&key) else {
        ctx.info(&format!(
            "set {name}: the app's dependency graph has no crate {key} shipping icons; skipped"
        ));
        return Ok(Vec::new());
    };
    let metadata: Metadata = package.metadata().map_err(|e| format!("set {name}: {e}"))?;
    let folder = set_folder(
        name,
        &key,
        named,
        metadata.icons.as_deref(),
        &metadata.icon_sets,
    )?;
    let dir = in_folder(&format!("pkg:{key}"), &folder);
    let dir = dir.trim_end_matches('/');
    let names = match named {
        None => "[package.metadata.trug] icons".to_owned(),
        Some(named) => format!("[package.metadata.trug.icon-sets] {named}"),
    };
    // The crate is in the graph, so a missing folder is the crate's mistake, not a
    // feature turned off: an empty set would hide it.
    folder_svgs(ctx, Some(name), dir, Some(filter), false)?.ok_or_else(|| {
        format!(
            "set {name}: cannot list {dir:?}: the crate's {names} names a folder that does \
             not exist"
        )
    })
}

/// The `.svg` files directly in `dir`, read through the context, those whose
/// stem matches `filter` when there is one; `None` when `dir` does not exist, or
/// when `skip_denied` and no grant covers it.
fn folder_svgs(
    ctx: &mut impl Files,
    set: Option<&str>,
    dir: &str,
    filter: Option<&[String]>,
    skip_denied: bool,
) -> Result<Option<Vec<Svg>>, String> {
    let prefix = set.map(|set| format!("set {set}: ")).unwrap_or_default();
    let entries = match ctx.list(dir) {
        Ok(entries) => entries,
        Err(Error::Denied(_)) if skip_denied => return Ok(None),
        Err(Error::Denied(_)) => {
            return Err(format!(
                "{prefix}cannot list {dir:?}: grant it with read = [{:?}] in the [[module]]",
                in_folder(dir, "*.svg")
            ));
        }
        Err(Error::NotFound(_)) => return Ok(None),
        Err(e) => return Err(format!("{prefix}cannot list {dir:?}: {e}")),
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
        let path = in_folder(dir, &entry.name);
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
