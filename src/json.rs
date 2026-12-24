//! `--message-format json`: the build as JSON lines on stdout, one message per line, for a tool
//! that runs trug and shows progress its own way. Every message has a `reason`; the first is
//! `trug_version`, which carries the format's version. See `manual/reference/messages.md`.

use std::io::{self, Write};
use std::sync::Mutex;
use std::time::Duration;

use musli::Encode;
use terrarium_core::Filesystem;
use trug::Event;
use trug::build::{OutputKind, Report, StepId, WasmOpt};

/// Raised when a message or field changes meaning or goes away; new messages and fields
/// don't raise it.
pub const FORMAT: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum MessageFormat {
    /// Status lines, a live status line on a terminal, and the summary, on stderr.
    #[default]
    Human,
    /// One JSON object per line on stdout, and nothing else on stdout.
    Json,
}

/// Where a diagnostic is: the file as Sass or rustc shows it, 1-based line and column.
#[derive(Debug, Clone, PartialEq, Eq, Encode)]
#[musli(name_all = "snake_case")]
pub struct Location {
    pub file: String,
    pub line: u64,
    pub column: u64,
}

#[derive(Debug, Encode)]
#[musli(name_all = "snake_case")]
pub struct OutputFile {
    /// Relative to dist, with `/` separators.
    pub path: String,
    /// `html`, `wasm`, `js`, `css`, `icon`, `assets`, `file` or `module`.
    pub kind: &'static str,
    /// Bytes; for `assets`, of every file below the directory.
    pub size: u64,
    /// The gzipped size, when computed.
    pub gzip_size: Option<u64>,
    /// For `assets`: how many files the directory holds.
    pub files: Option<u64>,
}

#[derive(Debug, Encode)]
#[musli(name_all = "snake_case")]
pub struct StylesheetOut {
    pub source: String,
    pub size: u64,
    /// Classes `[style] prune` took out, if any.
    pub pruned_classes: Vec<String>,
    pub pruned_rules: u64,
    pub pruned_bytes: u64,
}

#[derive(Debug, Encode)]
#[musli(name_all = "snake_case")]
pub struct ModuleOut {
    pub name: String,
    pub obtained: String,
    pub cached: bool,
    pub denied: u64,
}

#[derive(Debug, Encode)]
#[musli(name_all = "snake_case")]
pub struct Proxy {
    pub mount: String,
    pub backend: String,
}

/// Every message trug writes, tagged by `reason`.
#[derive(Debug, Encode)]
#[musli(tag = "reason", name_all = "snake_case")]
pub enum Message<'a> {
    #[musli(name_all = "snake_case")]
    TrugVersion {
        format: u32,
        version: &'a str,
        command: &'a str,
    },
    #[musli(name_all = "snake_case")]
    StepStarted { step: &'a str, child_output: bool },
    #[musli(name_all = "snake_case")]
    StepFinished { step: &'a str, took_ms: u64 },
    #[musli(name_all = "snake_case")]
    StepFailed { step: &'a str, took_ms: u64 },
    #[musli(name_all = "snake_case")]
    Command { command: &'a str },
    #[musli(name_all = "snake_case")]
    Tool { name: &'a str, path: String },
    #[musli(name_all = "snake_case")]
    DownloadStarted { name: &'a str, version: &'a str },
    #[musli(name_all = "snake_case")]
    DownloadProgress {
        name: &'a str,
        done: u64,
        total: Option<u64>,
    },
    #[musli(name_all = "snake_case")]
    DownloadFinished { name: &'a str, version: &'a str },
    #[musli(name_all = "snake_case")]
    DownloadFailed { name: &'a str },
    #[musli(name_all = "snake_case")]
    Installing { name: &'a str, version: &'a str },
    #[musli(name_all = "snake_case")]
    CargoProgress {
        package: &'a str,
        version: Option<&'a str>,
        fresh: Option<bool>,
        done: u64,
        total: Option<u64>,
    },
    #[musli(name = "compiler_message", name_all = "snake_case")]
    Compiler {
        level: &'a str,
        message: &'a str,
        code: Option<&'a str>,
        rendered: &'a str,
        package: &'a str,
        location: Option<Location>,
    },
    #[musli(name_all = "snake_case")]
    Warning {
        message: &'a str,
        location: Option<Location>,
    },
    #[musli(name_all = "snake_case")]
    Info { message: &'a str },
    #[musli(name_all = "snake_case")]
    Debug {
        message: &'a str,
        location: Option<Location>,
    },
    #[musli(name_all = "snake_case")]
    Changed { paths: Vec<String> },
    #[musli(name_all = "snake_case")]
    Skipped { paths: Vec<String> },
    #[musli(name_all = "snake_case")]
    ProxyError { message: &'a str },
    #[musli(name_all = "snake_case")]
    BuildFinished {
        success: bool,
        release: bool,
        took_ms: u64,
        dist: String,
        outputs: Vec<OutputFile>,
        stylesheets: Vec<StylesheetOut>,
        modules: Vec<ModuleOut>,
        wasm_opt: &'static str,
        wasm_unoptimized: Option<u64>,
        reused: Vec<String>,
    },
    #[musli(name_all = "snake_case")]
    BuildFailed {
        success: bool,
        step: Option<&'a str>,
        message: &'a str,
        location: Option<Location>,
    },
    #[musli(name_all = "snake_case")]
    Finding { message: &'a str },
    #[musli(name_all = "snake_case")]
    CheckFinished {
        success: bool,
        classes: u64,
        message: &'a str,
    },
    #[musli(name_all = "snake_case")]
    Serving {
        urls: &'a [String],
        proxies: Vec<Proxy>,
        watching: &'a [String],
    },
    #[musli(name_all = "snake_case")]
    Reloaded { pages: u64 },
}

/// Writes messages as lines, flushing each.
pub struct Json {
    /// Where the outputs a build reports are.
    fs: Filesystem,
    out: Mutex<Box<dyn Write + Send>>,
    /// The step that failed, until the next one starts or the build ends.
    failed_step: Mutex<Option<&'static str>>,
}

impl Json {
    pub fn new(fs: &Filesystem, out: Box<dyn Write + Send>) -> Self {
        Self {
            fs: fs.clone(),
            out: Mutex::new(out),
            failed_step: Mutex::new(None),
        }
    }

    pub fn send(&self, message: &Message<'_>) {
        let Ok(mut line) = musli::json::to_vec(message) else {
            return;
        };
        line.push(b'\n');
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let _ = out.write_all(&line);
        let _ = out.flush();
    }

    pub fn event(&self, event: &Event<'_>) {
        let message = match *event {
            Event::StepStarted { step, child_output } => {
                self.set_failed_step(None);
                Message::StepStarted { step, child_output }
            }
            Event::StepFinished { step, took } => Message::StepFinished {
                step,
                took_ms: millis(took),
            },
            Event::StepFailed { step, took } => {
                self.set_failed_step(Some(step));
                Message::StepFailed {
                    step,
                    took_ms: millis(took),
                }
            }
            Event::Command(command) => Message::Command { command },
            Event::Tool { name, path } => Message::Tool {
                name,
                path: path.display().to_string(),
            },
            Event::Downloading { name, version } => Message::DownloadStarted { name, version },
            Event::DownloadProgress { name, done, total } => {
                Message::DownloadProgress { name, done, total }
            }
            Event::Downloaded { name, version } => Message::DownloadFinished { name, version },
            Event::DownloadFailed { name } => Message::DownloadFailed { name },
            Event::Installing { name, version } => Message::Installing { name, version },
            Event::CargoProgress {
                package,
                version,
                fresh,
                done,
                total,
            } => Message::CargoProgress {
                package,
                version,
                fresh,
                done,
                total,
            },
            Event::CompilerMessage {
                level,
                message,
                code,
                rendered,
                package,
                location,
            } => Message::Compiler {
                level,
                message,
                code,
                rendered,
                package,
                location: location.map(|l| Location {
                    file: l.file.to_owned(),
                    line: l.line,
                    column: l.column,
                }),
            },
            Event::Warning(text) => Message::Warning {
                message: text.strip_prefix("WARNING: ").unwrap_or(text),
                location: location(text),
            },
            Event::Info(message) => Message::Info { message },
            Event::Debug(text) => Message::Debug {
                message: text,
                location: location(text),
            },
            Event::BuildFailed(message) => return self.failed(message),
            Event::Changed(paths) => Message::Changed {
                paths: paths.iter().map(|p| p.display().to_string()).collect(),
            },
            Event::ProxyError(message) => Message::ProxyError { message },
            _ => return,
        };
        self.send(&message);
    }

    /// `build_finished` with what `report` holds; gzips the outputs as the summary does.
    pub fn finished(&self, report: &Report, release: bool, took: Duration) {
        self.set_failed_step(None);
        let gzips = crate::term::gzip_sizes(&self.fs, report);
        let outputs = report
            .files
            .iter()
            .zip(gzips)
            .map(|(file, gzip_size)| OutputFile {
                path: file.path.display().to_string().replace('\\', "/"),
                kind: crate::term::kind(file.kind),
                size: file.size,
                gzip_size,
                files: match file.kind {
                    OutputKind::Assets(count) => Some(count as u64),
                    _ => None,
                },
            })
            .collect();
        let stylesheets = report
            .stylesheets
            .iter()
            .map(|s| StylesheetOut {
                source: s.source.display().to_string(),
                size: s.size,
                pruned_classes: s
                    .pruned
                    .as_ref()
                    .map_or_else(Vec::new, |p| p.classes.clone()),
                pruned_rules: s.pruned.as_ref().map_or(0, |p| p.rules as u64),
                pruned_bytes: s.pruned.as_ref().map_or(0, |p| p.bytes),
            })
            .collect();
        let modules = report
            .modules
            .iter()
            .map(|m| ModuleOut {
                name: m.name.clone(),
                obtained: m.obtained.to_owned(),
                cached: m.cached,
                denied: m.denied.len() as u64,
            })
            .collect();
        self.send(&Message::BuildFinished {
            success: true,
            release,
            took_ms: millis(took),
            dist: report.dist.display().to_string(),
            outputs,
            stylesheets,
            modules,
            wasm_opt: wasm_opt(report.wasm_opt),
            wasm_unoptimized: report.wasm_unoptimized,
            reused: report.reused.iter().map(step_name).collect(),
        });
    }

    /// `build_failed`, naming the step that failed if the error came from one.
    pub fn failed(&self, message: &str) {
        let step = self
            .failed_step
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.send(&Message::BuildFailed {
            success: false,
            step,
            message,
            location: location(message),
        });
    }

    fn set_failed_step(&self, step: Option<&'static str>) {
        *self.failed_step.lock().unwrap_or_else(|e| e.into_inner()) = step;
    }
}

fn millis(took: Duration) -> u64 {
    u64::try_from(took.as_millis()).unwrap_or(u64::MAX)
}

fn wasm_opt(ran: WasmOpt) -> &'static str {
    match ran {
        WasmOpt::Ran => "ran",
        WasmOpt::Cached => "cached",
        WasmOpt::DevBuild => "dev_build",
        WasmOpt::Disabled => "disabled",
        WasmOpt::Missing => "missing",
        WasmOpt::NoApp => "no_app",
    }
}

fn step_name(step: &StepId) -> String {
    match step {
        StepId::Hooks => "hooks".into(),
        StepId::Metadata => "metadata".into(),
        StepId::Style(n) => format!("style:{n}"),
        StepId::Module(n) => format!("module:{n}"),
        StepId::Static(n) => format!("static:{n}"),
        StepId::Cargo => "cargo".into(),
        StepId::Bindgen => "wasm-bindgen".into(),
        StepId::WasmOpt => "wasm-opt".into(),
        StepId::Output => "output".into(),
    }
}

/// The first stack frame of a Sass diagnostic, as dart-sass formats it: an indented line
/// `<file> <line>:<column>  <member>` after the message and snippet.
fn location(text: &str) -> Option<Location> {
    text.lines().skip(1).find_map(|line| {
        let indented = line.starts_with(' ');
        let line = line.trim();
        if !indented || line.contains('│') || line.contains('╷') || line.contains('╵') {
            return None;
        }
        let (frame, _member) = line.split_once("  ").unwrap_or((line, ""));
        let (file, position) = frame.rsplit_once(' ')?;
        let (row, column) = position.split_once(':')?;
        let file = file.trim();
        if file.is_empty() {
            return None;
        }
        Some(Location {
            file: file.to_owned(),
            line: row.parse().ok()?,
            column: column.parse().ok()?,
        })
    })
}

/// The JSON sink's stdout. Children (hooks, wasm-bindgen, wasm-opt) write to the process's
/// stdout, which would break the stream: on Unix and Windows the stream gets its own copy of
/// stdout and stdout itself becomes stderr, so their output lands where cargo's does.
pub fn stdout() -> io::Result<Box<dyn Write + Send>> {
    #[cfg(unix)]
    {
        use std::os::fd::{AsFd, AsRawFd, OwnedFd};
        let stdout = io::stdout();
        let copy: OwnedFd = stdout.as_fd().try_clone_to_owned()?;
        // SAFETY: both are the process's own standard descriptors, open for its whole life.
        if unsafe { libc::dup2(io::stderr().as_fd().as_raw_fd(), stdout.as_fd().as_raw_fd()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Box::new(std::fs::File::from(copy)))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::{AsHandle, AsRawHandle, OwnedHandle};
        use windows_sys::Win32::System::Console::{STD_OUTPUT_HANDLE, SetStdHandle};
        let copy: OwnedHandle = io::stdout().as_handle().try_clone_to_owned()?;
        // SAFETY: the process's own standard error handle, open for its whole life.
        if unsafe { SetStdHandle(STD_OUTPUT_HANDLE, io::stderr().as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Box::new(std::fs::File::from(copy)))
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(Box::new(io::stdout()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sass_frames_give_a_location() {
        let warning = "WARNING: careful\n    style/app.scss 3:5  root stylesheet";
        assert_eq!(
            location(warning),
            Some(Location {
                file: "style/app.scss".into(),
                line: 3,
                column: 5
            })
        );
        let error = "Undefined variable.\n  ╷\n2 │ a { b: $x }\n  │        ^^\n  ╵\n  \
                     src/a b.scss 2:8  @use\n  app.scss 1:1  root stylesheet";
        assert_eq!(
            location(error),
            Some(Location {
                file: "src/a b.scss".into(),
                line: 2,
                column: 8
            })
        );
        assert_eq!(location("`cargo build` failed: exit status: 101"), None);
        assert_eq!(location("a\n  not a frame"), None);
    }

    #[derive(Clone, Default)]
    struct Lines(std::sync::Arc<Mutex<Vec<u8>>>);

    impl Write for Lines {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn build_failed_names_only_the_step_that_just_failed() {
        let lines = Lines::default();
        let json = Json::new(&crate::testing::memory(), Box::new(lines.clone()));
        let took = Duration::ZERO;
        let fail = Event::StepFailed {
            step: "cargo",
            took,
        };
        json.event(&fail);
        json.failed("first");
        json.failed("second");
        json.event(&fail);
        json.event(&Event::StepStarted {
            step: "styles",
            child_output: false,
        });
        json.event(&Event::BuildFailed("third"));
        json.event(&fail);
        json.finished(&Report::default(), false, took);
        json.failed("fourth");
        json.event(&fail);
        json.event(&Event::BuildFailed("fifth"));

        let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
        let failed: Vec<&str> = text
            .lines()
            .filter(|line| line.contains(r#""reason":"build_failed""#))
            .collect();
        let expected = [
            (r#""cargo""#, "first"),
            ("null", "second"),
            ("null", "third"),
            ("null", "fourth"),
            (r#""cargo""#, "fifth"),
        ]
        .map(|(step, message)| {
            format!(
                r#"{{"reason":"build_failed","success":false,"step":{step},"message":"{message}","location":null}}"#
            )
        });
        assert_eq!(failed, expected);
    }

    #[test]
    fn messages_are_tagged_lines() {
        let line = String::from_utf8(
            musli::json::to_vec(&Message::StepFinished {
                step: "styles",
                took_ms: 12,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            line,
            r#"{"reason":"step_finished","step":"styles","took_ms":12}"#
        );
        let line = String::from_utf8(
            musli::json::to_vec(&Message::Warning {
                message: "w",
                location: None,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            line,
            r#"{"reason":"warning","message":"w","location":null}"#
        );
    }
}
