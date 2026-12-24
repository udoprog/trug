//! `trug modules outdated`: the `[[module]]` crates whose locked version is behind what
//! crates.io publishes.

use std::path::Path;

use serde::Deserialize;
use terrarium_core::Filesystem;

use super::{Error, LOCK_FILE, PACKAGE};
use crate::config::Module;
use crate::packages::normalize;

/// The crates.io sparse index.
const INDEX: &str = "https://index.crates.io";

/// One registry module and the versions it could be at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outdated {
    pub package: String,
    /// Its `version` in `Trug.toml`.
    pub requirement: String,
    /// The version `Trug.lock` pins; `None` before the first build or update.
    pub locked: Option<String>,
    /// The newest published version `requirement` allows, which `trug modules update` moves to.
    pub compatible: Option<String>,
    /// The newest published version, prereleases left out.
    pub latest: Option<String>,
}

impl Outdated {
    /// Whether `trug modules update` would move it.
    pub fn updatable(&self) -> bool {
        newer(self.compatible.as_deref(), self.locked.as_deref())
    }

    /// Whether the newest release is outside `requirement`, so only editing `Trug.toml`
    /// reaches it.
    pub fn behind_requirement(&self) -> bool {
        newer(self.latest.as_deref(), self.compatible.as_deref())
    }
}

/// Whether `a` is a newer version than `b`; a missing `b` is older than any `a`.
fn newer(a: Option<&str>, b: Option<&str>) -> bool {
    let parse = |v: Option<&str>| v.and_then(|v| semver::Version::parse(v).ok());
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => a > b,
        (Some(_), None) => b.is_none(),
        _ => false,
    }
}

/// Every module `Trug.toml` takes from crates.io, in order, with its locked, compatible and
/// latest versions. Path modules are left out. Asks the crates.io index once per module.
pub fn outdated(fs: &Filesystem, root: &Path, modules: &[Module]) -> Result<Vec<Outdated>, Error> {
    let lock_path = root.join(LOCK_FILE);
    let lock = match fs.read_to_string(&lock_path) {
        Ok(text) => Some(
            toml::from_str::<Lock>(&text)
                .map_err(|e| Error::Registry(format!("{}: {e}", lock_path.display())))?,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(Error::Io(lock_path, e)),
    };
    let client = crate::tools::client().map_err(Error::Registry)?;
    let mut seen = Vec::new();
    let mut rows = Vec::new();
    for module in modules {
        let Some(requirement) = &module.version else {
            continue;
        };
        let key = normalize(&module.package);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let url = format!("{INDEX}/{}", index_path(&module.package)?);
        let response = crate::tools::get(&client, &url)
            .map_err(Error::Registry)?
            .ok_or_else(|| {
                Error::Registry(format!("{}: not found on crates.io", module.package))
            })?;
        let index = response
            .text()
            .map_err(|e| Error::Registry(format!("{url}: {e}")))?;
        let (compatible, latest) = newest(&index, requirement)?;
        rows.push(Outdated {
            package: module.package.clone(),
            requirement: requirement.clone(),
            locked: lock.as_ref().and_then(|l| l.locked(&module.package)),
            compatible,
            latest,
        });
    }
    Ok(rows)
}

/// The path of `name`'s file in a sparse index.
pub fn index_path(name: &str) -> Result<String, Error> {
    let name = name.to_ascii_lowercase();
    let bad = || Error::Config(format!("{name}: not a crate name"));
    if name.is_empty() || !name.is_ascii() {
        return Err(bad());
    }
    Ok(match name.len() {
        1 => format!("1/{name}"),
        2 => format!("2/{name}"),
        3 => format!("3/{}/{name}", name.get(..1).ok_or_else(bad)?),
        _ => format!(
            "{}/{}/{name}",
            name.get(..2).ok_or_else(bad)?,
            name.get(2..4).ok_or_else(bad)?
        ),
    })
}

/// The newest unyanked versions in a sparse index file: the newest `requirement` allows, and
/// the newest release.
pub fn newest(index: &str, requirement: &str) -> Result<(Option<String>, Option<String>), Error> {
    #[derive(Deserialize)]
    struct Entry {
        vers: String,
        #[serde(default)]
        yanked: bool,
    }
    let req = semver::VersionReq::parse(requirement)
        .map_err(|e| Error::Config(format!("version = \"{requirement}\": {e}")))?;
    let mut compatible: Option<semver::Version> = None;
    let mut latest: Option<semver::Version> = None;
    for line in index.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(entry) = serde_json::from_str::<Entry>(line) else {
            continue;
        };
        let Ok(version) = semver::Version::parse(&entry.vers) else {
            continue;
        };
        if entry.yanked {
            continue;
        }
        if req.matches(&version) && compatible.as_ref().is_none_or(|c| version > *c) {
            compatible = Some(version.clone());
        }
        if version.pre.is_empty() && latest.as_ref().is_none_or(|l| version > *l) {
            latest = Some(version);
        }
    }
    Ok((
        compatible.map(|v| v.to_string()),
        latest.map(|v| v.to_string()),
    ))
}

/// The parts of `Trug.lock` (cargo's lock format) that say which version a module is at.
#[derive(Debug, Deserialize)]
pub struct Lock {
    #[serde(default)]
    package: Vec<LockPackage>,
}

#[derive(Debug, Deserialize)]
struct LockPackage {
    name: String,
    version: String,
    #[serde(default)]
    dependencies: Vec<String>,
}

impl Lock {
    /// The version the hidden package depends on `package` at.
    pub fn locked(&self, package: &str) -> Option<String> {
        let key = normalize(package);
        let root = self.package.iter().find(|p| p.name == PACKAGE)?;
        // An entry is `name`, `name version` or `name version (source)`; the version is only
        // given when the lock has several of that name.
        let dependency = root.dependencies.iter().find_map(|d| {
            let mut parts = d.split(' ');
            let name = parts.next()?;
            (normalize(name) == key).then(|| (name, parts.next()))
        })?;
        match dependency {
            (_, Some(version)) => Some(version.to_owned()),
            (name, None) => self
                .package
                .iter()
                .find(|p| p.name == name)
                .map(|p| p.version.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_paths() {
        assert_eq!(index_path("a").unwrap(), "1/a");
        assert_eq!(index_path("ab").unwrap(), "2/ab");
        assert_eq!(index_path("abc").unwrap(), "3/a/abc");
        assert_eq!(
            index_path("Reinstallme-Trug").unwrap(),
            "re/in/reinstallme-trug"
        );
        assert!(index_path("").is_err());
    }

    #[test]
    fn newest_skips_yanked_and_prereleases() {
        let index = [
            r#"{"name":"m","vers":"0.1.0","yanked":false}"#,
            r#"{"name":"m","vers":"0.1.3","yanked":false}"#,
            r#"{"name":"m","vers":"0.1.4","yanked":true}"#,
            r#"{"name":"m","vers":"0.2.0","yanked":false}"#,
            r#"{"name":"m","vers":"0.3.0-alpha.1","yanked":false}"#,
            "not json",
        ]
        .join("\n");
        assert_eq!(
            newest(&index, "0.1").unwrap(),
            (Some("0.1.3".into()), Some("0.2.0".into()))
        );
        assert_eq!(
            newest(&index, "^0.3.0-alpha").unwrap(),
            (Some("0.3.0-alpha.1".into()), Some("0.2.0".into()))
        );
        assert_eq!(newest(&index, "1").unwrap(), (None, Some("0.2.0".into())));
        assert!(newest(&index, "not a requirement").is_err());
    }

    #[test]
    fn locked_versions() {
        let lock: Lock = toml::from_str(
            r#"
version = 4

[[package]]
name = "dep"
version = "1.0.0"

[[package]]
name = "dep"
version = "2.0.0"

[[package]]
name = "reinstallme-trug"
version = "0.1.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
dependencies = ["dep 1.0.0"]

[[package]]
name = "trug-modules"
version = "0.0.0"
dependencies = ["dep 2.0.0", "reinstallme-trug"]
"#,
        )
        .unwrap();
        assert_eq!(lock.locked("reinstallme-trug").as_deref(), Some("0.1.0"));
        assert_eq!(lock.locked("reinstallme_trug").as_deref(), Some("0.1.0"));
        assert_eq!(lock.locked("dep").as_deref(), Some("2.0.0"));
        assert_eq!(lock.locked("other"), None);
    }

    #[test]
    fn what_is_behind() {
        let row = |locked: Option<&str>, compatible: &str, latest: &str| Outdated {
            package: "m".into(),
            requirement: "0.1".into(),
            locked: locked.map(Into::into),
            compatible: Some(compatible.into()),
            latest: Some(latest.into()),
        };
        let current = row(Some("0.1.3"), "0.1.3", "0.1.3");
        assert!(!current.updatable() && !current.behind_requirement());
        let drifted = row(Some("0.1.0"), "0.1.3", "0.1.3");
        assert!(drifted.updatable() && !drifted.behind_requirement());
        let pinned = row(Some("0.1.3"), "0.1.3", "0.2.0");
        assert!(!pinned.updatable() && pinned.behind_requirement());
        assert!(row(None, "0.1.3", "0.1.3").updatable());
    }
}
