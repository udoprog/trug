//! What `--message-format json` shows of a command, and how every command's children write to
//! stderr.

use std::io::Write;
use std::num::NonZero;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use fanfare::{App, Stream};
use trug::build::{OutputKind, Report, StepId};
use trug::{Event, Reporter};

use terrarium_core::Filesystem;

use crate::json::{Json, Message, Proxy};

/// Files and directories larger than this are not gzipped for the summary.
const GZIP_LIMIT: u64 = 64 << 20;

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub color: bool,
    pub quiet: bool,
    pub verbose: bool,
}

impl Options {
    /// Options for stderr, coloured when trug's own output there is.
    pub fn stderr(flags: &fanfare::Flags) -> Self {
        let app = App::builder("trug").flags(flags.clone());
        Self {
            color: app.is_colored(Stream::Stderr),
            quiet: flags.quiet,
            verbose: flags.verbose || flags.debug || flags.trace,
        }
    }
}

/// `--message-format json`: each message a line on stdout.
pub struct Term {
    options: Options,
    json: Json,
}

impl Term {
    /// `options` say how children (cargo) colour their output.
    pub fn new(json: Json, options: Options) -> Arc<Self> {
        Arc::new(Self { options, json })
    }

    /// The leading `trug_version` message.
    pub fn hello(&self, command: &str) {
        self.json.send(&Message::TrugVersion {
            format: crate::json::FORMAT,
            version: env!("CARGO_PKG_VERSION"),
            command,
        });
    }

    /// The error a command ends with.
    pub fn failed(&self, error: &str) {
        self.json.failed(error);
    }

    /// One of `trug check`'s findings.
    pub fn finding(&self, text: &str) {
        self.json.send(&Message::Finding { message: text });
    }

    /// `trug check` passed over `classes` classes; `text` says what it checked.
    pub fn checked(&self, classes: usize, text: &str) {
        self.json.send(&Message::CheckFinished {
            success: true,
            classes: classes as u64,
            message: text,
        });
    }

    pub fn reporter(self: &Arc<Self>) -> Reporter {
        let term = self.clone();
        Reporter::new(move |event| term.json.event(event)).cargo_total()
    }

    pub fn options(&self) -> Options {
        self.options
    }

    pub fn warning(&self, text: &str) {
        self.json.event(&Event::Warning(text));
    }

    pub fn finished(&self, report: &Report, release: bool, took: Duration) {
        self.json.finished(report, release, took);
    }

    /// Where `trug serve` listens, what it proxies (mount and backend) and the paths it
    /// watches.
    pub fn banner(&self, urls: &[String], proxies: &[(String, String)], watching: &[String]) {
        self.json.send(&Message::Serving {
            urls,
            proxies: proxies
                .iter()
                .map(|(mount, backend)| Proxy {
                    mount: mount.clone(),
                    backend: backend.clone(),
                })
                .collect(),
            watching,
        });
    }

    /// After changes no build step reads: nothing is built.
    pub fn unread(&self, paths: &[std::path::PathBuf]) {
        self.json.send(&Message::Skipped {
            paths: paths.iter().map(|p| p.display().to_string()).collect(),
        });
    }

    /// After a good rebuild: how many connected pages were told to reload.
    pub fn reloaded(&self, pages: usize) {
        self.json.send(&Message::Reloaded {
            pages: pages as u64,
        });
    }

    /// After `trug serve`'s first build failed.
    pub fn first_build_failed(&self, error: &str) {
        self.json.failed(error);
    }
}

/// The reused steps by kind, as `metadata, 2 styles, cargo`.
pub(crate) fn reused(steps: &[StepId]) -> String {
    let mut kinds: Vec<(&str, &str, usize)> = Vec::new();
    for step in steps {
        let (one, many) = match step {
            StepId::Hooks => ("hooks", "hooks"),
            StepId::Metadata => ("metadata", "metadata"),
            StepId::Style(_) => ("style", "styles"),
            StepId::Module(_) => ("modules", "modules"),
            StepId::Static(_) => ("static", "statics"),
            StepId::Cargo => ("cargo", "cargo"),
            StepId::Bindgen => ("wasm-bindgen", "wasm-bindgen"),
            StepId::WasmOpt => ("wasm-opt", "wasm-opt"),
            StepId::Output => ("output", "output"),
        };
        match kinds.iter_mut().find(|(kind, ..)| *kind == one) {
            Some((.., count)) => *count = count.saturating_add(1),
            None => kinds.push((one, many, 1)),
        }
    }
    kinds
        .into_iter()
        .map(|(one, many, count)| match count {
            1 => one.to_owned(),
            _ if one == many => one.to_owned(),
            n => format!("{n} {many}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The gzipped size of each of `report`'s files, gzipped in parallel.
pub(crate) fn gzip_sizes(fs: &Filesystem, report: &Report) -> Vec<Option<u64>> {
    let threads = std::thread::available_parallelism().map_or(1, NonZero::get);
    gzip_sizes_on(fs, threads, report)
}

/// [`gzip_sizes`] on this thread and as many others, up to `threads`, as can be started.
fn gzip_sizes_on(fs: &Filesystem, threads: usize, report: &Report) -> Vec<Option<u64>> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut sizes = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(file) = report.files.get(index) else {
                return sizes;
            };
            sizes.push((
                index,
                gzip_size(fs, &report.dist.join(&file.path), file.size),
            ));
        }
    };
    let mut sizes = vec![None; report.files.len()];
    std::thread::scope(|scope| {
        let others = (1..threads.min(report.files.len()))
            .map_while(|_| std::thread::Builder::new().spawn_scoped(scope, work).ok());
        let others: Vec<_> = others.collect();
        let others = std::iter::once(work()).chain(
            others
                .into_iter()
                .map(|thread| thread.join().unwrap_or_default()),
        );
        for (index, size) in others.flatten() {
            if let Some(slot) = sizes.get_mut(index) {
                *slot = size;
            }
        }
    });
    sizes
}

pub(crate) fn kind(kind: OutputKind) -> &'static str {
    match kind {
        OutputKind::Html => "html",
        OutputKind::Wasm => "wasm",
        OutputKind::Js => "js",
        OutputKind::Style => "css",
        OutputKind::Icon => "icon",
        OutputKind::Assets(_) => "assets",
        OutputKind::File => "file",
        OutputKind::Module => "module",
    }
}

/// The gzipped size of the file at `path`, or of each file below it summed.
fn gzip_size(fs: &Filesystem, path: &Path, size: u64) -> Option<u64> {
    if size > GZIP_LIMIT {
        return None;
    }
    if fs.is_dir(path) {
        let mut total = 0;
        for entry in fs.read_dir(path).ok()? {
            let entry = entry.ok()?;
            let len = entry.metadata().ok()?.len();
            total = gzip_size(fs, &entry.path(), len)?.saturating_add(total);
        }
        return Some(total);
    }
    let bytes = fs.read(path).ok()?;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&bytes).ok()?;
    Some(encoder.finish().ok()?.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fanfare::ColorChoice;

    const FLAG: &str = "TRUG_TEST_COLOR_FLAG";

    /// Not a test: what the one below runs, for an environment of its own.
    #[test]
    #[ignore]
    fn show_color() {
        let mut flags = fanfare::Flags::default();
        flags.color = std::env::var(FLAG).ok().map(|flag| match flag.as_str() {
            "always" => ColorChoice::Always,
            "never" => ColorChoice::Never,
            _ => ColorChoice::Auto,
        });
        println!("color: {}", Options::stderr(&flags).color);
    }

    #[test]
    fn children_are_coloured_as_trug_is() {
        let cases: [(&[(&str, &str)], bool); 11] = [
            // Its stderr is no terminal.
            (&[], false),
            (&[("TRUG_COLOR", "always")], true),
            (&[("TRUG_COLOR", "always"), ("NO_COLOR", "1")], true),
            (&[("TRUG_COLOR", "never"), ("FORCE_COLOR", "1")], false),
            (&[("FORCE_COLOR", "1")], true),
            (&[("FORCE_COLOR", "0")], false),
            (&[("CLICOLOR_FORCE", "1"), ("TERM", "dumb")], true),
            (&[("NO_COLOR", "1"), ("FORCE_COLOR", "1")], false),
            (&[(FLAG, "always"), ("TRUG_COLOR", "never")], true),
            (&[(FLAG, "never"), ("TRUG_COLOR", "always")], false),
            (&[(FLAG, "always"), ("NO_COLOR", "1")], true),
        ];
        for (vars, expected) in cases {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command.args([
                "--exact",
                "term::tests::show_color",
                "--ignored",
                "--nocapture",
            ]);
            for name in [
                "TRUG_COLOR",
                "NO_COLOR",
                "FORCE_COLOR",
                "CLICOLOR_FORCE",
                "TERM",
            ] {
                command.env_remove(name);
            }
            let output = command.envs(vars.iter().copied()).output().unwrap();
            let shown = String::from_utf8_lossy(&output.stdout);
            assert!(
                shown.contains(&format!("color: {expected}")),
                "{vars:?}: {shown}"
            );
        }
    }

    #[test]
    fn files_are_gzipped_on_any_number_of_threads() {
        let fs = &crate::testing::memory();
        let dist = crate::testing::temp(fs, "gzip");
        fs.create_dir_all(dist.join("assets")).unwrap();
        fs.write(dist.join("assets/a"), "a").unwrap();
        let file = |path: &str, size| trug::build::Output {
            path: path.into(),
            kind: OutputKind::File,
            size,
        };
        let mut files = vec![
            file("assets", 1),
            file("missing", 1),
            file("0", GZIP_LIMIT + 1),
        ];
        let mut expected = vec![Some(21), None, None];
        for n in 0..40 {
            let name = n.to_string();
            fs.write(dist.join(&name), "").unwrap();
            files.push(file(&name, 0));
            expected.push(Some(20));
        }
        let report = Report {
            dist: dist.clone(),
            files,
            ..Report::default()
        };
        for threads in [0, 1, 3, 100] {
            assert_eq!(gzip_sizes_on(fs, threads, &report), expected, "{threads}");
        }
        assert_eq!(gzip_sizes(fs, &report), expected);
    }

    #[test]
    fn reused_steps_are_counted_by_kind() {
        let steps = [
            StepId::Metadata,
            StepId::Style(0),
            StepId::Style(2),
            StepId::Module(0),
            StepId::Static(1),
            StepId::Cargo,
            StepId::Bindgen,
        ];
        assert_eq!(
            reused(&steps),
            "metadata, 2 styles, modules, static, cargo, wasm-bindgen"
        );
    }
}
