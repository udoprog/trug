//! `trug update`: replaces the running binary with the latest GitHub release.

use std::env::consts::{ARCH, EXE_SUFFIX, OS};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::report::{Event, Reporter};
use crate::tools::{Progress, client, download, extract, get};

/// All releases, newest first. The repository also releases other packages
/// (such as `trug-module-*`), so `/releases/latest` may not be trug's.
const RELEASES: &str = "https://api.github.com/repos/udoprog/trug/releases?per_page=100";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// Updates the running trug to the latest release, unless it is already up to date.
pub fn update(reporter: &Reporter) -> Result<(), String> {
    let current = env!("CARGO_PKG_VERSION");
    let client = client()?;
    let text = get(&client, RELEASES)?
        .ok_or("no release found")?
        .text()
        .map_err(|e| format!("{RELEASES}: {e}"))?;
    let releases: Vec<Release> =
        serde_json::from_str(&text).map_err(|e| format!("{RELEASES}: {e}"))?;
    let (release, latest) = latest_release(&releases).ok_or("no trug release found")?;
    if !is_newer(latest, current)? {
        println!("trug {current} is up to date");
        return Ok(());
    }
    let asset = select_asset(&release.assets, ARCH, OS)?;
    let exe = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| format!("current executable: {e}"))?;
    let dir = exe.parent().ok_or("current executable has no directory")?;
    let work = dir.join(format!(".trug-update{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let name = asset.name.as_str();
    reporter.emit(&Event::Downloading {
        name,
        version: latest,
    });
    let result = (|| {
        let archive = work.join(&asset.name);
        let progress = Progress::new(reporter, name);
        download(&client, &asset.browser_download_url, &archive, &progress)
            .inspect_err(|_| reporter.emit(&Event::DownloadFailed { name }))?;
        reporter.emit(&Event::Downloaded {
            name,
            version: latest,
        });
        let new = work.join(format!("trug{EXE_SUFFIX}"));
        extract_binary(&archive, &new)?;
        replace(&new, &exe)
    })();
    let _ = fs::remove_dir_all(&work);
    result?;
    println!("trug updated from {current} to {latest}");
    Ok(())
}

/// The trug version a release tag names: `trug-<version>`, or a bare legacy
/// `<version>` (optionally `v`-prefixed). Other packages' tags give `None`.
fn tag_version(tag: &str) -> Option<&str> {
    let version = tag.strip_prefix("trug-").unwrap_or(tag);
    let version = version.strip_prefix('v').unwrap_or(version);
    parse_version(version).is_ok().then_some(version)
}

/// The newest published trug release and its version, skipping drafts,
/// prereleases and other packages' releases.
fn latest_release(releases: &[Release]) -> Option<(&Release, &str)> {
    releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| Some((r, tag_version(&r.tag_name)?)))
        .max_by(|(_, a), (_, b)| parse_version(a).ok().cmp(&parse_version(b).ok()))
}

/// Whether the dotted numeric version `latest` is newer than `current`.
fn is_newer(latest: &str, current: &str) -> Result<bool, String> {
    Ok(parse_version(latest)? > parse_version(current)?)
}

fn parse_version(version: &str) -> Result<Vec<u64>, String> {
    let mut parts = version
        .split('.')
        .map(|p| {
            p.parse::<u64>()
                .map_err(|_| format!("bad version `{version}`"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    while parts.len() > 1 && parts.last() == Some(&0) {
        parts.pop();
    }
    Ok(parts)
}

/// The asset named `trug-<version>-<arch>-<os>.<ext>` for this platform.
fn select_asset<'a>(assets: &'a [Asset], arch: &str, os: &str) -> Result<&'a Asset, String> {
    let ext = if os == "windows" { "zip" } else { "tar.gz" };
    let suffix = format!("-{arch}-{os}.{ext}");
    assets
        .iter()
        .find(|a| a.name.starts_with("trug-") && a.name.ends_with(&suffix))
        .ok_or_else(|| format!("no prebuilt trug for {arch}-{os}"))
}

fn extract_binary(archive: &Path, to: &Path) -> Result<(), String> {
    let name = format!("trug{EXE_SUFFIX}");
    if archive.extension().is_some_and(|e| e == "zip") {
        let file = File::open(archive).map_err(|e| format!("{}: {e}", archive.display()))?;
        let mut zip = zip::ZipArchive::new(io::BufReader::new(file))
            .map_err(|e| format!("{}: {e}", archive.display()))?;
        let mut entry = zip
            .by_name(&name)
            .map_err(|e| format!("{}: {name}: {e}", archive.display()))?;
        let mut out = File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
        io::copy(&mut entry, &mut out).map_err(|e| format!("{}: {e}", to.display()))?;
        return Ok(());
    }
    let dir = to.parent().unwrap_or(Path::new("."));
    let out = dir.join("extracted");
    let found = extract(archive, 0, &out, &|rel| {
        (rel == Path::new(&name)).then(|| rel.to_owned())
    })?;
    if found == 0 {
        return Err(format!("{}: no {name} in the archive", archive.display()));
    }
    fs::rename(out.join(&name), to).map_err(|e| format!("{}: {e}", to.display()))
}

/// Renames `new` over `exe`; on windows the running exe is first moved aside to `trug.old.exe`.
fn replace(new: &Path, exe: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(new, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("{}: {e}", new.display()))?;
    }
    let error = |e: io::Error| format!("{}: {e}", exe.display());
    if cfg!(windows) {
        let old: PathBuf = exe.with_file_name("trug.old.exe");
        let _ = fs::remove_file(&old);
        fs::rename(exe, &old).map_err(error)?;
        if let Err(e) = fs::rename(new, exe) {
            let _ = fs::rename(&old, exe);
            return Err(error(e));
        }
        return Ok(());
    }
    fs::rename(new, exe).map_err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets(names: &[&str]) -> Vec<Asset> {
        names
            .iter()
            .map(|n| Asset {
                name: n.to_string(),
                browser_download_url: format!("https://example.com/{n}"),
            })
            .collect()
    }

    #[test]
    fn compares_versions_numerically() {
        assert!(is_newer("0.1.1", "0.1.0").unwrap());
        assert!(is_newer("0.10.0", "0.9.9").unwrap());
        assert!(is_newer("1.0", "0.9.9").unwrap());
        assert!(!is_newer("0.1.0", "0.1.0").unwrap());
        assert!(!is_newer("0.1", "0.1.0").unwrap());
        assert!(!is_newer("0.0.9", "0.1.0").unwrap());
        assert!(is_newer("x", "0.1.0").is_err());
    }

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.to_string(),
            draft: false,
            prerelease: false,
            assets: Vec::new(),
        }
    }

    fn latest(releases: &[Release]) -> Option<&str> {
        latest_release(releases).map(|(_, v)| v)
    }

    #[test]
    fn reads_versions_from_tags() {
        assert_eq!(tag_version("trug-0.1.5"), Some("0.1.5"));
        assert_eq!(tag_version("0.1.4"), Some("0.1.4"));
        assert_eq!(tag_version("v0.1.0"), Some("0.1.0"));
        assert_eq!(tag_version("trug-module-0.1.1"), None);
        assert_eq!(tag_version("other-1.0.0"), None);
    }

    #[test]
    fn picks_the_newest_trug_release() {
        let list = [
            release("trug-module-0.2.0"),
            release("trug-0.1.5"),
            release("trug-0.1.4"),
            release("0.1.4"),
        ];
        assert_eq!(latest(&list), Some("0.1.5"));
        let bare = [release("0.1.3"), release("0.1.10"), release("0.1.2")];
        assert_eq!(latest(&bare), Some("0.1.10"));
        let mixed = [release("trug-0.2.0"), release("0.1.4")];
        assert_eq!(latest(&mixed), Some("0.2.0"));
        assert_eq!(latest(&[release("trug-module-0.1.1")]), None);
        assert_eq!(latest(&[]), None);
    }

    #[test]
    fn skips_drafts_and_prereleases() {
        let mut draft = release("trug-0.3.0");
        draft.draft = true;
        let mut pre = release("trug-0.2.0");
        pre.prerelease = true;
        assert_eq!(latest(&[draft, pre, release("trug-0.1.5")]), Some("0.1.5"));
    }

    #[test]
    fn parses_the_release_list() {
        let json = r#"[
            {"tag_name": "trug-module-0.1.1", "draft": false, "prerelease": false, "assets": []},
            {"tag_name": "trug-0.1.5", "draft": false, "prerelease": false, "assets": [
                {"name": "trug-0.1.5-x86_64-linux.tar.gz",
                 "browser_download_url": "https://example.com/trug-0.1.5-x86_64-linux.tar.gz"}
            ]}
        ]"#;
        let list: Vec<Release> = serde_json::from_str(json).unwrap();
        let (release, version) = latest_release(&list).unwrap();
        assert_eq!(version, "0.1.5");
        let asset = select_asset(&release.assets, "x86_64", "linux").unwrap();
        assert_eq!(asset.name, "trug-0.1.5-x86_64-linux.tar.gz");
    }

    #[test]
    fn selects_the_platform_asset() {
        let list = assets(&[
            "trug-0.2.0-x86_64-linux.tar.gz",
            "trug-0.2.0-aarch64-macos.tar.gz",
            "trug-0.2.0-x86_64-windows.zip",
            "checksums.txt",
        ]);
        let name = |arch, os| select_asset(&list, arch, os).map(|a| a.name.as_str());
        assert_eq!(
            name("x86_64", "linux"),
            Ok("trug-0.2.0-x86_64-linux.tar.gz")
        );
        assert_eq!(
            name("aarch64", "macos"),
            Ok("trug-0.2.0-aarch64-macos.tar.gz")
        );
        assert_eq!(
            name("x86_64", "windows"),
            Ok("trug-0.2.0-x86_64-windows.zip")
        );
        assert_eq!(
            name("aarch64", "linux"),
            Err("no prebuilt trug for aarch64-linux".to_string())
        );
        assert!(name("x86_64", "macos").is_err());
    }
}
