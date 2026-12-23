//! Where `trug serve` says what it does: a fanfare [`Watch`] for people, JSON lines for scripts.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fanfare::{Scope, Step, Watch};
use trug::build::{Error, Report};
use trug::{Event, Reporter};

use crate::steps::Steps;
use crate::term::Term;

/// Changed files a rebuild names, up to this many.
const CHANGED_SHOWN: usize = 3;
/// Watched paths named when serving starts, up to this many.
const WATCHING_SHOWN: usize = 8;
/// How often a proxy warning may be shown while the backend keeps failing.
const PROXY_WARNING_EVERY: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub enum Out {
    Watch(Arc<Shown>),
    Json(Arc<Term>),
}

impl Out {
    pub fn reporter(&self) -> Reporter {
        match self {
            Out::Watch(shown) => {
                let shown = shown.clone();
                Reporter::new(move |event| shown.event(event))
            }
            Out::Json(term) => term.reporter(),
        }
    }

    pub fn warning(&self, text: &str) {
        match self {
            Out::Watch(shown) => {
                shown.scope.warning(text);
            }
            Out::Json(term) => term.warning(text),
        }
    }

    /// Starts the first build, or with `changed` a rebuild.
    pub fn build(&self, changed: Option<&[PathBuf]>) -> Building {
        match self {
            Out::Watch(shown) => {
                let step = {
                    let watch = lock(&shown.watch);
                    watch.as_ref().map(|watch| match changed {
                        Some(changed) if !changed.is_empty() => {
                            watch.rebuild("build", format_args!("{} changed", listed(changed)))
                        }
                        _ => watch.build("build"),
                    })
                };
                *lock(&shown.build) = step.as_ref().map(|step| Steps::new(step).reporter());
                Building::Watch {
                    shown: shown.clone(),
                    step,
                }
            }
            Out::Json(term) => {
                if let Some(changed) = changed {
                    term.reporter().emit(&Event::Changed(changed));
                }
                Building::Json {
                    term: term.clone(),
                    first: changed.is_none(),
                    start: Instant::now(),
                }
            }
        }
    }

    /// Nothing is built after changes to `unread`, which no step reads.
    pub fn unread(&self, unread: &[PathBuf]) {
        match self {
            Out::Watch(shown) => {
                if let Some(watch) = &*lock(&shown.watch) {
                    let reason = match unread {
                        [_] => "no step reads it",
                        _ => "no step reads them",
                    };
                    watch
                        .rebuild("build", format_args!("{} changed", listed(unread)))
                        .skip(reason);
                }
            }
            Out::Json(term) => term.unread(unread),
        }
    }

    /// Where it can be reached, what it proxies (mount and backend) and the paths it watches.
    pub fn serving(&self, urls: &[String], proxies: &[(String, String)], watching: &[String]) {
        let shown = match self {
            Out::Watch(shown) => shown,
            Out::Json(term) => return term.banner(urls, proxies, watching),
        };
        {
            let _logs = shown.scope.span().entered();
            for (mount, backend) in proxies {
                tracing::info!("proxying {mount} to {backend}");
            }
            let mut paths = watching
                .iter()
                .take(WATCHING_SHOWN)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            if let Some(more) = watching.len().checked_sub(WATCHING_SHOWN)
                && more > 0
            {
                let _ = write!(paths, " and {more} more");
            }
            if !paths.is_empty() {
                tracing::info!("watching {paths}");
            }
        }
        if let Some(watch) = &*lock(&shown.watch) {
            for url in urls {
                watch.serving(url);
            }
        }
    }

    /// Says that changes are waited for. The JSON banner has nothing to add.
    pub fn waiting(&self) {
        if let Out::Watch(shown) = self
            && let Some(watch) = &*lock(&shown.watch)
        {
            watch.waiting();
        }
    }

    /// Returns once serving is to stop, at Ctrl-C or SIGTERM.
    pub async fn stopped(&self) {
        match self {
            Out::Watch(shown) => {
                let interrupt = shown.scope.interrupt();
                tokio::select! {
                    () = interrupt.wait_async() => {}
                    // The build which runs is then shown as cancelled, as after Ctrl-C.
                    () = terminated() => interrupt.set(),
                }
            }
            Out::Json(_) => tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                () = terminated() => {}
            },
        }
    }
}

/// Returns at SIGTERM, and never where there is none.
async fn terminated() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut signal) = signal(SignalKind::terminate())
            && signal.recv().await.is_some()
        {
            return;
        }
    }
    std::future::pending().await
}

/// `trug serve` as a fanfare watch: each build is one of its builds, with the library's events
/// shown as that build's steps.
pub struct Shown {
    /// Taken when serving ends.
    watch: Mutex<Option<Watch>>,
    scope: Scope,
    /// Shows the events of the build which runs now.
    build: Mutex<Option<Reporter>>,
    /// Shows the events from outside of any build in the watch, such as a watch error.
    idle: Reporter,
    /// When a proxy warning was last shown, and how many were held back since.
    proxy: Mutex<Option<(Instant, u32)>>,
}

impl Shown {
    pub fn new(scope: &Scope) -> Arc<Self> {
        let watch = scope.watch("serve");
        let scope = Scope::clone(&watch);
        Arc::new(Self {
            idle: Steps::new(&scope).reporter(),
            watch: Mutex::new(Some(watch)),
            scope,
            build: Mutex::new(None),
            proxy: Mutex::new(None),
        })
    }

    /// Ends the watch with how serving ended, which is `Ok` after Ctrl-C.
    pub fn end<T, E, M>(&self, result: Result<T, E>) -> Result<T, E>
    where
        E: fanfare::AnyError<M>,
    {
        match lock(&self.watch).take() {
            Some(watch) => watch.end(result),
            None => result,
        }
    }

    fn event(&self, event: &Event<'_>) {
        match *event {
            // A build which fails says why, and a rebuild what it was started by.
            Event::BuildFailed(_) | Event::Changed(_) => {}
            Event::ProxyError(error) => self.proxy_error(error),
            _ => {
                let build = lock(&self.build).clone();
                build.as_ref().unwrap_or(&self.idle).emit(event);
            }
        }
    }

    /// Shows a proxy warning at most every few seconds, counting the ones held back.
    fn proxy_error(&self, error: &str) {
        let held = {
            let mut proxy = lock(&self.proxy);
            match &mut *proxy {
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
            0 => self.scope.warning(format_args!("proxy: {error}")),
            n => self
                .scope
                .warning(format_args!("proxy: {error} ({n} similar held back)")),
        };
    }

    /// Ends what the build which ran showed of the library's events.
    fn built(&self) {
        let build = lock(&self.build).take();
        drop(build);
    }
}

/// A build `trug serve` started, which is ended by how it went.
pub enum Building {
    Watch {
        shown: Arc<Shown>,
        step: Option<Step>,
    },
    Json {
        term: Arc<Term>,
        first: bool,
        start: Instant,
    },
}

impl Building {
    /// The build went well; `reloaded` is how many pages were told to reload after it.
    pub fn ok(self, report: &Report, release: bool, reloaded: Option<usize>) {
        match self {
            Building::Watch { shown, step } => {
                shown.built();
                if let Some(step) = step {
                    crate::built(&step, report, release, reloaded);
                    step.ok();
                }
            }
            Building::Json { term, start, .. } => {
                term.finished(report, release, start.elapsed());
                if let Some(pages) = reloaded {
                    term.reloaded(pages);
                }
            }
        }
    }

    /// The build failed with `error`, and serving goes on.
    pub fn failed(self, error: &Error) {
        match self {
            Building::Watch { shown, step } => {
                shown.built();
                if let Some(step) = step {
                    step.fail_with(error);
                }
            }
            // A failed rebuild is told by the loop which runs it.
            Building::Json { term, first, .. } => {
                if first {
                    term.first_build_failed(&error.to_string());
                }
            }
        }
    }

    /// The build failed, and serving ends with its error.
    pub fn fail(self) {
        if let Building::Watch { shown, step } = self {
            shown.built();
            if let Some(step) = step {
                step.fail();
            }
        }
    }
}

/// The first few of `paths`, then how many more there are.
fn listed(paths: &[PathBuf]) -> String {
    let mut text = paths
        .iter()
        .take(CHANGED_SHOWN)
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(more) = paths.len().checked_sub(CHANGED_SHOWN)
        && more > 0
    {
        let _ = write!(text, " and {more} more");
    }
    text
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use fanfare::testing::{Outcome, Recorder};

    use super::*;

    fn step(reporter: &Reporter, step: &'static str, ok: bool) {
        reporter.emit(&Event::StepStarted {
            step,
            child_output: false,
        });
        let took = Duration::from_millis(3);
        reporter.emit(&match ok {
            true => Event::StepFinished { step, took },
            false => Event::StepFailed { step, took },
        });
    }

    #[test]
    fn each_build_is_one_of_the_watch() {
        let recorder = Recorder::new();
        let shown = Shown::new(&recorder);
        let out = Out::Watch(shown.clone());
        let reporter = out.reporter();

        let building = out.build(None);
        step(&reporter, "styles", true);
        building.ok(&Report::default(), false, None);
        out.serving(&["http://127.0.0.1:8080/".into()], &[], &[".".into()]);

        let changed: Vec<PathBuf> = ["a.scss", "b.rs", "c.rs", "d.rs"].map(Into::into).into();
        let building = out.build(Some(&changed));
        reporter.emit(&Event::Changed(&changed));
        step(&reporter, "styles", false);
        building.failed(&Error::Html("no closing tag".into()));
        reporter.emit(&Event::BuildFailed("no closing tag"));

        let building = out.build(Some(&changed[..1]));
        building.ok(&Report::default(), true, Some(2));
        out.unread(&["notes.md".into()]);
        shown.end(Ok::<_, std::io::Error>(())).unwrap();

        let described = recorder.end();
        let serve = described.task("serve");
        assert_eq!(serve.outcome(), Outcome::Ok);
        assert_eq!(serve.addresses(), ["http://127.0.0.1:8080/"]);
        assert!(described.warnings().is_empty());
        let builds = serve.builds();
        assert_eq!(builds.len(), 4);

        assert_eq!(builds[0].outcome(), Outcome::Ok);
        assert_eq!(builds[0].trigger(), None);
        assert_eq!(builds[0].result(), Some("dev"));
        assert_eq!(builds[0].step("compiling styles").outcome(), Outcome::Ok);

        assert_eq!(builds[1].outcome(), Outcome::Failed);
        assert_eq!(
            builds[1].trigger(),
            Some("a.scss, b.rs, c.rs and 1 more changed")
        );
        assert!(builds[1].error().unwrap().contains("no closing tag"));
        assert_eq!(
            builds[1].step("compiling styles").outcome(),
            Outcome::Failed
        );

        assert_eq!(builds[2].trigger(), Some("a.scss changed"));
        assert_eq!(builds[2].result(), Some("release, reloaded 2 pages"));

        assert_eq!(builds[3].trigger(), Some("notes.md changed"));
        assert_eq!(builds[3].outcome(), Outcome::Skipped("no step reads it"));
    }

    #[test]
    fn warnings_outside_of_builds_are_the_watch_s_and_proxy_errors_are_held_back() {
        let recorder = Recorder::new();
        let shown = Shown::new(&recorder);
        let out = Out::Watch(shown.clone());
        let reporter = out.reporter();
        reporter.emit(&Event::Warning("watch error: gone"));
        for _ in 0..3 {
            reporter.emit(&Event::ProxyError("backend down"));
        }
        shown.end(Ok::<_, std::io::Error>(())).unwrap();

        let described = recorder.end();
        assert_eq!(
            described.task("serve").warnings(),
            ["watch error: gone", "proxy: backend down"]
        );
    }

    #[test]
    fn serving_only_waits_for_changes_when_told_to() {
        for waits in [false, true] {
            let recorder = Recorder::new();
            let shown = Shown::new(&recorder);
            let out = Out::Watch(shown.clone());
            out.build(None).ok(&Report::default(), false, None);
            out.serving(&["http://127.0.0.1:8080/".into()], &[], &[]);

            if waits {
                out.waiting();
            }

            shown.end(Ok::<_, std::io::Error>(())).unwrap();
            let described = recorder.end().to_string();
            assert_eq!(described.contains("waiting for changes"), waits);
        }
    }

    #[test]
    fn serving_ends_with_its_error() {
        let recorder = Recorder::new();
        let shown = Shown::new(&recorder);
        let out = Out::Watch(shown.clone());
        out.build(None).fail();
        let result = shown.end(Err::<(), _>(std::io::Error::other("no such file")));
        assert!(result.is_err());

        let described = recorder.end();
        let serve = described.task("serve");
        assert_eq!(serve.outcome(), Outcome::Failed);
        assert_eq!(serve.error(), Some("no such file"));
        assert_eq!(serve.builds()[0].outcome(), Outcome::Failed);
    }
}
