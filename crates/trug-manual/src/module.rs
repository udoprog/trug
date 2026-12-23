use std::collections::BTreeMap;

use musli::Decode;
use trug_module::{Context, Error, Input, Kind};

use crate::render::{self, Header, Options, Template};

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
    #[musli(default)]
    header: Option<BTreeMap<String, String>>,
    #[musli(default)]
    groups: Option<Vec<BTreeMap<String, String>>>,
    #[musli(default)]
    fences: Option<BTreeMap<String, BTreeMap<String, String>>>,
    #[musli(default)]
    schemes: Option<BTreeMap<String, BTreeMap<String, String>>>,
    #[musli(default)]
    highlight: Option<bool>,
}

/// `table`'s value for each of `keys`, failing on any other key, so a
/// misspelt one is not ignored.
fn fields<const N: usize>(
    what: &str,
    table: &BTreeMap<String, String>,
    keys: [&str; N],
) -> Result<[Option<String>; N], String> {
    if let Some(key) = table.keys().find(|key| !keys.contains(&key.as_str())) {
        let expected = keys.map(|key| format!("`{key}`")).join(", ");
        return Err(format!(
            "bad config: unknown key `{key}` in {what}, expected one of {expected}"
        ));
    }

    Ok(keys.map(|key| table.get(key).cloned()))
}

/// The templates of `fences` or `schemes`.
fn templates(
    what: &str,
    tables: Option<BTreeMap<String, BTreeMap<String, String>>>,
) -> Result<BTreeMap<String, Template>, String> {
    let mut out = BTreeMap::new();

    for (key, table) in tables.unwrap_or_default() {
        let what = format!("{what}.{key}");
        let [html, file] = fields(&what, &table, ["html", "file"])?;
        let html = html.ok_or_else(|| format!("bad config: {what} needs `html`"))?;
        out.insert(key, Template { html, file });
    }

    Ok(out)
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

    let blob = config.blob.or_else(|| {
        let repository = input.package.as_ref()?.repository.as_deref()?;
        Some(blob_of(repository))
    });

    let header = match &config.header {
        Some(table) => {
            let [route, title, group] = fields("header", table, ["route", "title", "group"])?;
            Some((
                route.unwrap_or_else(|| String::from("id")),
                title.unwrap_or_else(|| String::from("title")),
                group,
            ))
        }
        None => None,
    };

    let mut groups = Vec::new();

    for table in config.groups.iter().flatten() {
        let [value, title] = fields("groups", table, ["value", "title"])?;
        let value = value.ok_or("bad config: each of `groups` needs `value`")?;
        let title = title.unwrap_or_else(|| value.clone());
        groups.push((value, title));
    }

    if !groups.is_empty() && header.as_ref().is_none_or(|(.., group)| group.is_none()) {
        return Err("bad config: `groups` needs `header.group`".into());
    }

    let fences = templates("fences", config.fences)?;
    let schemes = templates("schemes", config.schemes)?;

    let options = Options {
        prefix: config.route.as_deref().unwrap_or("#/manual/"),
        source,
        blob: blob.as_deref(),
        more: config.more.as_deref().unwrap_or("More pages"),
        header: header.as_ref().map(|(route, title, group)| Header {
            route,
            title,
            group: group.as_deref(),
        }),
        groups: &groups,
        fences: &fences,
        schemes: &schemes,
        highlight: config.highlight.unwrap_or(true),
    };

    let render::Rendered {
        manual,
        files,
        warnings,
    } = render::manual(&files, &options, &mut |path| match ctx.read(path) {
        Ok(data) => Ok(data),
        Err(Error::Denied(message)) => Err(format!(
            "{message}; add {:?} to the module's `read`",
            grant_for(path)
        )),
        Err(error) => Err(error.to_string()),
    })?;

    for warning in &warnings {
        ctx.warn(warning);
    }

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

/// The blob URL of a repository's default branch.
fn blob_of(repository: &str) -> String {
    let repository = repository.trim_end_matches('/');
    let repository = repository.strip_suffix(".git").unwrap_or(repository);
    format!("{repository}/blob/HEAD/")
}

/// A `read` grant that covers `path` and its siblings.
fn grant_for(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/**"),
        None => path.to_owned(),
    }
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

#[cfg(test)]
mod tests {
    use super::{blob_of, grant_for};

    #[test]
    fn blob_defaults_from_the_repository() {
        for repository in [
            "https://github.com/o/r",
            "https://github.com/o/r/",
            "https://github.com/o/r.git",
        ] {
            assert_eq!(blob_of(repository), "https://github.com/o/r/blob/HEAD/");
        }
    }

    #[test]
    fn grants_cover_the_directory() {
        assert_eq!(grant_for("images/a/wsl.png"), "images/a/**");
        assert_eq!(grant_for("logo.png"), "logo.png");
    }
}
