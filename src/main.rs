#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_types,
        reason = "tests may use the disk"
    )
)]

mod json;
mod serving;
mod steps;
mod term;
#[cfg(test)]
mod testing;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use clap::{Args, Parser, Subcommand, ValueEnum};
use fanfare::{App, Cell, Diagnostic, List, Scope, Table};
use serving::{Out, Shown};
use steps::Steps;
use term::Term;
#[allow(
    clippy::disallowed_types,
    reason = "`main` makes the filesystem everything else is given"
)]
use terrarium::Real;
use terrarium_core::Filesystem;
use trug::{CssRequest, OutputStyle, Query};

#[derive(Parser)]
#[command(
    version,
    about = "Builds and serves Rust WebAssembly apps, with the Sass their crates ship"
)]
struct Cli {
    #[command(flatten)]
    flags: fanfare::Flags,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compile a stylesheet, with `pkg:<crate>` URLs for every crate that ships styles.
    Css {
        /// The app's stylesheet.
        entry: PathBuf,
        /// Where to write the CSS (atomically); stdout without it.
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Extra directories plain `@use` URLs resolve against.
        #[arg(short = 'I', long = "load-path")]
        load_paths: Vec<PathBuf>,
        /// The output style.
        #[arg(long, value_enum, default_value_t = Style::Expanded)]
        style: Style,
        /// Append an inline source map with the sources embedded.
        #[arg(long)]
        embed_source_map: bool,
        #[command(flatten)]
        cargo: CargoArgs,
    },
    /// Build the app into dist: hooks, cargo, wasm-bindgen, index.html; dist is replaced only on success.
    Build {
        /// The Trug.toml to build with; `Trug.toml` in the current directory by default, else a
        /// `Trunk.toml` there (with a warning), else the defaults (`index.html`, `dist` beside it).
        #[arg(short, long)]
        config: Option<PathBuf>,
        /// The output directory, relative to the current directory; overrides `[build] dist`.
        #[arg(short, long)]
        dist: Option<PathBuf>,
        /// Build with cargo's release profile, run wasm-opt and leave out Sass source maps.
        #[arg(long)]
        release: bool,
        /// Passed to cargo as `--jobs`.
        #[arg(short, long)]
        jobs: Option<u32>,
        /// Prefix of every URL in the output index.html; overrides `<base data-trug-public-url>`
        /// (default `/`).
        #[arg(long)]
        public_url: Option<String>,
        /// `json` writes one JSON object per line to stdout instead of the progress on stderr;
        /// see the manual's machine-readable output page.
        #[arg(long, value_enum, default_value_t = json::MessageFormat::Human)]
        message_format: json::MessageFormat,
        #[command(flatten)]
        cargo: CargoArgs,
    },
    /// Build, serve dist with the `[serve]` headers and index.html for SPA routes, and rebuild on changes.
    Serve {
        /// Serve the first build without rebuilding when sources change.
        #[arg(long)]
        no_watch: bool,
        /// Glob of paths whose changes are ignored, relative to `Trug.toml`; repeatable. Adds to
        /// `[watch] ignore`.
        #[arg(long = "ignore", value_name = "GLOB")]
        ignore: Vec<String>,
        /// The Trug.toml to build with, as for `build`.
        #[arg(short, long)]
        config: Option<PathBuf>,
        /// The output directory, relative to the current directory; overrides `[build] dist`.
        #[arg(short, long)]
        dist: Option<PathBuf>,
        /// Build with cargo's release profile, run wasm-opt and leave out Sass source maps.
        #[arg(long)]
        release: bool,
        /// Passed to cargo as `--jobs`.
        #[arg(short, long)]
        jobs: Option<u32>,
        /// Prefix of every URL in the output index.html; overrides `<base data-trug-public-url>`
        /// (default `/`).
        #[arg(long)]
        public_url: Option<String>,
        /// Address to listen on; repeatable. Overrides `[serve] addresses`.
        #[arg(long = "address")]
        addresses: Vec<String>,
        /// Overrides `[serve] port`; 8080 by default.
        #[arg(long)]
        port: Option<u16>,
        /// Open the served page in the default browser once the server is listening.
        #[arg(long)]
        open: bool,
        /// `json` writes one JSON object per line to stdout instead of the progress on stderr;
        /// see the manual's machine-readable output page.
        #[arg(long, value_enum, default_value_t = json::MessageFormat::Human)]
        message_format: json::MessageFormat,
        #[command(flatten)]
        cargo: CargoArgs,
    },
    /// Check the app's classes against its Rust: compiles the stylesheets as `build` does, without
    /// cargo or wasm, and fails on dead, unknown, unprefixed or omitted classes and stale `[style]`
    /// entries. In a library with a class module and no page, checks the module against the
    /// library's stylesheets instead.
    Check {
        /// The Trug.toml to check with, as for `build`.
        #[arg(short, long)]
        config: Option<PathBuf>,
        /// Write `class<TAB>uses` lines for every app class to this file.
        #[arg(long, value_name = "FILE")]
        inventory: Option<PathBuf>,
        /// `json` writes one JSON object per line to stdout instead of the progress on stderr;
        /// see the manual's machine-readable output page.
        #[arg(long, value_enum, default_value_t = json::MessageFormat::Human)]
        message_format: json::MessageFormat,
        #[command(flatten)]
        cargo: CargoArgs,
    },
    /// Remove dist, trug's leftover staging directories, the modules' hidden workspace and the kept
    /// wasm-bindgen output; optionally also cargo's target and trug's tool cache.
    Clean {
        /// The Trug.toml to find dist with, as for `build`.
        #[arg(short, long)]
        config: Option<PathBuf>,
        /// The output directory, relative to the current directory; overrides `[build] dist`.
        #[arg(short, long)]
        dist: Option<PathBuf>,
        /// Also run `cargo clean` for the app.
        #[arg(long)]
        cargo: bool,
        /// With `--cargo`: the app's Cargo.toml.
        #[arg(long, requires = "cargo")]
        manifest_path: Option<PathBuf>,
        /// Also remove trug's cache of downloaded tools.
        #[arg(long)]
        tools: bool,
    },
    /// Update trug to the latest GitHub release.
    Update,
    /// Manage the `[[module]]` crates in Trug.toml.
    Modules {
        #[command(subcommand)]
        command: ModulesCommand,
    },
    /// List the crates that ship styles, with their enabled features.
    Packages {
        #[command(flatten)]
        cargo: CargoArgs,
    },
}

#[derive(Subcommand)]
enum ModulesCommand {
    /// Update the modules (or one) to the newest versions Trug.toml allows and write Trug.lock.
    Update {
        /// Only this module package.
        package: Option<String>,
        /// The Trug.toml whose modules to update, as for `build`.
        #[arg(short, long)]
        config: Option<PathBuf>,
        /// The app's Cargo.toml, whose target dir holds the hidden workspace.
        #[arg(long)]
        manifest_path: Option<PathBuf>,
        /// Passed to `cargo update`.
        #[arg(long)]
        offline: bool,
    },
    /// List the crates.io modules whose locked version is behind the newest release.
    Outdated {
        /// The Trug.toml whose modules to check, as for `build`.
        #[arg(short, long)]
        config: Option<PathBuf>,
    },
}

/// The flags the app is built with, so features resolve the same way.
#[derive(Args)]
struct CargoArgs {
    /// The app's Cargo.toml; `build` and `serve` take the page's `rel="rust"` link, or the
    /// Cargo.toml beside it, instead.
    #[arg(long)]
    manifest_path: Option<PathBuf>,
    /// The platform to find the crates that ship styles for; the app is always built for
    /// wasm32-unknown-unknown.
    #[arg(long, default_value = "wasm32-unknown-unknown")]
    target: String,
    /// Features to enable; comma-separated, repeatable.
    #[arg(short = 'F', long, value_delimiter = ',')]
    features: Vec<String>,
    /// Enable every feature.
    #[arg(long)]
    all_features: bool,
    /// Leave out the `default` feature.
    #[arg(long)]
    no_default_features: bool,
    /// Fail if Cargo.lock would change; for `build` and `serve`, Trug.lock and the
    /// `[style] classes` file too.
    #[arg(long)]
    locked: bool,
    /// Run cargo without network access.
    #[arg(long)]
    offline: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Style {
    Expanded,
    Compressed,
}

impl From<CargoArgs> for Query {
    fn from(args: CargoArgs) -> Self {
        Query {
            manifest_path: args.manifest_path,
            target: Some(args.target),
            features: args.features,
            all_features: args.all_features,
            no_default_features: args.no_default_features,
            locked: args.locked,
            offline: args.offline,
            stop: trug::stop::Stop::default(),
        }
    }
}

fn main() -> ExitCode {
    #[allow(
        clippy::disallowed_types,
        reason = "`main` makes the filesystem everything else is given"
    )]
    let fs = &Filesystem::from(Real::new());
    let cli = Cli::parse();
    let options = term::Options::stderr(&cli.flags);
    let (format, name) = match &cli.command {
        Command::Build { message_format, .. } => (*message_format, "build"),
        Command::Check { message_format, .. } => (*message_format, "check"),
        Command::Serve { message_format, .. } => (*message_format, "serve"),
        _ => (json::MessageFormat::Human, ""),
    };
    if format == json::MessageFormat::Human {
        let app = App::builder("trug").flags(cli.flags).start();
        return app.run(|scope| run(fs, cli.command, scope, options));
    }
    let term = match json::stdout() {
        Ok(out) => Term::new(json::Json::new(fs, out), options),
        Err(error) => {
            eprintln!("error: stdout for --message-format json: {error}");
            return ExitCode::FAILURE;
        }
    };
    term.hello(name);
    match run_term(fs, cli.command, &term) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            term.failed(&error_chain(error.as_ref()));
            ExitCode::FAILURE
        }
    }
}

/// `error` and its sources, each after a `: ` unless the text before already ends with it.
fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(next) = source {
        let line = next.to_string();
        if !text.contains(&line) {
            text.push_str(": ");
            text.push_str(&line);
        }
        source = next.source();
    }
    text
}

type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;

/// Runs a command under fanfare: everything but `--message-format json`.
fn run(
    fs: &Filesystem,
    command: Command,
    scope: &Scope,
    options: term::Options,
) -> Result<ExitCode> {
    let request =
        |config, root, query, release, jobs, public_url, reporter| trug::build::BuildRequest {
            fs: fs.clone(),
            config,
            root,
            query,
            release,
            jobs,
            public_url,
            quiet: options.quiet,
            color: options.color,
            reporter,
        };
    match command {
        Command::Css {
            entry,
            out,
            load_paths,
            style,
            embed_source_map,
            cargo,
        } => {
            let style = match style {
                Style::Expanded => OutputStyle::Expanded,
                Style::Compressed => OutputStyle::Compressed,
            };
            let name = format!("compiling {}", entry.display());
            let css = scope.step(name).run(|scope| {
                trug::build_css(&CssRequest {
                    fs: fs.clone(),
                    query: cargo.into(),
                    entry,
                    load_paths,
                    style,
                    source_map: embed_source_map,
                    reporter: Steps::new(scope).reporter(),
                })
            })?;
            match out {
                Some(out) => trug::write_atomic(fs, &out, &css)?,
                None => scope.print(List::new(css.lines())),
            }
        }
        Command::Build {
            config,
            dist,
            release,
            jobs,
            public_url,
            message_format: _,
            cargo,
        } => {
            let (config, root) = load_config(fs, config, dist, warn(scope))?;
            let report = scope.step("build").run(|scope| {
                let report = trug::build::build(&request(
                    config,
                    root,
                    cargo.into(),
                    release,
                    jobs,
                    public_url,
                    Steps::new(scope).reporter(),
                ))?;
                built(scope, &report, release, None);
                Ok::<_, trug::build::Error>(report)
            })?;
            print_report(fs, scope, &report);
            // The last line on stdout, for scripts: `dist=$(trug build | tail -n 1)`.
            scope.print(List::new([report.dist.display().to_string()]));
        }
        Command::Check {
            config,
            inventory,
            message_format: _,
            cargo,
        } => {
            let (config, root) = load_config(fs, config, None, warn(scope))?;
            return scope
                .step("check")
                .run(|scope| check(fs, scope, config, root, cargo, inventory, options));
        }
        command @ Command::Serve { .. } => {
            let shown = Shown::new(scope);
            let result = serve(fs, command, &Out::Watch(shown.clone()), options);
            shown.end(result)?;
        }
        Command::Clean {
            config,
            dist,
            cargo,
            manifest_path,
            tools,
        } => {
            let (config, root) = load_config(fs, config, dist, warn(scope))?;
            let dist = config.paths(&root).dist;
            trug::build::check_dist(fs, &config, &root)?;
            let query = Query {
                manifest_path: manifest_path.clone(),
                ..Query::default()
            };
            trug::build::check_dist_caches(fs, &config, &root, &query.stop)?;
            // `--manifest-path` may name another package than the page's app.
            let target = trug::modules::target_dir(&root, &query);
            trug::dist::check_caches(fs, &dist, &target)
                .map_err(|e| format!("{}: {e}", dist.display()))?;
            let cache = tools.then(trug::build::cache_dir).transpose()?;
            if let Some(cache) = &cache {
                trug::build::check_cache(fs, cache, &config, &root)?;
            }
            let mut removed = Vec::new();
            let cleaned = trug::dist::clean(fs, &dist);
            for path in cleaned.map_err(|e| format!("{}: {e}", dist.display()))? {
                removed.push(shown_path(&root, &path));
            }
            let modules = trug::modules::Workspace::new(&root, &target);
            if trug::dist::remove(fs, &modules.dir)? {
                removed.push(shown_path(&root, &modules.dir));
            }
            let bindgen = trug::bindgen::dir(&target);
            let cleaned = trug::bindgen::clean(fs, &target);
            if cleaned.map_err(|e| format!("{}: {e}", bindgen.display()))? {
                removed.push(shown_path(&root, &bindgen));
            }
            if cargo {
                scope.step("cargo clean").run(|scope| {
                    let mut command = std::process::Command::new("cargo");
                    command.arg("clean");
                    if let Some(manifest_path) = manifest_path {
                        command.arg("--manifest-path").arg(manifest_path);
                    }
                    if options.quiet {
                        command.arg("--quiet");
                    }
                    let terminal = scope.interactive();
                    let status = command.status()?;
                    drop(terminal);
                    if !status.success() {
                        return Err(format!("`cargo clean` failed: {status}").into());
                    }
                    Ok::<_, Box<dyn std::error::Error>>(())
                })?;
            }
            if let Some(cache) = cache
                && trug::dist::remove(fs, &cache)?
            {
                removed.push(cache.display().to_string());
            }
            if removed.is_empty() {
                scope.result("nothing to remove");
            } else {
                scope.print(List::new(removed));
            }
        }
        Command::Update => {
            let update = scope.step("updating trug").run(|scope| {
                trug::update::update(&Steps::new(scope).reporter())
                    .map_err(Box::<dyn std::error::Error>::from)
            })?;
            scope.print(List::new([update.to_string()]));
        }
        Command::Modules {
            command:
                ModulesCommand::Update {
                    package,
                    config,
                    manifest_path,
                    offline,
                },
        } => {
            let (config, root) = load_config(fs, config, None, warn(scope))?;
            let query = Query {
                manifest_path,
                offline,
                ..Query::default()
            };
            let workspace =
                trug::modules::Workspace::new(&root, &trug::modules::target_dir(&root, &query));
            scope.step("updating modules").run(|scope| {
                // cargo writes to the terminal while it resolves the modules.
                let _terminal = scope.interactive();
                workspace.update(&config.modules, package.as_deref(), &query)
            })?;
            scope.print(List::new([shown_path(&root, &workspace.lock_path())]));
        }
        Command::Modules {
            command: ModulesCommand::Outdated { config },
        } => {
            let (config, root) = load_config(fs, config, None, warn(scope))?;
            let rows = scope
                .step("checking modules")
                .run(|_| trug::modules::outdated::outdated(fs, &root, &config.modules))?;
            outdated(scope, &rows);
        }
        Command::Packages { cargo } => {
            let mut table = Table::new()
                .column("package")
                .column("version")
                .column("features")
                .column("directory");
            for package in Query::from(cargo).packages(fs)?.iter() {
                let features = package.features.iter().cloned().collect::<Vec<_>>();
                table.row([
                    Cell::from(package.name.as_str()),
                    Cell::from(package.version.to_string()),
                    Cell::from(features.join(", ")),
                    Cell::from(package.dir.display().to_string()),
                ]);
            }
            scope.print(table);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Shows the config file's warnings on `scope`.
fn warn(scope: &Scope) -> impl Fn(&str) + '_ {
    move |warning| {
        scope.warning(warning);
    }
}

/// `trug check`: its findings are diagnostics, and fail the command without being an error.
fn check(
    fs: &Filesystem,
    scope: &Scope,
    config: trug::config::Config,
    root: PathBuf,
    cargo: CargoArgs,
    inventory: Option<PathBuf>,
    options: term::Options,
) -> Result<ExitCode> {
    let report = trug::check::check(&trug::build::BuildRequest {
        fs: fs.clone(),
        config,
        root,
        query: cargo.into(),
        release: false,
        jobs: None,
        public_url: None,
        quiet: options.quiet,
        color: options.color,
        reporter: Steps::new(scope).reporter(),
    })?;
    if let Some(path) = inventory {
        trug::write_atomic(fs, &path, &report.inventory())?;
    }
    if options.verbose {
        let single = report.single_use();
        let mut table = Table::new().column("class").number("uses").column("note");
        for (class, uses) in &report.uses {
            let pruned = report.pruned.contains(class);
            let note = match (single.contains(&class.as_str()), pruned) {
                (true, true) => "single-use, pruned",
                (true, false) => "single-use",
                (false, true) => "pruned",
                (false, false) => "",
            };
            table.row([
                Cell::from(format!(".{}", trug::classes::escape(class))),
                Cell::from(*uses),
                Cell::from(note),
            ]);
        }
        for class in report
            .pruned
            .iter()
            .filter(|c| !report.uses.contains_key(*c))
        {
            table.row([
                Cell::from(format!(".{}", trug::classes::escape(class))),
                Cell::from(0usize),
                Cell::from("pruned"),
            ]);
        }
        scope.print(table);
    }
    let findings = report.findings();
    for finding in &findings {
        scope.emit(Diagnostic::error(finding));
    }
    let classes = match &report.library {
        Some(library) => library.styled.len(),
        None => report.uses.len(),
    };
    if !findings.is_empty() {
        return Ok(ExitCode::FAILURE);
    }
    match &report.library {
        Some(library) => scope.result(format_args!(
            "{} constants in {} against {classes} classes of {}",
            library.constants, library.module, library.name
        )),
        None => scope.result(format_args!(
            "{} classes against {} Rust files, {} single-use",
            report.uses.len(),
            report.files.len(),
            report.single_use().len()
        )),
    }
    Ok(ExitCode::SUCCESS)
}

/// What a finished build says about itself: its profile and the steps it reused, how many pages
/// were told to reload after it when it is `trug serve`'s, and why wasm-opt didn't run when it
/// didn't.
fn built(scope: &Scope, report: &trug::build::Report, release: bool, reloaded: Option<usize>) {
    use trug::build::WasmOpt;

    let skipped = match report.wasm_opt {
        WasmOpt::DevBuild => Some("dev build"),
        WasmOpt::Disabled => Some("[build] wasm_opt = false"),
        WasmOpt::Missing => Some("no wasm-opt found"),
        WasmOpt::NoApp => Some("no Rust app"),
        WasmOpt::Ran | WasmOpt::Cached => None,
    };
    if let Some(reason) = skipped {
        scope.step("optimizing wasm").skip(reason);
    }
    let mut result = (if release { "release" } else { "dev" }).to_owned();
    let reused = term::reused(&report.reused);
    if !reused.is_empty() {
        result.push_str(", reused ");
        result.push_str(&reused);
    }
    if let Some(pages) = reloaded {
        let plural = if pages == 1 { "" } else { "s" };
        result.push_str(&format!(", reloaded {pages} page{plural}"));
    }
    scope.result(result);
}

/// The files a build wrote, with their gzipped sizes, then its stylesheets and modules.
fn print_report(fs: &Filesystem, scope: &Scope, report: &trug::build::Report) {
    use trug::build::{OutputKind, WasmOpt};

    let mut files = Table::new()
        .column("kind")
        .column("file")
        .number("size")
        .number("gzip")
        .column("note");
    let gzips = term::gzip_sizes(fs, report);
    for (file, gzip) in report.files.iter().zip(gzips) {
        let mut name = file.path.display().to_string();
        let note = match file.kind {
            OutputKind::Assets(count) => {
                name.push('/');
                let plural = if count == 1 { "" } else { "s" };
                format!("{count} file{plural}")
            }
            OutputKind::Wasm => match (report.wasm_opt, report.wasm_unoptimized) {
                (WasmOpt::Ran, Some(before)) => {
                    format!("wasm-opt -Oz from {}", fanfare::bytes(before))
                }
                (WasmOpt::Cached, Some(before)) => {
                    format!("wasm-opt -Oz from {}, cached", fanfare::bytes(before))
                }
                (WasmOpt::Ran, None) => "wasm-opt -Oz".to_owned(),
                (WasmOpt::Cached, None) => "wasm-opt -Oz, cached".to_owned(),
                _ => String::new(),
            },
            _ => String::new(),
        };
        files.row([
            Cell::from(term::kind(file.kind)),
            Cell::from(name),
            Cell::bytes(file.size),
            gzip.map_or_else(|| Cell::from("-"), Cell::bytes),
            Cell::from(note),
        ]);
    }
    scope.print(files);
    if !report.stylesheets.is_empty() {
        let mut table = Table::new()
            .column("stylesheet")
            .number("size")
            .column("pruned");
        for stylesheet in &report.stylesheets {
            let pruned = match &stylesheet.pruned {
                Some(pruned) if pruned.rules > 0 || !pruned.classes.is_empty() => format!(
                    "{} {}, {} {}, {}",
                    pruned.classes.len(),
                    if pruned.classes.len() == 1 {
                        "class"
                    } else {
                        "classes"
                    },
                    pruned.rules,
                    if pruned.rules == 1 { "rule" } else { "rules" },
                    fanfare::bytes(pruned.bytes)
                ),
                _ => String::new(),
            };
            table.row([
                Cell::from(stylesheet.source.display().to_string()),
                Cell::bytes(stylesheet.size),
                Cell::from(pruned),
            ]);
        }
        scope.print(table);
    }
    if !report.modules.is_empty() {
        let mut table = Table::new().column("module").column("from").column("note");
        for module in &report.modules {
            let mut notes = Vec::new();
            if module.cached {
                notes.push("output cached".to_owned());
            }
            match module.denied.len() {
                0 => {}
                1 => notes.push("1 call denied".to_owned()),
                n => notes.push(format!("{n} calls denied")),
            }
            table.row([
                Cell::from(module.name.as_str()),
                Cell::from(module.obtained.to_string()),
                Cell::from(notes.join(", ")),
            ]);
        }
        scope.print(table);
    }
}

/// `trug modules outdated`'s table, and what to do about it.
fn outdated(scope: &Scope, rows: &[trug::modules::outdated::Outdated]) {
    if rows.is_empty() {
        scope.result("no modules from crates.io");
        return;
    }
    let none = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".into());
    let mut table = Table::new()
        .column("package")
        .column("requirement")
        .column("locked")
        .column("compatible")
        .column("latest");
    for row in rows {
        table.row([
            row.package.clone(),
            row.requirement.clone(),
            none(&row.locked),
            none(&row.compatible),
            none(&row.latest),
        ]);
    }
    scope.print(table);
    let updatable = rows.iter().filter(|r| r.updatable()).count();
    if updatable > 0 {
        scope
            .warning(format_args!(
                "{updatable} module(s) can move to a newer compatible version"
            ))
            .hint("run `trug modules update`");
    }
    for row in rows.iter().filter(|r| r.behind_requirement()) {
        scope
            .warning(format_args!(
                "{} {} is out of `version = \"{}\"`",
                row.package,
                none(&row.latest),
                row.requirement
            ))
            .hint("raise it in Trug.toml to use it");
    }
    if updatable == 0 && !rows.iter().any(|r| r.behind_requirement()) {
        scope.result("every module is at its newest version");
    }
}

/// Runs `build`, `check` and `serve` with `--message-format json`.
fn run_term(fs: &Filesystem, command: Command, term: &Arc<Term>) -> Result<()> {
    let quiet = term.options().quiet;
    match command {
        Command::Build {
            config,
            dist,
            release,
            jobs,
            public_url,
            message_format: _,
            cargo,
        } => {
            let (config, root) = load_config(fs, config, dist, |w| term.warning(w))?;
            let start = Instant::now();
            let report = trug::build::build(&trug::build::BuildRequest {
                fs: fs.clone(),
                config,
                root,
                query: cargo.into(),
                release,
                jobs,
                public_url,
                quiet,
                color: term.options().color,
                reporter: term.reporter(),
            })?;
            term.finished(&report, release, start.elapsed());
        }
        Command::Check {
            config,
            inventory,
            message_format: _,
            cargo,
        } => {
            let (config, root) = load_config(fs, config, None, |w| term.warning(w))?;
            let report = trug::check::check(&trug::build::BuildRequest {
                fs: fs.clone(),
                config,
                root,
                query: cargo.into(),
                release: false,
                jobs: None,
                public_url: None,
                quiet,
                color: term.options().color,
                reporter: term.reporter(),
            })?;
            if let Some(path) = inventory {
                trug::write_atomic(fs, &path, &report.inventory())?;
            }
            let findings = report.findings();
            for finding in &findings {
                term.finding(finding);
            }
            let classes = match &report.library {
                Some(library) => library.styled.len(),
                None => report.uses.len(),
            };
            if !findings.is_empty() {
                return Err(format!(
                    "trug check: {} finding{} in {classes} classes",
                    findings.len(),
                    if findings.len() == 1 { "" } else { "s" },
                )
                .into());
            }
            if let Some(library) = &report.library {
                term.checked(
                    classes,
                    &format!(
                        "{} constants in {} against {classes} classes of {}",
                        library.constants, library.module, library.name
                    ),
                );
                return Ok(());
            }
            term.checked(
                classes,
                &format!(
                    "{} classes against {} Rust files, {} single-use",
                    report.uses.len(),
                    report.files.len(),
                    report.single_use().len()
                ),
            );
        }
        command @ Command::Serve { .. } => {
            serve(fs, command, &Out::Json(term.clone()), term.options())?
        }
        _ => return Err("only `build`, `check` and `serve` have JSON output".into()),
    }
    Ok(())
}

/// `trug serve`, until Ctrl-C or, on Unix, SIGTERM.
fn serve(fs: &Filesystem, command: Command, out: &Out, options: term::Options) -> Result<()> {
    let Command::Serve {
        config,
        dist,
        release,
        jobs,
        public_url,
        addresses,
        port,
        open,
        no_watch,
        ignore,
        message_format: _,
        cargo,
    } = command
    else {
        return Err("not `trug serve`".into());
    };
    let file = trug::build::ConfigFile {
        path: std::path::absolute(config_path(config.as_ref()))?,
        dist: None,
        optional: config.is_none(),
    };
    let dist_flag = dist.is_some();
    // The first build reads the file again and gives its warnings.
    let (config, root) = load_config(fs, config, dist, |_| {})?;
    // Nothing in a refused dist is ever served: it may be the project itself.
    trug::build::check_dist(fs, &config, &root)?;
    let query: Query = cargo.into();
    trug::build::check_dist_caches(fs, &config, &root, &query.stop)?;
    trug::build::check_dist_to_build(fs, &config, &root)?;
    let startup = config.clone();
    let serve = config.serve.clone();
    let proxies = config.proxy.clone();
    let dist = config.paths(&root).dist;
    let request = trug::build::BuildRequest {
        fs: fs.clone(),
        config,
        root,
        query,
        release,
        jobs,
        public_url,
        quiet: options.quiet,
        color: options.color,
        reporter: out.reporter(),
    };
    // What is wrong with the setup is said before the first build, which can take minutes.
    // Connections made during it wait for the server.
    let addresses = if addresses.is_empty() {
        serve.addresses.unwrap_or_else(|| vec!["127.0.0.1".into()])
    } else {
        addresses
    };
    let port = port.or(serve.port).unwrap_or(8080);
    let mut site = trug::serve::Site::new(fs, dist.clone(), &serve.headers)?
        .with_allowed_hosts(&serve.allowed_hosts)?
        .with_proxies(&proxies)?
        .with_reporter(out.reporter());
    if !no_watch {
        site = site.with_reload();
    }
    let mut proxied = Vec::new();
    for proxy in &proxies {
        proxied.extend(trug::proxy::Proxy::new(proxy)?.routes());
    }
    let runtime = tokio::runtime::Runtime::new()?;
    let listeners = runtime.block_on(trug::serve::bind(&addresses, port))?;
    let stop = request.query.stop.clone();
    let (stopping, mut stopped) = tokio::sync::watch::channel(false);
    runtime.spawn({
        let (stop, out) = (stop.clone(), out.clone());
        async move {
            out.stopped().await;
            // It waits for what runs to end.
            let _ = tokio::task::spawn_blocking(move || stop.stop()).await;
            let _ = stopping.send(true);
        }
    });
    let building = out.build(None);
    // Rebuilds read Trug.toml again, but keep writing the dist being served.
    let mut pipeline =
        trug::build::Pipeline::new(request).with_config_file(trug::build::ConfigFile {
            dist: Some(dist),
            ..file
        });
    // Started first, so that an edit made while the first build runs is built after it.
    let watching = if no_watch {
        None
    } else {
        let watching = Watching::new(pipeline.request(), ignore, out)?;
        // A file the build writes outside dist is no source change.
        pipeline.on_write({
            let handle = watching.handle.clone();
            move |path, bytes| handle.expect_write(path, bytes)
        });
        Some(watching)
    };
    // With watching, a failed first build is shown like any failed rebuild, and the
    // server waits for a fix; without it, nothing could ever fix it.
    let (public_url, observed, metadata, failed) = match pipeline.build() {
        Ok(report) => {
            building.ok(&report, release, None);
            (report.public_url, report.inputs, report.metadata, None)
        }
        Err(error) if !no_watch && stop.is_stopped() => {
            building.failed(&error);
            return Ok(());
        }
        Err(error) if !no_watch => {
            building.failed(&error);
            let public_url = trug::build::public_url(pipeline.request());
            (
                public_url,
                error.inputs().clone(),
                None,
                Some(error.detail()),
            )
        }
        Err(error) => {
            building.fail();
            return Err(error.into());
        }
    };
    let site = site.with_public_url(&public_url);
    if let Some(detail) = &failed {
        site.notify_error(detail);
    }
    let root = pipeline.request().root.clone();
    let watcher = match watching {
        None => None,
        Some(watching) => Some(start_watch(
            watching,
            pipeline,
            Fixed {
                config: startup,
                dist_flag,
                public_url: public_url.clone(),
            },
            &observed,
            metadata,
            site.clone(),
            out.clone(),
        )?),
    };
    let mut watching = watcher.as_ref().map_or_else(Vec::new, |(_, paths)| {
        paths
            .iter()
            .map(|p| shown_path(&root, p))
            .collect::<Vec<_>>()
    });
    // The app's own paths first, then those outside it.
    watching.sort_by_key(|p| std::path::Path::new(p).is_absolute());
    runtime.block_on(async {
        let urls = listeners
            .iter()
            .map(|l| Ok(browser_url(l.local_addr()?, &public_url)))
            .collect::<std::io::Result<Vec<_>>>()?;
        out.serving(&urls, &proxied, &watching);
        if !no_watch {
            out.waiting();
        }
        if open && let Some(url) = urls.first() {
            open_browser(url.clone(), out);
        }
        tokio::select! {
            result = site.serve(listeners) => result?,
            _ = stopped.wait_for(|stopped| *stopped) => {}
        }
        Ok::<_, Box<dyn std::error::Error>>(())
    })?;
    Ok(())
}

/// The Trug.toml `config` names, else the one in the current directory, which
/// [`trug::config::read`] falls back from to a `Trunk.toml`.
fn config_path(config: Option<&PathBuf>) -> PathBuf {
    config
        .cloned()
        .unwrap_or_else(|| PathBuf::from(trug::config::FILE_NAME))
}

/// Reads the config file and returns it with the project root, the file's directory. Its
/// warnings go to `warn`.
fn load_config(
    fs: &Filesystem,
    config: Option<PathBuf>,
    dist: Option<PathBuf>,
    warn: impl Fn(&str),
) -> Result<(trug::config::Config, PathBuf)> {
    let explicit = config.is_some();
    let path = config_path(config.as_ref());
    if explicit && !fs.exists(&path) {
        return Err(format!("config file not found: {}", path.display()).into());
    }
    let loaded = trug::config::read(fs, &path, !explicit)?;
    for warning in &loaded.warnings {
        warn(warning);
    }
    let root = match &loaded.path {
        Some(path) => project_root(fs, path)?,
        None => std::env::current_dir()?,
    };
    let mut config = loaded.config;
    if let Some(dist) = dist {
        config.build.dist = Some(trug::inputs::normalize(&std::path::absolute(dist)?));
    }
    Ok((config, root))
}

/// The directory of the config file at `path`, as it is when changed into: without `..`, and with
/// symbolic links resolved. The paths a build reads and the watcher reports are compared with it,
/// and what is below it is written relative to it, so it must have one spelling.
fn project_root(fs: &Filesystem, path: &std::path::Path) -> std::io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let root = path.parent().map(PathBuf::from).unwrap_or_default();
    // Windows' canonical paths are verbatim ones, which not every tool takes.
    if cfg!(windows) {
        Ok(trug::inputs::normalize(&root))
    } else {
        fs.canonicalize(&root)
    }
}

/// `path` relative to `root` when below it, `.` for the root itself.
fn shown_path(root: &std::path::Path, path: &std::path::Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) if rel.as_os_str().is_empty() => ".".to_owned(),
        Ok(rel) => rel.display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

/// The URL a browser on this machine reaches the served page at: a wildcard address is one to
/// listen on, not to connect to, so it becomes loopback.
fn browser_url(mut addr: SocketAddr, public_url: &str) -> String {
    match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => addr.set_ip(Ipv4Addr::LOCALHOST.into()),
        IpAddr::V6(ip) if ip.is_unspecified() => addr.set_ip(Ipv6Addr::LOCALHOST.into()),
        _ => {}
    }
    // With a public URL on another host the page is still served from the root here.
    let path = if public_url.starts_with('/') {
        public_url
    } else {
        "/"
    };
    format!("http://{addr}{path}")
}

/// Opens `url` on a thread of its own, since a text browser in `$BROWSER` blocks until it exits.
fn open_browser(url: String, out: &Out) {
    let warn = {
        let out = out.clone();
        move |url: &str, error: &dyn std::fmt::Display| {
            out.warning(&format!("cannot open {url} in a browser: {error}"));
        }
    };
    let opened = std::thread::Builder::new().spawn({
        let (url, warn) = (url.clone(), warn.clone());
        move || {
            if let Err(error) = webbrowser::open(&url) {
                warn(&url, &error);
            }
        }
    });
    if let Err(error) = opened {
        warn(&url, &error);
    }
}

/// What `trug serve` set up from at start and can't change while it runs.
struct Fixed {
    /// Trug.toml as read at start, `--dist` applied.
    config: trug::config::Config,
    /// Whether `--dist` was given, so `[build] dist` doesn't matter.
    dist_flag: bool,
    public_url: String,
}

impl Fixed {
    /// The Trug.toml keys in `now` that differ from the ones the server started with.
    fn changed(&self, now: &trug::config::Config, root: &std::path::Path) -> Vec<&'static str> {
        let start = &self.config;
        let mut changed = Vec::new();
        if start.serve != now.serve {
            changed.push("[serve]");
        }
        if start.proxy != now.proxy {
            changed.push("[[proxy]]");
        }
        if start.watch.debounce_ms != now.watch.debounce_ms {
            changed.push("[watch] debounce_ms");
        }
        if !self.dist_flag && start.paths(root).dist != now.paths(root).dist {
            changed.push("[build] dist");
        }
        changed
    }
}

/// What `[watch]` and `--ignore` make the watcher watch and ignore.
struct WatchSettings {
    root: PathBuf,
    dist: PathBuf,
    /// Never watched: dist, target dirs, `.git`.
    ignored: Vec<PathBuf>,
    /// `--ignore`.
    flags: Vec<String>,
}

impl WatchSettings {
    fn roots(&self, watch: &trug::config::Watch) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = match &watch.watch {
            Some(list) => list.iter().map(|p| self.root.join(p)).collect(),
            None => vec![self.root.clone()],
        };
        roots.sort();
        roots.dedup();
        roots
    }

    /// `[watch] ignore` and `--ignore`, the always-ignored directories and the hooks'
    /// declared outputs.
    fn ignore(
        &self,
        fs: &Filesystem,
        watch: &trug::config::Watch,
        hooks: &[trug::config::Hook],
    ) -> Result<trug::watch::Ignore, trug::watch::Error> {
        let mut patterns = watch.ignore.clone();
        patterns.extend(self.flags.iter().cloned());
        let mut ignored = self.ignored.clone();
        ignored.extend(trug::hooks::all_outputs(hooks, &self.root));
        Ok(
            trug::watch::Ignore::new(&self.root, &patterns, ignored, Some(&self.dist))?
                .with_gitignore(fs, watch.gitignore.unwrap_or(true)),
        )
    }
}

/// What `trug serve` does after a change.
#[derive(Debug, PartialEq)]
enum Rebuild {
    /// Runs the steps that are dirty.
    Dirty,
    /// Runs every step: something no step reads changed under an explicit `[watch] watch`
    /// path or a path module's directory, or a hook without `inputs` is configured; each may
    /// stand for inputs trug can't see.
    Full,
    /// Builds nothing: no step reads any of these.
    Nothing(Vec<PathBuf>),
}

/// Decides what a change to `changed` (relative to `root`, or absolute) rebuilds. `full`
/// holds the absolute paths under which an unread change runs every step: the explicit
/// `[watch] watch` paths and path modules' directories. `reads` is whether a step reads an
/// absolute path. `hooks` is whether a hook without `inputs` is configured, which makes any
/// unread change a full rebuild. A path that is gone and that no step read changes nothing.
fn rebuild_for(
    fs: &Filesystem,
    changed: &[PathBuf],
    root: &std::path::Path,
    full: &[PathBuf],
    hooks: bool,
    reads: impl Fn(&std::path::Path) -> bool,
) -> Rebuild {
    if changed.is_empty() {
        return Rebuild::Dirty;
    }
    let (mut dirty, mut everything) = (false, false);
    let mut unread = Vec::new();
    for path in changed {
        let absolute = trug::inputs::normalize(&root.join(path));
        if reads(&absolute) {
            dirty = true;
        } else if fs.exists(&absolute) && (hooks || full.iter().any(|r| absolute.starts_with(r))) {
            everything = true;
        } else {
            unread.push(path.clone());
        }
    }
    if everything {
        Rebuild::Full
    } else if dirty {
        Rebuild::Dirty
    } else {
        Rebuild::Nothing(unread)
    }
}

/// The watcher before the first build, which keeps what changes until [`start_watch`].
struct Watching {
    settings: WatchSettings,
    /// The `[watch]` and `[[hooks]]` it was set up from.
    watch: trug::config::Watch,
    hooks: Vec<trug::config::Hook>,
    roots: Vec<PathBuf>,
    handle: trug::watch::WatchHandle,
    prepared: trug::watch::Prepared,
}

impl Watching {
    fn new(
        request: &trug::build::BuildRequest,
        flags: Vec<String>,
        out: &Out,
    ) -> Result<Self, trug::watch::Error> {
        let fs = &request.fs.clone();
        let root = &request.root;
        let config = &request.config;
        let dist = config.paths(root).dist;
        let settings = WatchSettings {
            root: root.clone(),
            ignored: vec![
                dist.clone(),
                trug::dist::real(fs, &dist),
                root.join("target"),
                root.join(".git"),
                trug::modules::target_dir(root, &request.query),
            ],
            dist,
            flags,
        };
        let roots = settings.roots(&config.watch);
        let handle = trug::watch::WatchHandle::default();
        let prepared = trug::watch::Prepared::new(trug::watch::WatchRequest {
            paths: roots.clone(),
            ignore: settings.ignore(fs, &config.watch, &config.hooks)?,
            debounce: config.watch.debounce_ms.map_or(
                trug::watch::DEFAULT_DEBOUNCE,
                std::time::Duration::from_millis,
            ),
            reporter: out.reporter(),
            handle: handle.clone(),
            stop: request.query.stop.clone(),
        })?;
        Ok(Self {
            settings,
            watch: config.watch.clone(),
            hooks: config.hooks.clone(),
            roots,
            handle,
            prepared,
        })
    }
}

/// Starts rebuilding on changes; returns the watcher and the paths it watches.
fn start_watch(
    watching: Watching,
    mut pipeline: trug::build::Pipeline,
    fixed: Fixed,
    observed: &trug::Inputs,
    metadata: Option<Arc<cargo_metadata::Metadata>>,
    site: trug::serve::Site,
    out: Out,
) -> Result<(trug::watch::Watcher, Vec<PathBuf>), Box<dyn std::error::Error>> {
    let Watching {
        mut settings,
        watch: mut applied,
        hooks: mut applied_hooks,
        roots: mut watch,
        handle,
        prepared,
    } = watching;
    let request = pipeline.request().clone();
    let root = request.root.clone();
    // The first build's metadata, or our own when it failed or had no Rust app.
    let target = match metadata {
        Some(metadata) => Some(metadata.target_directory.clone()),
        None => request.query.metadata().ok().map(|m| m.target_directory),
    };
    if let Some(target) = target.map(|target| target.into_std_path_buf())
        && !settings.ignored.contains(&target)
    {
        settings.ignored.push(target);
        handle.set_ignore(settings.ignore(&request.fs, &applied, &applied_hooks)?);
    }
    let file = pipeline.config_read_path().map_or_else(
        || trug::config::FILE_NAME.to_owned(),
        |path| shown_path(&settings.root, path),
    );
    let ignore = settings.ignore(&request.fs, &applied, &applied_hooks)?;
    for warning in trug::watch::lint(&applied, &settings.root, &ignore) {
        out.warning(&format!("{file}: {warning}"));
    }
    // Trug.lock pins the modules, which may read what they are granted, whether or not they
    // have run yet; declared hooks' inputs may appear under their globs' bases; the rest is
    // what the last build's steps read.
    let lock = root.join(trug::modules::LOCK_FILE);
    let fs = request.fs.clone();
    let fixed_paths = move |config: &trug::config::Config| {
        let mut paths = vec![lock.clone()];
        paths.extend(trug::modules::step::grant_paths(
            &fs,
            &config.modules,
            &root,
        ));
        paths.extend(trug::hooks::watch_paths(&config.hooks, &root));
        paths
    };
    watch.extend(handle.add(&fixed_paths(&request.config)));
    // Files a step would read if they were there are many, and rarely are.
    let observed = handle.add_inputs(observed).into_iter();
    watch.extend(observed.filter(|path| request.fs.exists(path)));
    // Those the first build wrote itself, when they weren't there.
    let is_lock =
        |path: &PathBuf| path.ends_with("Cargo.lock") || path.ends_with(trug::modules::LOCK_FILE);
    let mut stale = pipeline.stale();
    stale.retain(|path| !is_lock(path));
    prepared.built(&request.fs, stale);
    let watcher = prepared.run(
        {
            let handle = handle.clone();
            let mut warned: Vec<String> = Vec::new();
            let mut url_changed = false;
            move |changed: &[PathBuf]| {
                let config = &pipeline.request().config;
                // No step reads a path module's sources: its build is cargo's to decide.
                let sources = config.modules.iter().filter_map(|m| m.path.as_ref());
                let full: Vec<_> = config
                    .watch
                    .watch
                    .iter()
                    .flatten()
                    .chain(sources)
                    .map(|path| trug::inputs::normalize(&settings.root.join(path)))
                    .collect();
                let rebuild = rebuild_for(
                    &pipeline.request().fs,
                    changed,
                    &settings.root,
                    &full,
                    config.hooks.iter().any(|hook| !hook.declared()),
                    |path| pipeline.reads(path),
                );
                match rebuild {
                    Rebuild::Nothing(unread) => {
                        out.unread(&unread);
                        return Ok(false);
                    }
                    Rebuild::Full => pipeline.forget(),
                    Rebuild::Dirty => {}
                }
                let building = out.build(Some(changed));
                let result = pipeline.build();
                if let Some(read) = pipeline.config_read() {
                    let file = pipeline.config_read_path().map_or_else(
                        || trug::config::FILE_NAME.to_owned(),
                        |path| shown_path(&settings.root, path),
                    );
                    let outputs = |hooks: &[trug::config::Hook]| {
                        trug::hooks::all_outputs(hooks, &settings.root)
                    };
                    if read.watch.watch != applied.watch
                        || read.watch.ignore != applied.ignore
                        || read.watch.gitignore != applied.gitignore
                        || outputs(&read.hooks) != outputs(&applied_hooks)
                    {
                        match settings.ignore(&pipeline.request().fs, &read.watch, &read.hooks) {
                            Ok(ignore) => {
                                handle.set(&settings.roots(&read.watch), ignore);
                                applied = read.watch.clone();
                                applied_hooks = read.hooks.clone();
                            }
                            Err(error) => out.warning(&format!("{file}: {error}")),
                        }
                    }
                    if let Ok(report) = &result {
                        url_changed = report.public_url != fixed.public_url;
                    }
                    let mut restart: Vec<String> = fixed
                        .changed(read, &settings.root)
                        .into_iter()
                        .map(|key| format!("`{key}` changed in {file}"))
                        .collect();
                    if url_changed {
                        restart.push("the public URL changed".to_owned());
                    }
                    for line in restart.iter().filter(|line| !warned.contains(line)) {
                        out.warning(&format!("{line}; restart trug serve to apply"));
                    }
                    warned = restart;
                }
                handle.add(&fixed_paths(&pipeline.request().config));
                match result {
                    Ok(report) => {
                        handle.add_inputs(&report.inputs);
                        // Only a build which went well replaced what is served.
                        let pages = site.notify_reload();
                        building.ok(&report, request.release, Some(pages));
                        Ok(true)
                    }
                    Err(error) => {
                        handle.add_inputs(error.inputs());
                        site.notify_error(&error.detail());
                        building.failed(&error);
                        Err(error)
                    }
                }
            }
        },
        || {},
    )?;
    Ok((watcher, watch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_watch_paths_and_hooks_rebuild_what_no_step_reads() {
        let fs = &crate::testing::memory();
        let root = crate::testing::temp(fs, "rebuild-for");
        fs.create_dir_all(root.join("tools")).unwrap();
        for file in ["notes.md", "style.scss", "tools/gen.py"] {
            fs.write(root.join(file), "").unwrap();
        }
        let style = root.join("style.scss");
        let reads = |path: &std::path::Path| path == style;
        let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
        let decide = |changed: &[&str], full: &[PathBuf], hooks| {
            rebuild_for(fs, &paths(changed), &root, full, hooks, reads)
        };

        // The default: only what a step reads builds.
        assert_eq!(
            decide(&["notes.md", "gone.md"], &[], false),
            Rebuild::Nothing(paths(&["notes.md", "gone.md"]))
        );
        assert_eq!(
            decide(&["notes.md", "style.scss"], &[], false),
            Rebuild::Dirty
        );
        // An explicit `[watch] watch` path (or a path module's directory), written as Trug.toml
        // has it, rebuilds everything.
        let explicit = [trug::inputs::normalize(&root.join("./tools/../tools"))];
        assert_eq!(decide(&["tools/gen.py"], &explicit, false), Rebuild::Full);
        assert_eq!(
            decide(&["notes.md"], &explicit, false),
            Rebuild::Nothing(paths(&["notes.md"]))
        );
        // A path that is gone and unread changes nothing, even under an explicit path.
        assert_eq!(
            decide(&["tools/old.py"], &explicit, false),
            Rebuild::Nothing(paths(&["tools/old.py"]))
        );
        // Hooks without `inputs` are the catch-all.
        assert_eq!(decide(&["notes.md"], &[], true), Rebuild::Full);
    }

    #[cfg(unix)]
    #[test]
    fn a_project_has_one_root_however_its_config_is_named() {
        let fs = &crate::testing::memory();
        let top = crate::testing::temp(fs, "root");
        fs.create_dir_all(top.join("app")).unwrap();
        fs.create_dir_all(top.join("deep/sibling")).unwrap();
        fs.write(top.join("app/Trug.toml"), "").unwrap();
        fs.symlink(top.join("app"), top.join("link")).unwrap();
        fs.symlink(top.join("deep/sibling"), top.join("inner"))
            .unwrap();
        let app = fs.canonicalize(top.join("app")).unwrap();
        for path in [
            "app/Trug.toml",
            "deep/../app/./Trug.toml",
            "link/Trug.toml",
            // As the file system reads it: above what the link points at.
            "inner/../../app/Trug.toml",
        ] {
            let (_, root) = load_config(fs, Some(top.join(path)), None, |_| {}).unwrap();
            assert_eq!(root.as_os_str(), app.as_os_str(), "{path}");
        }
        let dist = Some(top.join("deep/../out"));
        let (config, _) = load_config(fs, Some(top.join("app/Trug.toml")), dist, |_| {}).unwrap();
        assert_eq!(config.build.dist, Some(top.join("out")));
    }

    #[test]
    fn fixed_settings_name_what_changed() {
        let root = std::path::Path::new("/app");
        let start = trug::config::Config::parse("[watch]\nwatch = [\"src\"]\n").unwrap();
        let fixed = |dist_flag| Fixed {
            config: start.clone(),
            dist_flag,
            public_url: "/".into(),
        };
        let live = trug::config::Config::parse("[watch]\nignore = [\"*.log\"]\n").unwrap();
        assert!(fixed(false).changed(&live, root).is_empty());
        let now = trug::config::Config::parse(
            "[serve]\nport = 1\n[[proxy]]\nbackend = \"http://b\"\n\
             [watch]\ndebounce_ms = 5\n[build]\ntarget = \"web/index.html\"\n",
        )
        .unwrap();
        assert_eq!(
            fixed(false).changed(&now, root),
            [
                "[serve]",
                "[[proxy]]",
                "[watch] debounce_ms",
                "[build] dist"
            ]
        );
        assert_eq!(
            fixed(true).changed(&now, root),
            ["[serve]", "[[proxy]]", "[watch] debounce_ms"]
        );
    }

    #[test]
    fn serve_ignore_is_repeatable() {
        let cli = Cli::try_parse_from(["trug", "serve", "--ignore", "a/**", "--ignore", "*.wgsl"])
            .unwrap();
        let Command::Serve { ignore, .. } = cli.command else {
            panic!("expected serve");
        };
        assert_eq!(ignore, ["a/**", "*.wgsl"]);
    }

    #[test]
    fn browser_url_is_reachable() {
        let url = |addr: &str, public_url| browser_url(addr.parse().unwrap(), public_url);
        assert_eq!(url("127.0.0.1:8080", "/"), "http://127.0.0.1:8080/");
        assert_eq!(url("192.168.1.2:80", "/app/"), "http://192.168.1.2:80/app/");
        assert_eq!(url("0.0.0.0:3000", "/"), "http://127.0.0.1:3000/");
        assert_eq!(url("[::]:3000", "/app/"), "http://[::1]:3000/app/");
        assert_eq!(
            url("127.0.0.1:8080", "https://example.com/app/"),
            "http://127.0.0.1:8080/"
        );
    }

    #[test]
    fn clean_manifest_path_needs_cargo() {
        assert!(Cli::try_parse_from(["trug", "clean", "--manifest-path", "a"]).is_err());
        assert!(Cli::try_parse_from(["trug", "clean", "--cargo", "--tools", "-d", "out"]).is_ok());
    }

    #[test]
    fn modules_update_takes_a_package() {
        let cli = Cli::try_parse_from(["trug", "modules", "update", "a-mod", "--offline"]).unwrap();
        let Command::Modules {
            command: ModulesCommand::Update {
                package, offline, ..
            },
        } = cli.command
        else {
            panic!("expected modules update");
        };
        assert_eq!(package.as_deref(), Some("a-mod"));
        assert!(offline);
        assert!(Cli::try_parse_from(["trug", "modules", "update"]).is_ok());
        assert!(Cli::try_parse_from(["trug", "build", "--locked"]).is_ok());
    }

    #[test]
    fn output_flags_are_global() {
        let cli = Cli::try_parse_from(["trug", "build", "-v", "--color", "never"]).unwrap();
        assert!(cli.flags.verbose && !cli.flags.quiet);
        assert_eq!(cli.flags.color, Some(fanfare::ColorChoice::Never));
        let cli = Cli::try_parse_from(["trug", "-q", "serve", "--plain"]).unwrap();
        assert!(cli.flags.quiet && cli.flags.plain);
    }
}
