//! `trug update`: replaces the running binary with the latest GitHub release, through
//! [`reinstallme::reinstall`].

use std::error::Error as _;
use std::fmt;

use reinstallme::reinstall::{self, Check, Update};

use crate::report::{Event, Reporter};

/// The repository trug is released from.
const REPO: &str = "udoprog/trug";

/// Releases are tagged `trug-<version>`. The repository also releases other packages (such as
/// `trug-module-*`), whose tags are skipped since no version follows `trug-` in them.
const TAG_PREFIX: &str = "trug";

/// What [`update`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Updated {
    /// The running trug is the latest release.
    UpToDate { current: String },
    /// The running trug was replaced.
    Updated { from: String, to: String },
}

impl fmt::Display for Updated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Updated::UpToDate { current } => write!(f, "trug {current} is up to date"),
            Updated::Updated { from, to } => write!(f, "trug updated from {from} to {to}"),
        }
    }
}

/// Updates the running trug to the latest release, unless it is already up to date.
pub fn update(reporter: &Reporter) -> Result<Updated, String> {
    let update = Update::new("trug", REPO, env!("CARGO_PKG_VERSION"))
        .tag_prefix(TAG_PREFIX)
        .reporter(forward(reporter.clone()));
    match update.check().map_err(message)? {
        Check::UpToDate { current, .. } => Ok(Updated::UpToDate {
            current: current.to_string(),
        }),
        Check::Available(pending) => {
            let (from, to) = (pending.current().to_owned(), pending.latest().to_owned());
            pending.install().map_err(|e| {
                reporter.emit(&Event::DownloadFailed { name: "trug" });
                message(e)
            })?;
            Ok(Updated::Updated { from, to })
        }
    }
}

/// A library reporter sending its download events on to trug's `reporter`.
fn forward(reporter: Reporter) -> reinstall::Reporter {
    reinstall::Reporter::new(move |event| {
        if let Some(event) = translate(event) {
            reporter.emit(&event);
        }
    })
}

/// trug's event for the library's `event`, if it has one.
fn translate<'a>(event: &reinstall::Event<'a>) -> Option<Event<'a>> {
    match *event {
        reinstall::Event::Downloading { name, version, .. } => {
            Some(Event::Downloading { name, version })
        }
        reinstall::Event::DownloadProgress { name, done, total } => {
            Some(Event::DownloadProgress { name, done, total })
        }
        reinstall::Event::Downloaded { name, version } => Some(Event::Downloaded { name, version }),
        _ => None,
    }
}

/// `error` with its sources, as one line.
fn message(error: reinstall::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use reinstallme::reinstall::{Release, latest};

    fn releases(tags: &[&str]) -> Vec<Release> {
        let list: Vec<String> = tags
            .iter()
            .map(|tag| format!(r#"{{"tag_name": "{tag}", "assets": []}}"#))
            .collect();
        serde_json::from_str(&format!("[{}]", list.join(","))).unwrap()
    }

    fn newest(tags: &[&str]) -> Option<String> {
        let list = releases(tags);
        latest(&list, TAG_PREFIX).map(|r| r.version(TAG_PREFIX).to_owned())
    }

    #[test]
    fn picks_trug_releases_over_modules() {
        let list = ["trug-module-0.2.0", "trug-0.1.5", "trug-0.1.4", "0.1.4"];
        assert_eq!(newest(&list).as_deref(), Some("0.1.5"));
        assert_eq!(newest(&["trug-module-0.1.1"]), None);
    }

    #[test]
    fn falls_back_to_bare_legacy_tags() {
        assert_eq!(
            newest(&["trug-module-0.2.0", "0.1.3", "0.1.10"]).as_deref(),
            Some("0.1.10")
        );
    }

    #[test]
    fn forwards_download_events() {
        let downloading = reinstall::Event::Downloading {
            name: "trug",
            version: "0.2.0",
            total: Some(10),
        };
        assert!(matches!(
            translate(&downloading),
            Some(Event::Downloading {
                name: "trug",
                version: "0.2.0"
            })
        ));
        let progress = reinstall::Event::DownloadProgress {
            name: "trug",
            done: 5,
            total: Some(10),
        };
        assert!(matches!(
            translate(&progress),
            Some(Event::DownloadProgress {
                name: "trug",
                done: 5,
                total: Some(10)
            })
        ));
        let extracting = reinstall::Event::Extracting { name: "trug" };
        assert!(translate(&extracting).is_none());
    }
}
