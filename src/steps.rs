//! Shows the library's [`Event`]s as fanfare steps: each build step, download and install is a
//! step under the scope it was started in, and warnings, logs and progress go to the innermost.

use std::sync::{Arc, Mutex};

use fanfare::{Interactive, Scope, Step};
use trug::{Event, Reporter};

/// Why a step is open, so that the event which ends it finds it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Build(&'static str),
    Download,
    Install,
}

struct Open {
    kind: Kind,
    /// Dropped before the step ends, so that what the step is shown with follows what the
    /// child wrote.
    terminal: Option<Interactive>,
    step: Step,
}

/// Turns events into steps below `scope`.
pub struct Steps {
    scope: Scope,
    open: Mutex<Vec<Open>>,
}

impl Steps {
    pub fn new(scope: &Scope) -> Arc<Self> {
        Arc::new(Self {
            scope: scope.clone(),
            open: Mutex::new(Vec::new()),
        })
    }

    pub fn reporter(self: &Arc<Self>) -> Reporter {
        let steps = self.clone();
        Reporter::new(move |event| steps.event(event))
    }

    fn event(&self, event: &Event<'_>) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        match *event {
            Event::StepStarted { step, child_output } => {
                let scope = innermost(&open, &self.scope);
                let started = scope.step(name(step));
                let terminal = child_output.then(|| started.interactive());
                open.push(Open {
                    kind: Kind::Build(step),
                    terminal,
                    step: started,
                });
            }
            Event::StepFinished { step, took } => {
                if let Some(found) = close_to(&mut open, Kind::Build(step), true) {
                    found.step.took(took).ok();
                }
            }
            Event::StepFailed { step, took } => {
                if let Some(found) = close_to(&mut open, Kind::Build(step), false) {
                    found.step.took(took).fail();
                }
            }
            Event::Downloading { name, version } => {
                let step =
                    innermost(&open, &self.scope).step(format!("downloading {name} {version}"));
                open.push(Open {
                    kind: Kind::Download,
                    terminal: None,
                    step,
                });
            }
            Event::DownloadProgress { done, total, .. } => {
                if let Some(download) = open.iter().rev().find(|o| o.kind == Kind::Download) {
                    download.step.progress_bytes(done, total);
                }
            }
            Event::Downloaded { .. } => {
                if let Some(found) = close_to(&mut open, Kind::Download, true) {
                    found.step.ok();
                }
            }
            Event::DownloadFailed { .. } => {
                // Why follows, as a warning or as the error the command ends with.
                if let Some(found) = close_to(&mut open, Kind::Download, false) {
                    found.step.fail();
                }
            }
            Event::Installing { name, version } => {
                let step = innermost(&open, &self.scope)
                    .step(format!("installing {name} {version} with cargo install"));
                // cargo install writes to the terminal until the tool is found.
                let terminal = Some(step.interactive());
                open.push(Open {
                    kind: Kind::Install,
                    terminal,
                    step,
                });
            }
            Event::Tool { name, path } => {
                if let Some(found) = close_to(&mut open, Kind::Install, true) {
                    found.step.ok();
                }
                let _span = innermost(&open, &self.scope).span().entered();
                tracing::debug!("using {name} from {}", path.display());
            }
            Event::CargoProgress {
                package,
                done,
                total,
                ..
            } => {
                let scope = innermost(&open, &self.scope);
                scope.progress(usize_of(done), total.map(usize_of));
                scope.activity(package);
            }
            Event::Command(line) => {
                let scope = innermost(&open, &self.scope);
                let _span = scope.span().entered();
                tracing::debug!("running `{line}`");
            }
            Event::Warning(text) => {
                innermost(&open, &self.scope).warning(strip_prefix(text, "WARNING: "));
            }
            Event::Info(text) => {
                let _span = innermost(&open, &self.scope).span().entered();
                tracing::info!("{text}");
            }
            Event::Debug(text) => {
                // A Sass `@debug`, which the stylesheet's author asked to see.
                let _span = innermost(&open, &self.scope).span().entered();
                tracing::info!("debug: {text}");
            }
            // rustc's diagnostics already went to the terminal, as rustc rendered them.
            Event::CompilerMessage { .. } => {}
            // What `serve` shows, which doesn't run through here.
            Event::BuildFailed(_) | Event::Changed(_) | Event::ProxyError(_) => {}
            _ => {}
        }
    }
}

impl Drop for Steps {
    /// Ends what no event ended, such as an install whose tool was never found.
    fn drop(&mut self) {
        let open = self.open.get_mut().unwrap_or_else(|e| e.into_inner());
        while let Some(mut last) = open.pop() {
            drop(last.terminal.take());
            last.step.fail();
        }
    }
}

/// The scope of the step which was started last, else `root`.
fn innermost<'a>(open: &'a [Open], root: &'a Scope) -> &'a Scope {
    open.last().map_or(root, |o| &o.step)
}

/// Pops the steps above the last one of `kind`, ending them as `ok` says, and returns that one
/// with the terminal handed back.
fn close_to(open: &mut Vec<Open>, kind: Kind, ok: bool) -> Option<Open> {
    let at = open.iter().rposition(|o| o.kind == kind)?;
    while open.len() > at.saturating_add(1) {
        let Some(mut above) = open.pop() else {
            break;
        };
        drop(above.terminal.take());
        if ok {
            above.step.ok();
        } else {
            above.step.fail();
        }
    }
    let mut found = open.pop()?;
    drop(found.terminal.take());
    Some(found)
}

/// What a build step is called while it runs.
fn name(step: &str) -> &'static str {
    match step {
        "hooks" => "running hooks",
        "styles" => "compiling styles",
        "cargo" => "building wasm",
        "wasm-bindgen" => "generating bindings",
        "wasm-opt" => "optimizing wasm",
        "modules" => "running modules",
        "output" => "writing output",
        "swap" => "replacing dist",
        _ => "running a step",
    }
}

fn usize_of(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

fn strip_prefix<'a>(text: &'a str, prefix: &str) -> &'a str {
    text.strip_prefix(prefix).unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use fanfare::testing::{Outcome, Recorder};

    use super::*;

    fn steps(recorder: &Recorder) -> Reporter {
        Steps::new(recorder).reporter()
    }

    #[test]
    fn build_steps_end_as_the_build_says() {
        let recorder = Recorder::new();
        {
            let reporter = steps(&recorder);
            for step in ["styles", "cargo"] {
                reporter.emit(&Event::StepStarted {
                    step,
                    child_output: step == "cargo",
                });
                reporter.emit(&Event::StepFinished {
                    step,
                    took: Duration::from_millis(410),
                });
            }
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
        let described = recorder.end();
        assert_eq!(described.task("compiling styles").outcome(), Outcome::Ok);
        assert_eq!(described.task("building wasm").outcome(), Outcome::Ok);
        assert_eq!(described.task("optimizing wasm").outcome(), Outcome::Failed);
        assert_eq!(described.warnings(), ["careful"]);
    }

    #[test]
    fn downloads_are_steps_in_the_step_which_needs_them() {
        let recorder = Recorder::new();
        {
            let reporter = steps(&recorder);
            reporter.emit(&Event::StepStarted {
                step: "wasm-bindgen",
                child_output: false,
            });
            let (name, version) = ("wasm-bindgen", "0.2.1");
            reporter.emit(&Event::Downloading { name, version });
            reporter.emit(&Event::DownloadProgress {
                name,
                done: 1 << 20,
                total: Some(4 << 20),
            });
            reporter.emit(&Event::DownloadFailed { name });
            reporter.emit(&Event::Installing {
                name: "wasm-bindgen-cli",
                version,
            });
            reporter.emit(&Event::Tool {
                name,
                path: std::path::Path::new("/cache/bin/wasm-bindgen"),
            });
            reporter.emit(&Event::StepFinished {
                step: "wasm-bindgen",
                took: Duration::from_millis(5),
            });
        }
        let described = recorder.end();
        let step = described.task("generating bindings");
        assert_eq!(step.outcome(), Outcome::Ok);
        assert_eq!(
            step.step("downloading wasm-bindgen 0.2.1").outcome(),
            Outcome::Failed
        );
        assert_eq!(
            step.step("installing wasm-bindgen-cli 0.2.1 with cargo install")
                .outcome(),
            Outcome::Ok
        );
    }

    #[test]
    fn what_is_left_open_fails_with_what_it_was_in() {
        let recorder = Recorder::new();
        {
            let reporter = steps(&recorder);
            reporter.emit(&Event::StepStarted {
                step: "wasm-bindgen",
                child_output: false,
            });
            reporter.emit(&Event::Installing {
                name: "wasm-bindgen-cli",
                version: "0.2.1",
            });
            reporter.emit(&Event::StepFailed {
                step: "wasm-bindgen",
                took: Duration::from_millis(5),
            });
        }
        let described = recorder.end();
        let step = described.task("generating bindings");
        assert_eq!(step.outcome(), Outcome::Failed);
        assert_eq!(
            step.step("installing wasm-bindgen-cli 0.2.1 with cargo install")
                .outcome(),
            Outcome::Failed
        );
    }
}
