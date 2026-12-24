//! Build tools trug finds on `PATH` or downloads into its cache: wasm-opt and wasm-bindgen.

use std::env::consts::{ARCH, EXE_SUFFIX, OS};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

use crate::build::cache_dir;
use crate::report::{Event, Reporter, command_line};
use crate::stop::Stop;

/// The binaryen release wasm-opt is downloaded from; the sha256 of its archives change with it.
pub const BINARYEN_VERSION: &str = "version_134.a";

/// How long a download may go without receiving anything.
const STALLED: Duration = Duration::from_secs(60);

/// The platform in the name of [`BINARYEN_VERSION`]'s archive, and that archive's sha256. A
/// published checksum file would only say what the same server says.
fn binaryen_platform(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    Some(match (os, arch) {
        ("linux", "x86_64") => (
            "x86_64-linux",
            "1d36402f83ccef82f7d53ed5cc4a1f55b73b4e9e141e469397cdcdc33d46f6dd",
        ),
        ("linux", "aarch64") => (
            "aarch64-linux",
            "9dee1c7735f4aaff2a18bd62b6087147f49dff66e709de436ffa7560a208c4df",
        ),
        ("macos", "x86_64") => (
            "x86_64-macos",
            "d79456af91d338282f04bce729445c84da569442b91fb1f0eab2c94175ed99ac",
        ),
        ("macos", "aarch64") => (
            "arm64-macos",
            "59b85a599916ea2956cf2cd83d7daf26911b3aa695c2102bb1daf39b818d732c",
        ),
        ("windows", "x86_64") => (
            "x86_64-windows",
            "ef0abc38c2ff255e767709ee8796597bfb728f3eb5715eed9041b6398ac7ed16",
        ),
        ("windows", "aarch64") => (
            "arm64-windows",
            "f623aa770cf721a94c1894ba1f856585551a3187425151ffbefd4faea9e0d5f1",
        ),
        _ => return None,
    })
}

fn binaryen_url(version: &str, platform: &str) -> String {
    format!(
        "https://github.com/WebAssembly/binaryen/releases/download/{version}/binaryen-{version}-{platform}.tar.gz"
    )
}

fn bindgen_target(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        _ => return None,
    })
}

fn bindgen_url(version: &str, target: &str) -> String {
    format!(
        "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/{version}/wasm-bindgen-{version}-{target}.tar.gz"
    )
}

/// `wasm-opt` on `PATH`, else the cached binaryen one, else downloaded; `None` after a warning
/// when none can be had.
#[allow(
    clippy::disallowed_methods,
    reason = "installs programs to run, shared between processes"
)]
pub fn wasm_opt(reporter: &Reporter, stop: &Stop) -> Option<PathBuf> {
    let on_path = PathBuf::from("wasm-opt");
    let found = if runs(&on_path) {
        Ok(on_path)
    } else {
        cache_dir().map_err(|e| e.to_string()).and_then(|cache| {
            let root = cache.join("binaryen").join(BINARYEN_VERSION);
            let binary = root.join(format!("bin/wasm-opt{EXE_SUFFIX}"));
            // Installs rename into place, so an existing file is complete.
            cached_or_install(
                &root,
                reporter,
                || binary.is_file(),
                || install_wasm_opt(&root, reporter, stop),
            )?;
            Ok(binary)
        })
    };
    match found {
        Ok(path) => {
            reporter.emit(&Event::Tool {
                name: "wasm-opt",
                path: &path,
            });
            Some(path)
        }
        Err(error) => {
            reporter.emit(&Event::Warning(&format!(
                "{error}; release wasm is not optimized"
            )));
            None
        }
    }
}

fn install_wasm_opt(root: &Path, reporter: &Reporter, stop: &Stop) -> Result<(), String> {
    let (platform, sha256) = binaryen_platform(OS, ARCH)
        .ok_or_else(|| format!("no prebuilt wasm-opt for {OS}-{ARCH}"))?;
    let version = BINARYEN_VERSION
        .strip_prefix("version_")
        .unwrap_or(BINARYEN_VERSION);
    let name = "wasm-opt";
    reporter.emit(&Event::Downloading { name, version });
    let url = binaryen_url(BINARYEN_VERSION, platform);
    let progress = Progress::new(reporter, name, stop);
    install(
        &client()?,
        root,
        &url,
        &Checksum::Known(sha256),
        &progress,
        |rel| {
            let name = rel.file_name()?.to_str()?;
            let wanted = if rel.starts_with("bin") {
                name == format!("wasm-opt{EXE_SUFFIX}") || name.ends_with(".dll")
            } else {
                rel.starts_with("lib") && (name.ends_with(".dylib") || name.contains(".so"))
            };
            wanted.then(|| rel.to_owned())
        },
    )
    .inspect_err(|_| reporter.emit(&Event::DownloadFailed { name }))?;
    reporter.emit(&Event::Downloaded { name, version });
    Ok(())
}

/// Runs `install` unless `root` is `complete`. One process at a time does, holding a lock on a
/// file beside `root`; the others wait and use what it installed.
fn cached_or_install(
    root: &Path,
    reporter: &Reporter,
    complete: impl Fn() -> bool,
    install: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if complete() {
        return Ok(());
    }
    let _lock = lock(root, reporter)?;
    if complete() {
        return Ok(());
    }
    install()?;
    if !complete() {
        return Err(format!("{}: nothing usable was installed", root.display()));
    }
    Ok(())
}

/// Locks the installation at `root` until the file is dropped. The file stays: another process
/// may be waiting on it.
#[allow(
    clippy::disallowed_methods,
    reason = "installs programs to run, shared between processes"
)]
fn lock(root: &Path, reporter: &Reporter) -> Result<File, String> {
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let path = root.with_file_name(format!(".{name}.lock"));
    let error = |e: io::Error| format!("{}: {e}", path.display());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(error)?;
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(error)?;
    if let Err(fs::TryLockError::WouldBlock) = file.try_lock() {
        reporter.emit(&Event::Info(&format!(
            "waiting for another process to install {}",
            root.display()
        )));
        file.lock().map_err(error)?;
    }
    // Where files can't be locked, the rename into place still keeps each install whole.
    Ok(file)
}

/// wasm-bindgen at exactly `version`: on `PATH`, else cached, else downloaded, else
/// `cargo install`ed into the cache.
pub fn wasm_bindgen(version: &str, reporter: &Reporter, stop: &Stop) -> Result<PathBuf, String> {
    let path = find_bindgen(version, reporter, stop)?;
    reporter.emit(&Event::Tool {
        name: "wasm-bindgen",
        path: &path,
    });
    Ok(path)
}

fn find_bindgen(version: &str, reporter: &Reporter, stop: &Stop) -> Result<PathBuf, String> {
    let on_path = PathBuf::from("wasm-bindgen");
    if has_version(&on_path, version) {
        return Ok(on_path);
    }
    let cache = cache_dir().map_err(|e| e.to_string())?;
    let root = cache.join("wasm-bindgen").join(version);
    let cached = root.join(format!("bin/wasm-bindgen{EXE_SUFFIX}"));
    let complete = || has_version(&cached, version);
    cached_or_install(&root, reporter, complete, || {
        match download_bindgen(&root, version, reporter, stop) {
            Ok(()) if complete() => return Ok(()),
            Ok(()) => reporter.emit(&Event::Warning(&format!(
                "downloaded wasm-bindgen is not version {version}"
            ))),
            Err(error) => reporter.emit(&Event::Warning(&error)),
        }
        cargo_install_bindgen(&root, version, reporter, stop)
    })?;
    Ok(cached)
}

fn download_bindgen(
    root: &Path,
    version: &str,
    reporter: &Reporter,
    stop: &Stop,
) -> Result<(), String> {
    let target = bindgen_target(OS, ARCH)
        .ok_or_else(|| format!("no prebuilt wasm-bindgen for {OS}-{ARCH}"))?;
    let name = "wasm-bindgen";
    reporter.emit(&Event::Downloading { name, version });
    let url = bindgen_url(version, target);
    let binary = format!("wasm-bindgen{EXE_SUFFIX}");
    let progress = Progress::new(reporter, name, stop);
    install(
        &client()?,
        root,
        &url,
        &Checksum::Published(format!("{url}.sha256sum")),
        &progress,
        |rel| (rel == Path::new(&binary)).then(|| Path::new("bin").join(&binary)),
    )
    .inspect_err(|_| reporter.emit(&Event::DownloadFailed { name }))?;
    reporter.emit(&Event::Downloaded { name, version });
    Ok(())
}

fn cargo_install_bindgen(
    root: &Path,
    version: &str,
    reporter: &Reporter,
    stop: &Stop,
) -> Result<(), String> {
    reporter.emit(&Event::Installing {
        name: "wasm-bindgen-cli",
        version,
    });
    let mut command = Command::new("cargo");
    command
        .args([
            "install",
            "wasm-bindgen-cli",
            "--locked",
            "--force",
            "--version",
            version,
            "--root",
        ])
        .arg(root);
    let line = command_line(&command);
    reporter.emit(&Event::Command(&line));
    let status = stop
        .status(command.stdin(Stdio::null()))
        .map_err(|e| format!("`{line}`: {e}"))?;
    if !status.success() {
        return Err(format!("`{line}` failed: {status}"));
    }
    Ok(())
}

fn runs(binary: &Path) -> bool {
    Command::new(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn has_version(binary: &Path, version: &str) -> bool {
    Command::new(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout).trim() == format!("wasm-bindgen {version}")
        })
}

/// What a download's sha256 is checked against.
enum Checksum {
    Known(&'static str),
    /// The checksum file at this URL. Not every release has one, so without it there is only a
    /// warning.
    Published(String),
}

/// Downloads the tar.gz at `url`, checks it against `checksum`, and extracts the files `pick`
/// maps to a path into `root`, which replaces any previous `root` in one rename.
#[allow(
    clippy::disallowed_methods,
    reason = "installs programs to run, shared between processes"
)]
fn install(
    client: &reqwest::blocking::Client,
    root: &Path,
    url: &str,
    checksum: &Checksum,
    progress: &Progress<'_>,
    pick: impl Fn(&Path) -> Option<PathBuf>,
) -> Result<(), String> {
    let parent = root
        .parent()
        .ok_or_else(|| format!("{}: has no parent directory", root.display()))?;
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let tmp = parent.join(format!(".{name}.tmp{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let result = (|| {
        let archive = tmp.join("archive.tar.gz");
        let digest = download(client, url, &archive, progress)?;
        match checksum {
            Checksum::Known(sum) if checksum_matches(sum, &digest) => {}
            Checksum::Known(sum) => {
                return Err(format!("{url}: its sha256 is {digest}, not {sum}"));
            }
            Checksum::Published(checksum) => match get(client, checksum)? {
                Some(response) => {
                    let text = response.text().map_err(|e| format!("{checksum}: {e}"))?;
                    if !checksum_matches(&text, &digest) {
                        return Err(format!("{url}: sha256 does not match {checksum}"));
                    }
                }
                None => progress.reporter.emit(&Event::Warning(&format!(
                    "{url} was not checked: the release publishes no sha256 for it"
                ))),
            },
        }
        let out = tmp.join("out");
        if extract(&archive, 1, &out, &pick)? == 0 {
            return Err(format!("{url}: nothing to extract"));
        }
        let _ = fs::remove_dir_all(root);
        if let Err(error) = fs::rename(&out, root)
            && !root.is_dir()
        {
            return Err(format!("{}: {error}", root.display()));
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&tmp);
    result
}

/// The blocking client downloads use.
pub(crate) fn client() -> Result<reqwest::blocking::Client, String> {
    client_builder(STALLED).build().map_err(|e| e.to_string())
}

/// A client whose requests fail once nothing has arrived for `stalled`. The blocking client
/// starts its timeout anew for each read of a body, so it does not limit how long a download
/// takes.
fn client_builder(stalled: Duration) -> reqwest::blocking::ClientBuilder {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("trug/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .timeout(stalled)
}

/// `None` on 404.
pub(crate) fn get(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<Option<reqwest::blocking::Response>, String> {
    let response = client.get(url).send().map_err(|e| format!("{url}: {e}"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    response
        .error_for_status()
        .map(Some)
        .map_err(|e| format!("{url}: {e}"))
}

/// Reports how far a download has come, at most a few times a second.
pub(crate) struct Progress<'a> {
    reporter: &'a Reporter,
    name: &'a str,
    stop: Stop,
}

impl<'a> Progress<'a> {
    pub(crate) fn new(reporter: &'a Reporter, name: &'a str, stop: &Stop) -> Self {
        Self {
            reporter,
            name,
            stop: stop.clone(),
        }
    }
}

/// Streams `url` into `to`; returns its sha256.
#[allow(
    clippy::disallowed_methods,
    reason = "installs programs to run, shared between processes"
)]
pub(crate) fn download(
    client: &reqwest::blocking::Client,
    url: &str,
    to: &Path,
    progress: &Progress<'_>,
) -> Result<String, String> {
    let mut response = get(client, url)?.ok_or_else(|| format!("{url}: not found"))?;
    let mut file = File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 1 << 16];
    let total = response.content_length();
    let (mut done, mut last) = (0u64, Instant::now());
    let mut sent = None;
    let report = |done| {
        progress.reporter.emit(&Event::DownloadProgress {
            name: progress.name,
            done,
            total,
        });
    };
    loop {
        let n = response.read(&mut buf).map_err(|e| format!("{url}: {e}"))?;
        if progress.stop.is_stopped() {
            return Err(format!("{url}: stopped"));
        }
        if n == 0 {
            break;
        }
        let chunk = buf
            .get(..n)
            .ok_or_else(|| format!("{url}: read more than the buffer holds"))?;
        hasher.update(chunk);
        file.write_all(chunk)
            .map_err(|e| format!("{}: {e}", to.display()))?;
        done = done.saturating_add(n as u64);
        if last.elapsed() >= Duration::from_millis(100) {
            last = Instant::now();
            sent = Some(done);
            report(done);
        }
    }
    if sent != Some(done) {
        report(done);
    }
    Ok(hex(&hasher.finalize()))
}

/// Whether a `<hex>  <name>` checksum file names `digest`.
fn checksum_matches(text: &str, digest: &str) -> bool {
    text.split_whitespace()
        .next()
        .is_some_and(|sum| sum.eq_ignore_ascii_case(digest))
}

/// Extracts each regular file `pick` maps (by its path below the archive's first `skip`
/// directories) to a path under `out`; returns how many it extracted.
#[allow(
    clippy::disallowed_methods,
    reason = "installs programs to run, shared between processes"
)]
pub(crate) fn extract(
    archive: &Path,
    skip: usize,
    out: &Path,
    pick: &dyn Fn(&Path) -> Option<PathBuf>,
) -> Result<usize, String> {
    let error = |e: io::Error| format!("{}: {e}", archive.display());
    let file = File::open(archive).map_err(error)?;
    let mut tar = tar::Archive::new(GzDecoder::new(io::BufReader::new(file)));
    let mut count = 0usize;
    for entry in tar.entries().map_err(error)? {
        let mut entry = entry.map_err(error)?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(error)?.into_owned();
        let rel: PathBuf = path.components().skip(skip).collect();
        if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
            continue;
        }
        let Some(to) = pick(&rel) else {
            continue;
        };
        let to = out.join(to);
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        entry.unpack(&to).map_err(error)?;
        count = count.saturating_add(1);
    }
    Ok(count)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trug-tools-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn asset_names_follow_the_host() {
        let platform = |os, arch| binaryen_platform(os, arch).map(|(name, _)| name);
        assert_eq!(platform("linux", "x86_64"), Some("x86_64-linux"));
        assert_eq!(platform("macos", "aarch64"), Some("arm64-macos"));
        assert_eq!(platform("windows", "x86_64"), Some("x86_64-windows"));
        assert_eq!(platform("freebsd", "x86_64"), None);
        assert_eq!(
            binaryen_url("version_134.a", "x86_64-linux"),
            "https://github.com/WebAssembly/binaryen/releases/download/version_134.a/binaryen-version_134.a-x86_64-linux.tar.gz"
        );
        assert_eq!(
            bindgen_target("linux", "x86_64"),
            Some("x86_64-unknown-linux-musl")
        );
        assert_eq!(
            bindgen_target("macos", "aarch64"),
            Some("aarch64-apple-darwin")
        );
        assert_eq!(bindgen_target("linux", "riscv64"), None);
        assert_eq!(
            bindgen_url("0.2.130", "x86_64-apple-darwin"),
            "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/0.2.130/wasm-bindgen-0.2.130-x86_64-apple-darwin.tar.gz"
        );
    }

    /// The progress of downloading `body`, its second half served after `pause`.
    fn progress_of(name: &str, body: &[u8], pause: Duration) -> Vec<(u64, Option<u64>)> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/tool", listener.local_addr().unwrap());
        let served = body.to_vec();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            assert!(stream.read(&mut request).unwrap() > 0);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                served.len()
            )
            .unwrap();
            let (first, second) = served.split_at(served.len() / 2);
            stream.write_all(first).unwrap();
            std::thread::sleep(pause);
            stream.write_all(second).unwrap();
        });
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let reporter = Reporter::new(move |event| {
            if let Event::DownloadProgress { done, total, .. } = *event {
                sink.lock().unwrap().push((done, total));
            }
        });
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap();
        let dir = temp(name);
        let progress = Progress::new(&reporter, "tool", &Stop::default());
        download(&client, &url, &dir.join("tool"), &progress).unwrap();
        server.join().unwrap();
        fs::remove_dir_all(&dir).unwrap();
        seen.lock().unwrap().clone()
    }

    #[test]
    fn download_progress_ends_at_the_full_size_once() {
        let body = [7; 1000];
        let full = (1000, Some(1000));
        for (name, pause) in [("fast", 0), ("slow", 150)] {
            let seen = progress_of(name, &body, Duration::from_millis(pause));
            assert_eq!(seen.last(), Some(&full), "{name}: {seen:?}");
            let ends = seen.iter().filter(|p| **p == full).count();
            assert_eq!(ends, 1, "{name}: {seen:?}");
        }
    }

    #[test]
    fn a_stalled_download_fails_but_a_slow_one_does_not() {
        let stalled = Duration::from_millis(1500);
        let run = |pauses: &'static [u64]| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/tool", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 4096];
                assert!(stream.read(&mut request).unwrap() > 0);
                let head = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length:";
                write!(stream, "{head} {}\r\n\r\n", pauses.len()).unwrap();
                for pause in pauses {
                    std::thread::sleep(Duration::from_millis(*pause));
                    // The client is gone once it has given up.
                    let _ = stream.write_all(b"x");
                }
            });
            let dir = temp(&format!("stall-{}", pauses.len()));
            let client = client_builder(stalled).no_proxy().build().unwrap();
            let reporter = Reporter::default();
            let progress = Progress::new(&reporter, "tool", &Stop::default());
            let result = download(&client, &url, &dir.join("tool"), &progress);
            server.join().unwrap();
            fs::remove_dir_all(&dir).unwrap();
            result
        };
        // Longer in all than a stall.
        run(&[600, 600, 600, 600]).unwrap();
        run(&[0, 3000]).unwrap_err();
    }

    /// A tar.gz of `files`, below a top directory.
    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(gz);
        for (path, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, format!("top/{path}"), *data)
                .unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn a_download_without_a_published_checksum_is_told_of() {
        let body = archive(&[("tool", b"tool")]);
        let sum = hex(&Sha256::digest(&body));
        // The result, the warnings, and whether the tool is there.
        let run = |name: &str, checksum: Checksum, published: Option<String>| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let (checksum, requests) = match checksum {
                Checksum::Published(path) => (Checksum::Published(format!("{base}{path}")), 2),
                known => (known, 1),
            };
            let mut replies = vec![("200 OK", body.clone())];
            replies.push(match published {
                Some(text) => ("200 OK", text.into_bytes()),
                None => ("404 Not Found", Vec::new()),
            });
            let server = std::thread::spawn(move || {
                for (status, body) in replies.into_iter().take(requests) {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = [0; 4096];
                    assert!(stream.read(&mut request).unwrap() > 0);
                    let head = "Connection: close\r\nContent-Length:";
                    write!(stream, "HTTP/1.1 {status}\r\n{head} {}\r\n\r\n", body.len()).unwrap();
                    stream.write_all(&body).unwrap();
                }
            });
            let warnings = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let sink = warnings.clone();
            let reporter = Reporter::new(move |event| {
                if let Event::Warning(text) = event {
                    sink.lock().unwrap().push((*text).to_owned());
                }
            });
            let dir = temp(name);
            let root = dir.join("root");
            let client = client_builder(STALLED).no_proxy().build().unwrap();
            let progress = Progress::new(&reporter, "tool", &Stop::default());
            let url = format!("{base}/tool.tar.gz");
            let result = install(&client, &root, &url, &checksum, &progress, |rel| {
                Some(rel.to_owned())
            });
            server.join().unwrap();
            let installed = root.join("tool").is_file();
            fs::remove_dir_all(&dir).unwrap();
            let warnings = warnings.lock().unwrap().clone();
            (result, warnings, installed)
        };
        let published = || Checksum::Published("/sum".to_owned());

        let (result, warnings, installed) = run("unpublished", published(), None);
        result.unwrap();
        assert!(installed);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("publishes no sha256"), "{warnings:?}");

        let (result, warnings, installed) = run("published", published(), Some(sum));
        result.unwrap();
        assert!(installed && warnings.is_empty(), "{warnings:?}");

        let other = "0000000000000000000000000000000000000000000000000000000000000000";
        for (name, checksum) in [("bad", published()), ("known", Checksum::Known(other))] {
            let (result, _, installed) = run(name, checksum, Some(other.to_owned()));
            assert!(result.unwrap_err().contains("sha256"));
            assert!(!installed);
        }
    }

    #[test]
    fn cached_tool_is_used_without_installing() {
        let dir = temp("cached");
        let root = dir.join("root");
        let reporter = Reporter::default();
        cached_or_install(&root, &reporter, || true, || panic!("installed")).unwrap();
        let err = cached_or_install(&root, &reporter, || false, || Ok(())).unwrap_err();
        assert!(err.contains("nothing usable"), "{err}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn concurrent_installs_happen_once() {
        let dir = temp("concurrent");
        let root = dir.join("root");
        let installs = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let install = || {
                        installs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(100));
                        fs::create_dir(&root).map_err(|e| e.to_string())
                    };
                    let reporter = Reporter::default();
                    cached_or_install(&root, &reporter, || root.is_dir(), install).unwrap();
                });
            }
        });
        assert_eq!(installs.into_inner(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn checksums_compare_the_first_field() {
        assert!(checksum_matches("ABcd  file.tar.gz\n", "abcd"));
        assert!(checksum_matches("abcd\n", "abcd"));
        assert!(!checksum_matches("abce  file.tar.gz", "abcd"));
        assert!(!checksum_matches("", "abcd"));
    }

    #[test]
    fn extracts_only_picked_files() {
        let dir = temp("extract");
        let archive = dir.join("a.tar.gz");
        let files: [(&str, &[u8]); 3] = [
            ("bin/wasm-opt", b"opt"),
            ("bin/wasm-dis", b"dis"),
            ("lib/libbinaryen.a", b"a"),
        ];
        fs::write(&archive, super::tests::archive(&files)).unwrap();
        let out = dir.join("out");
        let count = extract(&archive, 1, &out, &|rel| {
            (rel == Path::new("bin/wasm-opt")).then(|| rel.to_owned())
        })
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(fs::read(out.join("bin/wasm-opt")).unwrap(), b"opt");
        assert!(!out.join("bin/wasm-dis").exists() && !out.join("lib").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
