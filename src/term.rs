//! How the CLI shows a build: a line per finished step, a live status line on a TTY, warnings,
//! errors and the summary.

use std::fmt::Write as _;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use trug::build::{OutputKind, Report, StepId, WasmOpt};
use trug::{Event, Reporter};

use crate::json::{Json, Message, Proxy};

/// Directories larger than this are not gzipped for the summary.
const GZIP_LIMIT: u64 = 64 << 20;
const TICK: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Color {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub color: bool,
    /// Draw a status line for the running step; needs a terminal.
    pub live: bool,
    pub quiet: bool,
    pub verbose: bool,
}

impl Options {
    /// Options for stderr: colour and the status line follow whether it is a terminal, and
    /// `NO_COLOR` turns colour off under `auto`.
    pub fn stderr(color: Color, quiet: bool, verbose: bool) -> Self {
        let tty = io::stderr().is_terminal();
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        Self {
            color: match color {
                Color::Auto => tty && !no_color,
                Color::Always => true,
                Color::Never => false,
            },
            live: tty,
            quiet,
            verbose,
        }
    }
}

#[derive(Clone, Copy)]
enum Style {
    Green,
    Cyan,
    Yellow,
    Red,
    Dim,
}

impl Style {
    fn code(self) -> &'static str {
        match self {
            Style::Green => "\x1b[1;32m",
            Style::Cyan => "\x1b[1;36m",
            Style::Yellow => "\x1b[1;33m",
            Style::Red => "\x1b[1;31m",
            Style::Dim => "\x1b[2m",
        }
    }
}

struct Live {
    verb: &'static str,
    label: String,
    /// What to show instead of the elapsed time, such as download progress.
    detail: Option<String>,
    start: Instant,
}

struct State {
    out: Box<dyn Write + Send>,
    live: Option<Live>,
    /// Bumped whenever `live` changes, so a ticker knows its step is over.
    generation: u64,
    drawn: bool,
    /// When a proxy warning last printed, and how many were held back since.
    proxy: Option<(Instant, u32)>,
    /// `trug serve`'s first build failed and none has succeeded since: nothing is served.
    unbuilt: bool,
}

pub struct Term {
    options: Options,
    state: Mutex<State>,
    /// `--message-format json`: every message goes here, and nothing is written to `out`.
    json: Option<Json>,
}

impl Term {
    pub fn new(out: Box<dyn Write + Send>, options: Options) -> Arc<Self> {
        Self::with(out, options, None)
    }

    fn with(out: Box<dyn Write + Send>, options: Options, json: Option<Json>) -> Arc<Self> {
        Arc::new(Self {
            options,
            state: Mutex::new(State {
                out,
                live: None,
                generation: 0,
                drawn: false,
                proxy: None,
                unbuilt: false,
            }),
            json,
        })
    }

    /// A term that writes JSON lines to `json` instead of text; `options` still say how
    /// children (cargo) colour their output.
    pub fn json(json: Json, options: Options) -> Arc<Self> {
        Self::with(Box::new(io::sink()), options, Some(json))
    }

    pub fn is_json(&self) -> bool {
        self.json.is_some()
    }

    /// The leading `trug_version` message under JSON; nothing for a person.
    pub fn hello(&self, command: &str) {
        if let Some(json) = &self.json {
            json.send(&Message::TrugVersion {
                format: crate::json::FORMAT,
                version: env!("CARGO_PKG_VERSION"),
                command,
            });
        }
    }

    /// The error a command ends with.
    pub fn failed(&self, error: &str) {
        match &self.json {
            Some(json) => json.failed(error),
            None => self.error(error),
        }
    }

    /// One of `trug check`'s findings.
    pub fn finding(&self, text: &str) {
        match &self.json {
            Some(json) => json.send(&Message::Finding { message: text }),
            None => self.error(text),
        }
    }

    /// `trug check` passed over `classes` classes; `text` says what it checked.
    pub fn checked(&self, classes: usize, text: &str) {
        match &self.json {
            Some(json) => json.send(&Message::CheckFinished {
                success: true,
                classes: classes as u64,
                message: text,
            }),
            None => self.status("Checked", text),
        }
    }

    pub fn reporter(self: &Arc<Self>) -> Reporter {
        let term = self.clone();
        let reporter = Reporter::new(move |event| term.event(event));
        if self.json.is_some() {
            reporter.cargo_total()
        } else {
            reporter
        }
    }

    pub fn options(&self) -> Options {
        self.options
    }

    fn paint(&self, style: Style, text: &str) -> String {
        if self.options.color {
            format!("{}{text}\x1b[0m", style.code())
        } else {
            text.to_owned()
        }
    }

    /// Writes `text` as whole lines, clearing the status line first.
    fn write(&self, text: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.drawn {
            let _ = state.out.write_all(b"\r\x1b[2K");
            state.drawn = false;
        }
        let _ = writeln!(state.out, "{text}");
        let _ = state.out.flush();
    }

    /// A cargo-style line: the verb right-aligned in colour, then `text`.
    pub fn status(&self, verb: &str, text: &str) {
        if !self.options.quiet && self.json.is_none() {
            self.write(&self.status_line(verb, Style::Green, text));
        }
    }

    fn status_line(&self, verb: &str, style: Style, text: &str) -> String {
        format!("{} {text}", self.paint(style, &format!("{verb:>12}")))
    }

    pub fn warning(&self, text: &str) {
        if let Some(json) = &self.json {
            json.event(&Event::Warning(text));
            return;
        }
        self.write(&format!("{} {text}", self.paint(Style::Yellow, "warning:")));
    }

    pub fn error(&self, text: &str) {
        if let Some(json) = &self.json {
            json.send(&Message::Error { message: text });
            return;
        }
        self.write(&format!("{} {text}", self.paint(Style::Red, "error:")));
    }

    fn event(self: &Arc<Self>, event: &Event<'_>) {
        if let Some(json) = &self.json {
            json.event(event);
            return;
        }
        let quiet = self.options.quiet;
        match *event {
            Event::StepStarted { step, child_output } => {
                let (verb, label) = words(step);
                self.set_live(
                    (!quiet && !child_output && self.options.live).then(|| Live {
                        verb,
                        label: label.to_owned(),
                        detail: None,
                        start: Instant::now(),
                    }),
                );
            }
            Event::StepFinished { step, took } => {
                self.set_live(None);
                let (verb, label) = words(step);
                self.status(verb, &self.step_text(label, took));
            }
            Event::StepFailed { step, took } => {
                self.set_live(None);
                let (_, label) = words(step);
                let line = self.status_line("Failed", Style::Red, &self.step_text(label, took));
                self.write(&line);
            }
            Event::Command(line) if self.options.verbose => {
                let line = self.status_line("Running", Style::Dim, &format!("`{line}`"));
                self.write(&line);
            }
            Event::Tool { name, path } if self.options.verbose => {
                self.status("Using", &format!("{name} ({})", path.display()));
            }
            Event::Downloading { name, version } if !quiet && self.options.live => {
                self.set_live(Some(Live {
                    verb: "Downloading",
                    label: format!("{name} {version}"),
                    detail: None,
                    start: Instant::now(),
                }));
            }
            Event::DownloadProgress { done, total, .. } => {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(live) = &mut state.live
                    && live.verb == "Downloading"
                {
                    live.detail = Some(match total {
                        Some(total) if total > 0 => {
                            format!(
                                "{} / {} ({}%)",
                                size(done),
                                size(total),
                                done.saturating_mul(100).checked_div(total).unwrap_or(0)
                            )
                        }
                        _ => size(done),
                    });
                }
            }
            Event::DownloadFailed { .. } => self.set_live(None),
            Event::Downloading { name, version } if !quiet => {
                let line =
                    self.status_line("Downloading", Style::Cyan, &format!("{name} {version}"));
                self.write(&line);
            }
            Event::Downloaded { name, version } => {
                self.set_live(None);
                self.status("Downloaded", &format!("{name} {version}"));
            }
            Event::Installing { name, version } => {
                // cargo install writes to the terminal from here on.
                self.set_live(None);
                if !quiet {
                    let line = self.status_line(
                        "Installing",
                        Style::Cyan,
                        &format!("{name} {version} with cargo install"),
                    );
                    self.write(&line);
                }
            }
            Event::Warning(text) => self.warning(strip_prefix(text, "WARNING: ")),
            Event::Info(text) if !quiet => {
                let line = format!("{} {text}", self.paint(Style::Cyan, "info:"));
                self.write(&line);
            }
            Event::Debug(text) if !quiet => {
                let line = format!("{} {text}", self.paint(Style::Cyan, "debug:"));
                self.write(&line);
            }
            Event::BuildFailed(error) => self.build_failed(error),
            Event::Changed(paths) => self.changed(paths),
            Event::ProxyError(error) => self.proxy_error(error),
            _ => {}
        }
    }

    /// Prints a proxy warning at most every few seconds, counting the ones held back.
    fn proxy_error(&self, error: &str) {
        let held = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match &mut state.proxy {
                Some((at, held)) if at.elapsed() < PROXY_WARNING_EVERY => {
                    *held = held.saturating_add(1);
                    return;
                }
                proxy => proxy
                    .replace((Instant::now(), 0))
                    .map_or(0, |(_, held)| held),
            }
        };
        match held {
            0 => self.warning(&format!("proxy: {error}")),
            n => self.warning(&format!("proxy: {error} ({n} similar held back)")),
        }
    }

    fn step_text(&self, label: &str, took: Duration) -> String {
        format!("{label:<12} {}", self.paint(Style::Dim, &seconds(took)))
    }

    fn set_live(self: &Arc<Self>, live: Option<Live>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.drawn {
            let _ = state.out.write_all(b"\r\x1b[2K");
            let _ = state.out.flush();
            state.drawn = false;
        }
        state.generation = state.generation.wrapping_add(1);
        let start = live.is_some();
        state.live = live;
        if start {
            let generation = state.generation;
            let term = self.clone();
            std::thread::spawn(move || term.tick(generation));
        }
    }

    /// Redraws the status line until its step is over.
    fn tick(&self, generation: u64) {
        loop {
            std::thread::sleep(TICK);
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.generation != generation {
                return;
            }
            let Some(live) = &state.live else {
                return;
            };
            let detail = live
                .detail
                .clone()
                .unwrap_or_else(|| format!("{:.1}s", live.start.elapsed().as_secs_f64()));
            let text =
                self.status_line(live.verb, Style::Cyan, &format!("{} {detail}", live.label));
            let _ = write!(state.out, "\r\x1b[2K{text}");
            let _ = state.out.flush();
            state.drawn = true;
        }
    }

    /// The `Finished` line, after a table of what the build wrote when `files`.
    pub fn finished(&self, report: &Report, release: bool, took: Duration, files: bool) {
        self.set_unbuilt(false);
        if let Some(json) = &self.json {
            json.finished(report, release, took);
            return;
        }
        if self.options.quiet {
            return;
        }
        if files {
            self.write(&self.summary(report));
        }
        if !report.reused.is_empty() {
            self.status("Reused", &reused(&report.reused));
        }
        let profile = if release { "release" } else { "dev" };
        self.status(
            "Finished",
            &format!(
                "{profile} build in {} into {}",
                seconds(took),
                report.dist.display()
            ),
        );
    }

    fn summary(&self, report: &Report) -> String {
        let width = report
            .files
            .iter()
            .map(|f| display_name(&f.path, f.kind).len())
            .max()
            .unwrap_or(0);
        let gzips = gzip_sizes(report);
        let mut out = String::new();
        for (file, gzip) in report.files.iter().zip(gzips) {
            let name = display_name(&file.path, file.kind);
            let gzip = gzip.map_or_else(|| "-".to_owned(), size);
            let mut line = format!(
                "{:>12} {name:<width$} {:>10}  {}",
                kind(file.kind),
                size(file.size),
                self.paint(Style::Dim, &format!("gzip {gzip:>10}")),
            );
            if let OutputKind::Assets(count) = file.kind {
                let plural = if count == 1 { "" } else { "s" };
                let _ = write!(line, "  {count} file{plural}");
            }
            let _ = writeln!(out, "{line}");
        }
        let wasm = report
            .files
            .iter()
            .find(|f| f.kind == OutputKind::Wasm)
            .map(|f| f.size);
        let opt = match (report.wasm_opt, report.wasm_unoptimized, wasm) {
            (WasmOpt::Ran | WasmOpt::Cached, Some(before), Some(after)) => {
                let cached = if report.wasm_opt == WasmOpt::Cached {
                    " (cached)"
                } else {
                    ""
                };
                format!("ran -Oz{cached}: {} to {}", size(before), size(after))
            }
            (WasmOpt::Ran, ..) => "ran -Oz".to_owned(),
            (WasmOpt::Cached, ..) => "ran -Oz (cached)".to_owned(),
            (WasmOpt::DevBuild, ..) => "skipped: dev build".to_owned(),
            (WasmOpt::Disabled, ..) => "skipped: [build] wasm_opt = false".to_owned(),
            (WasmOpt::Missing, ..) => "skipped: no wasm-opt found".to_owned(),
            (WasmOpt::NoApp, ..) => "skipped: no Rust app".to_owned(),
        };
        for stylesheet in &report.stylesheets {
            let pruned = match &stylesheet.pruned {
                Some(pruned) if pruned.rules > 0 || !pruned.classes.is_empty() => format!(
                    " (pruned {} {}, {} {}, {})",
                    pruned.classes.len(),
                    if pruned.classes.len() == 1 {
                        "class"
                    } else {
                        "classes"
                    },
                    pruned.rules,
                    if pruned.rules == 1 { "rule" } else { "rules" },
                    size(pruned.bytes)
                ),
                _ => String::new(),
            };
            let _ = writeln!(
                out,
                "{:>12} {} {}{pruned}",
                "stylesheet",
                stylesheet.source.display(),
                size(stylesheet.size)
            );
        }
        for module in &report.modules {
            let cached = if module.cached { ", output cached" } else { "" };
            let denied = match module.denied.len() {
                0 => String::new(),
                1 => ", 1 call denied".to_owned(),
                n => format!(", {n} calls denied"),
            };
            let _ = writeln!(
                out,
                "{:>12} {} ({}{cached}{denied})",
                "module", module.name, module.obtained
            );
        }
        let _ = write!(out, "{:>12} {opt}", "wasm-opt");
        out
    }
}

/// Files changed under watch are named, up to this many.
const CHANGED_SHOWN: usize = 3;

/// The first few of `paths`, then how many more there are.
fn shown(paths: &[std::path::PathBuf], show: impl Fn(&std::path::Path) -> String) -> String {
    let mut text = paths
        .iter()
        .take(CHANGED_SHOWN)
        .map(|p| show(p))
        .collect::<Vec<_>>()
        .join(", ");
    if paths.len() > CHANGED_SHOWN {
        let _ = write!(
            text,
            " and {} more",
            paths.len().saturating_sub(CHANGED_SHOWN)
        );
    }
    text
}
/// Watched paths listed in the serve banner.
const WATCHING_SHOWN: usize = 8;

/// What `trug serve` shows around builds.
impl Term {
    /// The lines `trug serve` starts with: where it listens, what it proxies (mount and
    /// backend) and the paths it watches.
    pub fn banner(&self, urls: &[String], proxies: &[(String, String)], watching: &[String]) {
        if let Some(json) = &self.json {
            json.send(&Message::Serving {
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
            return;
        }
        for url in urls {
            self.status("Serving", url);
        }
        for (mount, backend) in proxies {
            self.status("Proxying", &format!("{mount} -> {backend}"));
        }
        for (i, path) in watching.iter().take(WATCHING_SHOWN).enumerate() {
            self.status(if i == 0 { "Watching" } else { "" }, path);
        }
        if let Some(more) = watching
            .len()
            .checked_sub(WATCHING_SHOWN)
            .filter(|n| *n > 0)
        {
            self.status("", &format!("and {more} more"));
        }
    }

    fn changed(&self, paths: &[std::path::PathBuf]) {
        let mut text = shown(paths, |p| p.display().to_string());
        if text.is_empty() {
            text.push_str("after a change");
        }
        self.status("Rebuilding", &text);
    }

    /// After changes no build step reads: nothing is built.
    pub fn unread(&self, paths: &[std::path::PathBuf]) {
        if let Some(json) = &self.json {
            json.send(&Message::Skipped {
                paths: paths.iter().map(|p| p.display().to_string()).collect(),
            });
            return;
        }
        let text = shown(paths, |p| format!("`{}`", p.display()));
        self.status("Skipped", &format!("no step reads {text}"));
    }

    /// After a good rebuild: how many connected pages were told to reload.
    pub fn reloaded(&self, pages: usize) {
        if let Some(json) = &self.json {
            json.send(&Message::Reloaded {
                pages: pages as u64,
            });
            return;
        }
        let plural = if pages == 1 { "" } else { "s" };
        self.status("Reloaded", &format!("{pages} page{plural}"));
    }

    /// After `trug serve`'s first build failed: there is nothing to serve until a change
    /// rebuilds it.
    pub fn first_build_failed(&self, error: &str) {
        self.set_unbuilt(true);
        if let Some(json) = &self.json {
            json.failed(error);
            return;
        }
        self.build_failed(error);
    }

    fn build_failed(&self, error: &str) {
        self.error(error);
        if !self.options.quiet {
            let unbuilt = self.state.lock().unwrap_or_else(|e| e.into_inner()).unbuilt;
            let line = if unbuilt {
                self.status_line("Waiting", Style::Yellow, "for a change to rebuild")
            } else {
                self.status_line("Serving", Style::Yellow, "the last good build")
            };
            self.write(&line);
        }
    }

    fn set_unbuilt(&self, unbuilt: bool) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).unbuilt = unbuilt;
    }
}

/// The reused steps by kind, as `metadata, 2 styles, cargo`.
fn reused(steps: &[StepId]) -> String {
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

/// The verb and label a step is shown with.
/// How often a proxy warning may print while the backend keeps failing.
const PROXY_WARNING_EVERY: Duration = Duration::from_secs(5);

fn words(step: &str) -> (&'static str, &'static str) {
    match step {
        "hooks" => ("Running", "hooks"),
        "styles" => ("Compiling", "styles"),
        "cargo" => ("Building", "wasm"),
        "wasm-bindgen" => ("Generating", "bindings"),
        "wasm-opt" => ("Optimizing", "wasm"),
        "modules" => ("Running", "modules"),
        "output" => ("Writing", "output"),
        "swap" => ("Replacing", "dist"),
        _ => ("Running", "step"),
    }
}

/// The gzipped size of each of `report`'s files, gzipped in parallel.
pub(crate) fn gzip_sizes(report: &Report) -> Vec<Option<u64>> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = report
            .files
            .iter()
            .map(|f| scope.spawn(|| gzip_size(&report.dist.join(&f.path), f.size)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().ok().flatten())
            .collect()
    })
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

fn display_name(path: &Path, kind: OutputKind) -> String {
    let mut name = path.display().to_string();
    if matches!(kind, OutputKind::Assets(_)) {
        name.push('/');
    }
    name
}

fn strip_prefix<'a>(text: &'a str, prefix: &str) -> &'a str {
    text.strip_prefix(prefix).unwrap_or(text)
}

fn seconds(took: Duration) -> String {
    format!("{:.2}s", took.as_secs_f64())
}

fn size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KIB {
        format!("{bytes} B")
    } else if b < KIB * KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{:.2} MiB", b / (KIB * KIB))
    }
}

/// The gzipped size of the file at `path`, or of each file below it summed.
fn gzip_size(path: &Path, size: u64) -> Option<u64> {
    if path.is_dir() {
        if size > GZIP_LIMIT {
            return None;
        }
        let mut total = 0;
        for entry in std::fs::read_dir(path).ok()? {
            let entry = entry.ok()?;
            let len = entry.metadata().ok()?.len();
            total = gzip_size(&entry.path(), len)?.saturating_add(total);
        }
        return Some(total);
    }
    let bytes = std::fs::read(path).ok()?;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&bytes).ok()?;
    Some(encoder.finish().ok()?.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trug::build::{Output, Stylesheet};
    use trug::prune::Pruned;

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Write for Buffer {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Buffer {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    fn capture(options: Options) -> (Arc<Term>, Buffer) {
        let buffer = Buffer::default();
        (Term::new(Box::new(buffer.clone()), options), buffer)
    }

    fn steps(reporter: &Reporter) {
        for step in ["styles", "cargo"] {
            reporter.emit(&Event::StepStarted {
                step,
                child_output: step == "cargo",
            });
            std::thread::sleep(Duration::from_millis(250));
            reporter.emit(&Event::StepFinished {
                step,
                took: Duration::from_millis(410),
            });
        }
        reporter.emit(&Event::Command("cargo build"));
        reporter.emit(&Event::Warning("WARNING: careful"));
        reporter.emit(&Event::StepStarted {
            step: "wasm-opt",
            child_output: false,
        });
        reporter.emit(&Event::StepFailed {
            step: "wasm-opt",
            took: Duration::from_millis(20),
        });
    }

    #[test]
    fn plain_output_has_aligned_lines_and_no_control_codes() {
        let (term, buffer) = capture(Options::default());
        steps(&term.reporter());
        term.error("`wasm-opt -Oz app.wasm` failed: exit status: 1");
        assert_eq!(
            buffer.text(),
            "   Compiling styles       0.41s\n\
             \x20   Building wasm         0.41s\n\
             warning: careful\n\
             \x20     Failed wasm         0.02s\n\
             error: `wasm-opt -Oz app.wasm` failed: exit status: 1\n"
        );
    }

    #[test]
    fn quiet_keeps_warnings_and_errors_and_verbose_adds_commands() {
        let (term, buffer) = capture(Options {
            quiet: true,
            ..Options::default()
        });
        steps(&term.reporter());
        assert_eq!(
            buffer.text(),
            "warning: careful\n      Failed wasm         0.02s\n"
        );
        let (term, buffer) = capture(Options {
            verbose: true,
            ..Options::default()
        });
        steps(&term.reporter());
        assert!(buffer.text().contains("     Running `cargo build`\n"));
    }

    #[test]
    fn live_status_line_is_cleared_before_other_output() {
        let (term, buffer) = capture(Options {
            live: true,
            ..Options::default()
        });
        steps(&term.reporter());
        let text = buffer.text();
        assert!(text.contains("\r\x1b[2K   Compiling styles 0."), "{text:?}");
        assert!(
            text.contains("\r\x1b[2K   Compiling styles       0.41s\n"),
            "{text:?}"
        );
        assert!(!text.contains("Building wasm 0."), "{text:?}");
    }

    fn download(reporter: &Reporter) {
        let (name, version) = ("wasm-bindgen", "0.2.1");
        reporter.emit(&Event::Downloading { name, version });
        reporter.emit(&Event::DownloadProgress {
            name,
            done: 1 << 20,
            total: Some(4 << 20),
        });
        std::thread::sleep(Duration::from_millis(250));
        reporter.emit(&Event::Downloaded { name, version });
    }

    #[test]
    fn plain_download_prints_start_and_finish_lines_only() {
        let (term, buffer) = capture(Options::default());
        download(&term.reporter());
        assert_eq!(
            buffer.text(),
            " Downloading wasm-bindgen 0.2.1\n  Downloaded wasm-bindgen 0.2.1\n"
        );
    }

    #[test]
    fn live_download_shows_bytes_and_leaves_one_line() {
        let (term, buffer) = capture(Options {
            live: true,
            ..Options::default()
        });
        download(&term.reporter());
        let text = buffer.text();
        assert!(
            text.contains("wasm-bindgen 0.2.1 1.00 MiB / 4.00 MiB (25%)"),
            "{text:?}"
        );
        assert!(
            text.ends_with("\r\x1b[2K  Downloaded wasm-bindgen 0.2.1\n"),
            "{text:?}"
        );
        assert!(
            !text.contains("Downloading wasm-bindgen 0.2.1\n"),
            "{text:?}"
        );
    }

    #[test]
    fn tool_hits_are_silent_without_verbose() {
        let (term, buffer) = capture(Options::default());
        term.reporter().emit(&Event::Tool {
            name: "wasm-opt",
            path: Path::new("/bin/wasm-opt"),
        });
        assert_eq!(buffer.text(), "");
    }

    #[test]
    fn repeated_proxy_warnings_collapse() {
        let (term, buffer) = capture(Options::default());
        let reporter = term.reporter();
        for _ in 0..3 {
            reporter.emit(&Event::ProxyError("down"));
        }
        assert_eq!(buffer.text(), "warning: proxy: down\n");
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

    #[test]
    fn colour_wraps_verbs() {
        let (term, buffer) = capture(Options {
            color: true,
            ..Options::default()
        });
        term.status("Finished", "x");
        term.warning("w");
        assert_eq!(
            buffer.text(),
            "\x1b[1;32m    Finished\x1b[0m x\n\x1b[1;33mwarning:\x1b[0m w\n"
        );
    }

    #[test]
    fn serve_banner_rebuild_reload_and_failure_are_plain_lines() {
        let (term, buffer) = capture(Options::default());
        term.banner(
            &["http://127.0.0.1:8080".into()],
            &[("/api".into(), "http://localhost:3000/api".into())],
            &[".".into(), "/src/sockel/style".into()],
        );
        let reporter = term.reporter();
        let paths: Vec<std::path::PathBuf> = ["a.scss", "b.rs", "c.rs", "d.rs", "e.rs"]
            .map(Into::into)
            .into();
        reporter.emit(&Event::Changed(&paths[..2]));
        term.reloaded(1);
        reporter.emit(&Event::Changed(&paths));
        reporter.emit(&Event::BuildFailed("styles: boom"));
        term.reloaded(0);
        assert_eq!(
            buffer.text(),
            "     Serving http://127.0.0.1:8080\n\
             \x20   Proxying /api -> http://localhost:3000/api\n\
             \x20   Watching .\n\
             \x20            /src/sockel/style\n\
             \x20 Rebuilding a.scss, b.rs\n\
             \x20   Reloaded 1 page\n\
             \x20 Rebuilding a.scss, b.rs, c.rs and 2 more\n\
             error: styles: boom\n\
             \x20    Serving the last good build\n\
             \x20   Reloaded 0 pages\n"
        );
        let (term, buffer) = capture(Options {
            quiet: true,
            ..Options::default()
        });
        term.reporter().emit(&Event::BuildFailed("boom"));
        term.reloaded(1);
        assert_eq!(buffer.text(), "error: boom\n");
    }

    #[test]
    fn failures_before_any_good_build_wait_for_a_change() {
        let (term, buffer) = capture(Options::default());
        term.first_build_failed("module m failed: boom");
        term.reporter()
            .emit(&Event::BuildFailed("module m failed: again"));
        assert_eq!(
            buffer.text(),
            "error: module m failed: boom\n\
             \x20    Waiting for a change to rebuild\n\
             error: module m failed: again\n\
             \x20    Waiting for a change to rebuild\n"
        );
    }

    #[test]
    fn summary_lists_files_with_gzip_sizes_and_wasm_opt() {
        let dist = std::env::temp_dir().join(format!("trug-term-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dist);
        std::fs::create_dir_all(dist.join("assets")).unwrap();
        std::fs::write(dist.join("app_bg-1.wasm"), vec![0u8; 2048]).unwrap();
        std::fs::write(dist.join("assets/a.txt"), "a").unwrap();
        let report = Report {
            dist: dist.clone(),
            files: vec![
                Output {
                    kind: OutputKind::Wasm,
                    path: "app_bg-1.wasm".into(),
                    size: 2048,
                },
                Output {
                    kind: OutputKind::Assets(1),
                    path: "assets".into(),
                    size: 1,
                },
            ],
            stylesheets: vec![
                Stylesheet {
                    source: "style/app.scss".into(),
                    size: 2048,
                    pruned: None,
                },
                Stylesheet {
                    source: "style/lib.scss".into(),
                    size: 1024,
                    pruned: Some(Pruned {
                        classes: vec!["lc-a".into(), "lc-b".into()],
                        rules: 1,
                        bytes: 512,
                    }),
                },
            ],
            wasm_opt: WasmOpt::Ran,
            wasm_unoptimized: Some(4096),
            ..Report::default()
        };
        let (term, buffer) = capture(Options::default());
        term.finished(&report, true, Duration::from_millis(1500), true);
        let text = buffer.text();
        let lines: Vec<_> = text.lines().collect();
        assert!(
            lines[0].starts_with("        wasm app_bg-1.wasm    2.0 KiB  gzip "),
            "{text}"
        );
        assert!(
            lines[1].starts_with("      assets assets/              1 B  gzip ")
                && lines[1].ends_with("  1 file"),
            "{text}"
        );
        assert_eq!(lines[2], "  stylesheet style/app.scss 2.0 KiB");
        assert_eq!(
            lines[3],
            "  stylesheet style/lib.scss 1.0 KiB (pruned 2 classes, 1 rule, 512 B)"
        );
        assert_eq!(lines[4], "    wasm-opt ran -Oz: 4.0 KiB to 2.0 KiB");
        assert_eq!(
            lines[5],
            format!(
                "    Finished release build in 1.50s into {}",
                dist.display()
            )
        );
        std::fs::remove_dir_all(&dist).unwrap();
    }
}
