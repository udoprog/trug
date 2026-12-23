#![allow(dead_code)]

use std::path::PathBuf;

use trug::Query;

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

pub fn query(name: &str) -> Query {
    Query {
        manifest_path: Some(fixture(name).join("Cargo.toml")),
        offline: true,
        ..Query::default()
    }
}

/// The address `trug serve`'s line says it serves at.
pub fn url(line: &str) -> String {
    let url = line
        .split_whitespace()
        .find(|word| word.starts_with("http://"));
    url.unwrap_or_else(|| panic!("no URL in {line:?}"))
        .to_owned()
}

/// A running `trug serve`, its stderr read line by line on a thread; killed on drop.
pub struct Serve {
    child: std::process::Child,
    lines: std::sync::mpsc::Receiver<String>,
    pub seen: String,
}

impl Serve {
    pub fn spawn(mut command: std::process::Command) -> Self {
        let mut child = command
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            lines,
            seen: String::new(),
        }
    }

    /// Waits for a stderr line containing `text` and returns it.
    pub fn wait_for(&mut self, text: &str) -> String {
        let deadline = std::time::Instant::now()
            .checked_add(std::time::Duration::from_secs(180))
            .unwrap();
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    self.seen.push_str(&line);
                    self.seen.push('\n');
                    if line.contains(text) {
                        return line;
                    }
                }
                Err(_) => panic!("no {text:?} in:\n{}", self.seen),
            }
        }
    }
}

impl Serve {
    /// Sends it `signal`, and returns how it ended and how long that took.
    #[cfg(unix)]
    pub fn end_with(
        &mut self,
        signal: libc::c_int,
    ) -> (std::process::ExitStatus, std::time::Duration) {
        let start = std::time::Instant::now();
        assert!(self.child.try_wait().unwrap().is_none(), "{}", self.seen);
        // It has not been waited for, so the id is still its own.
        let pid = libc::pid_t::try_from(self.child.id()).unwrap();
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        while start.elapsed() < std::time::Duration::from_secs(60) {
            if let Some(status) = self.child.try_wait().unwrap() {
                return (status, start.elapsed());
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("still running after signal {signal}:\n{}", self.seen);
    }

    /// Asserts no stderr line containing `text` arrives for `quiet`.
    pub fn expect_none(&mut self, text: &str, quiet: std::time::Duration) {
        let deadline = std::time::Instant::now().checked_add(quiet).unwrap();
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    self.seen.push_str(&line);
                    self.seen.push('\n');
                    assert!(
                        !line.contains(text),
                        "unexpected {text:?} in:\n{}",
                        self.seen
                    );
                }
                Err(_) => return,
            }
        }
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
