//! Ends a build early, along with the programs it runs.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a program has to end once asked to, before it is killed.
const GRACE: Duration = Duration::from_secs(3);

/// The longest between two looks at whether a program has ended.
const POLL: Duration = Duration::from_millis(20);

/// Stops builds: once stopped, what they run is ended and nothing more is started. Clones
/// share it.
#[derive(Clone, Default)]
pub struct Stop(Arc<Shared>);

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    stopped: Condvar,
}

#[derive(Default)]
struct State {
    is_stopped: bool,
    next: u64,
    /// The programs which run, by a number of their own: a process id is reused.
    running: BTreeMap<u64, Child>,
}

/// The same whatever it is of: it says nothing of how a build goes.
impl fmt::Debug for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Stop")
    }
}

impl Stop {
    fn state(&self) -> MutexGuard<'_, State> {
        let state = self.0.state.lock();
        state.unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for `time`, or until stopped.
    fn wait<'a>(&self, state: MutexGuard<'a, State>, time: Duration) -> MutexGuard<'a, State> {
        let waited = self.0.stopped.wait_timeout(state, time);
        waited.unwrap_or_else(PoisonError::into_inner).0
    }

    pub fn is_stopped(&self) -> bool {
        self.state().is_stopped
    }

    /// Starts nothing more, asks the programs which run to end, and waits until they have. One
    /// which takes too long is killed.
    pub fn stop(&self) {
        let mut state = self.state();
        state.is_stopped = true;
        self.0.stopped.notify_all();
        for child in state.running.values_mut() {
            if let Ok(None) = child.try_wait() {
                ask_to_end(child);
            }
        }
        let start = Instant::now();
        loop {
            let running = state.running.values_mut();
            let mut running = running.filter_map(|child| match child.try_wait() {
                Ok(None) => Some(child),
                _ => None,
            });
            let Some(first) = running.next() else {
                return;
            };
            if start.elapsed() >= GRACE {
                let _ = first.kill();
                for child in running {
                    let _ = child.kill();
                }
                return;
            }
            drop(running);
            state = self.wait(state, POLL);
        }
    }

    /// Starts `command`, unless stopped.
    pub(crate) fn spawn(&self, command: &mut Command) -> io::Result<Running> {
        // Held while it starts, so that it is either refused or ended by `stop`.
        let mut state = self.state();
        if state.is_stopped {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        let mut child = command.spawn()?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let id = state.next;
        state.next = id.wrapping_add(1);
        state.running.insert(id, child);
        Ok(Running {
            stop: self.clone(),
            id,
            stdout,
            stderr,
        })
    }

    /// Runs `command` as [`Command::status`] does.
    pub(crate) fn status(&self, command: &mut Command) -> io::Result<ExitStatus> {
        self.spawn(command)?.wait()
    }

    /// Runs `command` as [`Command::output`] does, without any input.
    pub(crate) fn output(&self, command: &mut Command) -> io::Result<Output> {
        command.stdin(Stdio::null());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut running = self.spawn(command)?;
        let (stdout, stderr) = (running.stdout.take(), running.stderr.take());
        let (stdout, stderr) = std::thread::scope(|scope| {
            let stderr = std::thread::Builder::new().spawn_scoped(scope, || read(stderr))?;
            let stdout = read(stdout)?;
            let stderr = stderr
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("cannot read its stderr")))?;
            io::Result::Ok((stdout, stderr))
        })?;
        Ok(Output {
            status: running.wait()?,
            stdout,
            stderr,
        })
    }
}

fn read(from: Option<impl io::Read>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(mut from) = from {
        from.read_to_end(&mut bytes)?;
    }
    Ok(bytes)
}

/// Asks `child`, which has not been waited for, to end. It may have children of its own, which
/// it only gets to end when it isn't killed.
fn ask_to_end(child: &mut Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: only sends a signal. The process id is the child's until it is waited for.
        if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
            return;
        }
    }
    let _ = child.kill();
}

/// A program a build runs, killed when dropped before it has ended.
pub(crate) struct Running {
    stop: Stop,
    id: u64,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}

impl Running {
    /// Waits until it has ended.
    pub fn wait(self) -> io::Result<ExitStatus> {
        let mut time = Duration::from_millis(1);
        let mut state = self.stop.state();
        loop {
            let Some(child) = state.running.get_mut(&self.id) else {
                return Err(io::ErrorKind::NotFound.into());
            };
            if let Some(status) = child.try_wait()? {
                state.running.remove(&self.id);
                return Ok(status);
            }
            // Others get to start and stop programs meanwhile.
            state = self.stop.wait(state, time);
            time = time.saturating_mul(2).min(POLL);
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let child = self.stop.state().running.remove(&self.id);
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLEEP: &str = "TRUG_TEST_SLEEP";

    /// Not a test: the program the tests below run.
    #[test]
    #[ignore]
    fn program() {
        if std::env::var_os(SLEEP).is_some() {
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    fn command() -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "stop::tests::program", "--ignored"]);
        command.stdin(Stdio::null()).stdout(Stdio::null());
        command
    }

    #[test]
    fn programs_run_to_their_end_unless_stopped() {
        let stop = Stop::default();
        assert!(stop.status(&mut command()).unwrap().success());
        let output = stop.output(&mut command()).unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));

        let start = Instant::now();
        let running = stop.spawn(command().env(SLEEP, "1")).unwrap();
        let waiting = std::thread::spawn(move || running.wait());
        let of_another = Stop::default();
        let other = of_another.spawn(command().env(SLEEP, "1")).unwrap();
        stop.stop();
        assert!(!waiting.join().unwrap().unwrap().success());
        assert!(start.elapsed() < Duration::from_secs(20));
        assert!(stop.state().running.is_empty());

        let refused = stop.status(&mut command()).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::Interrupted);
        // Not one of its own.
        let mut state = of_another.state();
        let child = state.running.values_mut().next().unwrap();
        assert!(child.try_wait().unwrap().is_none());
        drop(state);
        drop(other);
    }
}
