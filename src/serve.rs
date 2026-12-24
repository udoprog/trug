//! `trug serve`: serves the dist directory over HTTP.

use std::collections::BTreeMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HOST,
    HeaderName, HeaderValue, IF_NONE_MATCH, IF_RANGE, RANGE,
};
use axum::http::uri::Authority;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use terrarium_core::Filesystem;
use tokio::net::TcpListener;
use tokio::sync::broadcast;

use crate::config;
use crate::proxy::Proxy;
use crate::report::Reporter;

/// Reserved by trug; handled before proxies and files.
pub const RELOAD_PATH: &str = "/_trug/reload";

/// `site/icon.svg`, base64-encoded for the error overlay; checked by a test.
macro_rules! icon_base64 {
    () => {
        "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAzMiAzMiI+CiAgPHRpdGxlPnRydWc8L3RpdGxlPgogIDxyZWN0IHdpZHRoPSIzMiIgaGVpZ2h0PSIzMiIgcng9IjciIGZpbGw9IiNiNzQxMGUiLz4KICA8cGF0aCBkPSJNOC41IDE1YTcuNSA3LjUgMCAwIDEgMTUgMCIgZmlsbD0ibm9uZSIgc3Ryb2tlPSIjZmFmYWY4IiBzdHJva2Utd2lkdGg9IjIuNSIvPgogIDxwYXRoIGQ9Ik00IDE1aDI0bC0xLjQgMy41SDUuNHpNNi4yIDIwLjVoMTkuNkwyNCAyNUg4eiIgZmlsbD0iI2ZhZmFmOCIvPgo8L3N2Zz4K"
    };
}

/// The script in every page, which has the id of the page's build between this and
/// [`RELOAD_SCRIPT_END`].
const RELOAD_SCRIPT_START: &str = "<script>(()=>{const b=\"";

/// Reloads on a `build` which is not the page's; on `build-error` shows the error over the page
/// until the next reload or a click. A page which reloads to the same old build, such as from a
/// service worker's cache, doesn't reload for that build again.
const RELOAD_SCRIPT_END: &str = concat!(
    "\",s=new EventSource(\"/_trug/reload\");",
    "s.addEventListener(\"build\",e=>{",
    "const own=e.data===b;let again=false;",
    "try{again=sessionStorage.trugBuild===e.data;",
    "if(own)delete sessionStorage.trugBuild;else sessionStorage.trugBuild=e.data}catch{}",
    "if(!own&&!again)location.reload()});",
    "s.addEventListener(\"build-error\",e=>{",
    "let o=document.getElementById(\"trug-error\");",
    "if(!o){o=document.createElement(\"pre\");o.id=\"trug-error\";",
    "o.style.cssText=\"position:fixed;inset:0;z-index:2147483647;margin:0;padding:4.5em 2em 2em;",
    "overflow:auto;background:rgba(24,0,0,.92) url(data:image/svg+xml;base64,",
    icon_base64!(),
    ") no-repeat 2em 2em/24px;color:#fdd;font:13px/1.5 monospace;",
    "white-space:pre-wrap;cursor:pointer\";",
    "o.title=\"Click to dismiss\";o.onclick=()=>o.remove();document.documentElement.append(o)}",
    "o.textContent=\"trug: build failed; \"+(document.documentElement.hasAttribute(\"data-trug-no-build\")",
    "?\"nothing built yet\":\"serving the last good build\")+\"\\n\\n\"+e.data})})()",
    "</script>"
);

/// Served for pages while there is no build to serve because the first one failed; the reload
/// script shows the error over it.
const NO_BUILD_PAGE: &str = "<!doctype html><html data-trug-no-build><meta charset=\"utf-8\"><title>trug: build failed</title><body></body></html>";

/// What pages are told about.
struct Builds {
    /// Random, so that builds of another `trug serve` have other ids.
    process: u64,
    /// How many good builds there were since the first one.
    builds: u64,
    /// The failed build since the last good one.
    error: Option<Arc<str>>,
}

impl Builds {
    fn new() -> Self {
        use std::hash::{BuildHasher, RandomState};
        Self {
            process: RandomState::new().hash_one(std::process::id()),
            builds: 0,
            error: None,
        }
    }

    /// The id of the last good build.
    fn build(&self) -> String {
        format!("{:016x}-{}", self.process, self.builds)
    }

    /// The events which tell a page all of it.
    fn events(&self) -> Bytes {
        let mut events = event("build", &self.build());
        if let Some(error) = &self.error {
            events.push_str(&event("build-error", error));
        }
        events.into()
    }
}

#[derive(Debug)]
pub enum Error {
    Header(String),
    AllowedHost(String),
    Address(String),
    Proxy(crate::proxy::Error),
    Bind(SocketAddr, std::io::Error),
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Header(name) => write!(f, "invalid header `{name}`"),
            Error::AllowedHost(host) => write!(
                f,
                "invalid `allowed_hosts` entry `{host}`: expected a host name without scheme or \
                 port, such as `example.com` or `*.example.com`"
            ),
            Error::Address(address) => write!(
                f,
                "invalid address `{address}`: expected an IP address or `localhost`"
            ),
            Error::Proxy(error) => error.fmt(f),
            Error::Bind(addr, error) => write!(f, "cannot bind {addr}: {error}"),
            Error::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

/// The dist directory is looked up on every request, so it may be replaced
/// by rename, or pointed elsewhere with `set_dist`, while serving.
#[derive(Clone)]
pub struct Site {
    inner: Arc<Inner>,
}

/// Cloned only by the `with_*` builders when the site is already shared; the clone keeps the
/// same dist, state and reload channel.
#[derive(Clone)]
struct Inner {
    fs: Filesystem,
    dist: Arc<RwLock<PathBuf>>,
    headers: HeaderMap,
    /// In lower case.
    allowed_hosts: Vec<String>,
    proxies: Vec<Proxy>,
    /// The events sent to every connected page. Sent, and subscribed to, with `state` locked, so
    /// a page which connects gets each change either in the state it starts with or as an event.
    reload: Option<broadcast::Sender<Bytes>>,
    state: Arc<RwLock<Builds>>,
    public_prefix: Option<String>,
    reporter: Reporter,
}

impl Site {
    /// Serves what `fs` has in `dist`, each response with `headers`.
    pub fn new(
        fs: &Filesystem,
        dist: PathBuf,
        headers: &BTreeMap<String, String>,
    ) -> Result<Self, Error> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            let invalid = || Error::Header(name.clone());
            map.insert(
                HeaderName::try_from(name.as_str()).map_err(|_| invalid())?,
                HeaderValue::try_from(value.as_str()).map_err(|_| invalid())?,
            );
        }
        Ok(Self {
            inner: Arc::new(Inner {
                fs: fs.clone(),
                dist: Arc::new(RwLock::new(dist)),
                headers: map,
                allowed_hosts: Vec::new(),
                proxies: Vec::new(),
                reload: None,
                state: Arc::new(RwLock::new(Builds::new())),
                public_prefix: None,
                reporter: Reporter::default(),
            }),
        })
    }

    /// Answers requests for these hosts too, given as in [`config::Serve::allowed_hosts`].
    /// Clones made before this call do not see it.
    pub fn with_allowed_hosts(mut self, hosts: &[String]) -> Result<Self, Error> {
        for host in hosts {
            let name = host.strip_prefix("*.").unwrap_or(host);
            let plain = !name.is_empty()
                && !name.starts_with('.')
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
            if !plain {
                return Err(Error::AllowedHost(host.clone()));
            }
        }
        Arc::make_mut(&mut self.inner).allowed_hosts = hosts
            .iter()
            .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
            .collect();
        Ok(self)
    }

    /// Forwards requests under each proxy's mount. Clones made before this call do not see it.
    pub fn with_proxies(mut self, proxies: &[config::Proxy]) -> Result<Self, Error> {
        let proxies = proxies
            .iter()
            .map(Proxy::new)
            .collect::<Result<_, _>>()
            .map_err(Error::Proxy)?;
        Arc::make_mut(&mut self.inner).proxies = proxies;
        Ok(self)
    }

    /// Serves files requested under the build's public URL path (`/app/`) from
    /// the dist root. Clones made before this call do not see it.
    pub fn with_public_url(mut self, public_url: &str) -> Self {
        let path = public_url.strip_prefix('/').map(|_| public_url);
        Arc::make_mut(&mut self.inner).public_prefix =
            path.filter(|p| *p != "/").map(str::to_owned);
        self
    }

    /// Serves `RELOAD_PATH` and injects the reload script into index pages.
    /// Clones made before this call do not see it.
    pub fn with_reload(mut self) -> Self {
        Arc::make_mut(&mut self.inner).reload = Some(broadcast::channel(16).0);
        self
    }

    /// Where proxy errors go; silent by default. Clones made before this call do not see it.
    pub fn with_reporter(mut self, reporter: Reporter) -> Self {
        Arc::make_mut(&mut self.inner).reporter = reporter;
        self
    }

    /// Tells connected pages, and pages of an older build that connect later, to reload, which
    /// clears an error overlay; call after a successful swap. Returns how many pages were told.
    pub fn notify_reload(&self) -> usize {
        self.notify(|state| {
            state.builds = state.builds.wrapping_add(1);
            state.error = None;
            event("build", &state.build())
        })
    }

    /// Shows `error` over connected pages, and pages that connect later, until the next
    /// [`Site::notify_reload`]. Returns how many pages were told.
    pub fn notify_error(&self, error: &str) -> usize {
        self.notify(|state| {
            state.error = Some(error.into());
            event("build-error", error)
        })
    }

    /// Makes a change to the state and sends the event it returns.
    fn notify(&self, change: impl FnOnce(&mut Builds) -> String) -> usize {
        let mut state = self
            .inner
            .state
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let event = change(&mut state);
        self.inner
            .reload
            .as_ref()
            .and_then(|tx| tx.send(event.into()).ok())
            .unwrap_or(0)
    }

    fn state(&self) -> RwLockReadGuard<'_, Builds> {
        self.inner
            .state
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set_dist(&self, dist: PathBuf) {
        *self
            .inner
            .dist
            .write()
            .unwrap_or_else(PoisonError::into_inner) = dist;
    }

    pub fn router(&self) -> Router {
        Router::new().fallback(handle).with_state(self.clone())
    }

    pub async fn serve(&self, listeners: Vec<TcpListener>) -> Result<(), Error> {
        let mut tasks = tokio::task::JoinSet::new();
        for listener in listeners {
            let router = self.router();
            tasks.spawn(async move { axum::serve(listener, router).await });
        }
        while let Some(result) = tasks.join_next().await {
            result
                .map_err(std::io::Error::other)
                .map_err(Error::Io)?
                .map_err(Error::Io)?;
        }
        Ok(())
    }
}

/// Listens on each of `addresses`, IP addresses or `localhost`, which is `127.0.0.1`.
pub async fn bind(addresses: &[String], port: u16) -> Result<Vec<TcpListener>, Error> {
    let mut listeners = Vec::new();
    for address in addresses {
        let ip: IpAddr = match address.as_str() {
            "localhost" => Ipv4Addr::LOCALHOST.into(),
            address => address
                .parse()
                .map_err(|_| Error::Address(address.to_owned()))?,
        };
        let addr = SocketAddr::new(ip, port);
        listeners.push(
            TcpListener::bind(addr)
                .await
                .map_err(|e| Error::Bind(addr, e))?,
        );
    }
    Ok(listeners)
}

/// A response with `[serve] headers`, and `Cache-Control: no-cache` unless they set one; a
/// file's response replaces that with [`IMMUTABLE`] when it is content-hashed.
fn response(status: StatusCode, site: &Site, body: Body) -> Response {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    response.headers_mut().extend(
        site.inner
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    response
        .headers_mut()
        .entry(CACHE_CONTROL)
        .or_insert(HeaderValue::from_static(NO_CACHE));
    response
}

fn content_type(path: &Path) -> &'static str {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    match extension.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "vtt" => "text/vtt; charset=utf-8",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "apng" => "image/apng",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "weba" => "audio/webm",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        "mov" => "video/quicktime",
        _ => "application/octet-stream",
    }
}

fn relative(uri_path: &str) -> Option<PathBuf> {
    let mut decoded = Vec::with_capacity(uri_path.len());
    let mut bytes = uri_path.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            let hex = std::str::from_utf8(&hex).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            decoded.push(b);
        }
    }
    let decoded = String::from_utf8(decoded).ok()?;
    let mut out = PathBuf::new();
    for part in decoded.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if !is_file_name(part) || (cfg!(windows) && !is_windows_file_name(part)) {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

/// Whether `part` names an entry of whatever directory it is joined to: not the parent
/// directory, a separator, or on Windows a drive, any of which could lead out of it.
fn is_file_name(part: &str) -> bool {
    let mut components = Path::new(part).components();
    !part.contains(['\\', '\0'])
        && matches!(components.next(), Some(Component::Normal(name)) if name == part)
        && components.next().is_none()
}

/// Whether Windows takes `part` for the file of that name, and not for
///
/// - a path on a drive (`D:`, `D:x`) or a file's alternate stream (`app.js:x`),
/// - a device, which it finds in every directory, whatever the extension (`con.txt`),
/// - another name: it drops trailing dots and spaces, so `.. ` could be the parent directory.
fn is_windows_file_name(part: &str) -> bool {
    if part.contains(':') || part.ends_with(['.', ' ']) {
        return false;
    }
    let stem = part.split_once('.').map_or(part, |(stem, _)| stem);
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    let numbered = ["COM", "LPT"].iter().any(|device| {
        stem.strip_prefix(device).is_some_and(|number| {
            matches!(
                number,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    !numbered
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
}

/// The file served for `rel`, with its contents: the page of a directory, and `dist`'s for a path
/// without an extension which has no file.
fn find_file(fs: &Filesystem, dist: &Path, rel: &Path) -> Option<(PathBuf, Vec<u8>)> {
    let read = |path: PathBuf| fs.read(&path).ok().map(|data| (path, data));
    let mut path = dist.join(rel);
    if fs.is_dir(&path) {
        path.push("index.html");
    }
    read(path).or_else(|| {
        rel.extension()
            .is_none()
            .then(|| read(dist.join("index.html")))
            .flatten()
    })
}

fn reload_events(site: &Site, tx: &broadcast::Sender<Bytes>) -> Body {
    let (rx, now) = {
        let state = site.state();
        (tx.subscribe(), state.events())
    };
    let first = [Bytes::from_static(b": connected\n\n"), now];
    let first = futures_util::stream::iter(first.map(Ok::<_, std::convert::Infallible>));
    let events = futures_util::stream::unfold((rx, site.clone()), |(mut rx, site)| async move {
        let received = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await;
        let events = match received {
            Err(_) => Bytes::from_static(b": keep-alive\n\n"),
            Ok(Ok(event)) => event,
            // Missed some: start over.
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => {
                let state = site.state();
                rx = rx.resubscribe();
                state.events()
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => return None,
        };
        Some((Ok(events), (rx, site)))
    });
    Body::from_stream(futures_util::StreamExt::chain(first, events))
}

/// An event called `name`, one `data:` line per line of `data`.
fn event(name: &str, data: &str) -> String {
    let mut event = format!("event: {name}\n");
    for line in data.lines() {
        event.push_str("data: ");
        event.push_str(line.trim_end_matches('\r'));
        event.push('\n');
    }
    if data.is_empty() {
        event.push_str("data: \n");
    }
    event.push('\n');
    event
}

/// Puts the reload script into a page of the build with the id `build`.
fn inject_script(html: Vec<u8>, build: &str) -> Vec<u8> {
    let script = format!("{RELOAD_SCRIPT_START}{build}{RELOAD_SCRIPT_END}");
    let at = html
        .windows(7)
        .rposition(|w| w.eq_ignore_ascii_case(b"</body>"))
        .unwrap_or(html.len());
    let (before, after) = html.split_at_checked(at).unwrap_or((&html, &[]));
    let mut out = Vec::with_capacity(html.len().saturating_add(script.len()));
    out.extend_from_slice(before);
    out.extend_from_slice(script.as_bytes());
    out.extend_from_slice(after);
    out
}

/// Whether trug answers to `host`, as an address names it. A page of another site can have its
/// own name resolve to this machine, and is then same-origin with what is served here, so only
/// names such a site can't have are answered to, and those in `allowed`.
fn is_allowed_host(host: &str, allowed: &[String]) -> bool {
    let address = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    if address.is_some_and(|h| h.parse::<Ipv6Addr>().is_ok()) || host.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    let below = |name: &str| {
        host.strip_suffix(name)
            .and_then(|h| h.strip_suffix('.'))
            .is_some_and(|h| !h.is_empty())
    };
    host == "localhost"
        || below("localhost")
        || allowed.iter().any(|name| match name.strip_prefix("*.") {
            Some(name) => below(name),
            None => host == *name,
        })
}

/// The host in `authority`, if that and maybe a port is all there is to it: `Authority` also
/// takes a user, and text between an IPv6 address and the port.
fn host_name(authority: &Authority) -> Option<&str> {
    let host = authority.host();
    let port = authority.as_str().strip_prefix(host)?;
    let plain = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|port| port.bytes().all(|b| b.is_ascii_digit()));
    plain.then_some(host)
}

/// The first host `request` names which trug does not answer to; an empty one if it is no
/// valid host.
fn refused_host(site: &Site, request: &Request) -> Option<String> {
    let headers = request
        .headers()
        .get_all(HOST)
        .iter()
        .map(|value| Authority::try_from(value.as_bytes()).ok());
    // A target with a host (`GET http://localhost/`) takes the place of the header.
    let target = request.uri().authority().cloned().map(Some);
    headers.chain(target).find_map(|authority| {
        let host = authority.as_ref().and_then(host_name).unwrap_or_default();
        let host = host.to_owned();
        (!is_allowed_host(&host, &site.inner.allowed_hosts)).then_some(host)
    })
}

fn forbidden_host(site: &Site, host: &str) -> Response {
    let text = match host {
        "" => "trug serve: the request's `Host` is no host name; it has to be `localhost`, an IP \
               address or one of `allowed_hosts` in Trug.toml\n"
            .to_owned(),
        host => format!(
            "trug serve does not answer to the host `{host}`. If it is yours, add it to \
             `allowed_hosts` in Trug.toml:\n\n[serve]\nallowed_hosts = [\"{host}\"]\n"
        ),
    };
    let mut response = response(StatusCode::FORBIDDEN, site, Body::from(text));
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

async fn handle(State(site): State<Site>, request: Request) -> Response {
    if let Some(host) = refused_host(&site, &request) {
        return forbidden_host(&site, &host);
    }
    let path = request.uri().path();
    if path == RELOAD_PATH || path.starts_with("/_trug/") {
        return match (&site.inner.reload, path == RELOAD_PATH) {
            (Some(tx), true) => {
                let mut response = response(StatusCode::OK, &site, reload_events(&site, tx));
                let headers = response.headers_mut();
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
                headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                response
            }
            _ => response(StatusCode::NOT_FOUND, &site, Body::from("not found")),
        };
    }
    if let Some(proxy) = site
        .inner
        .proxies
        .iter()
        .find(|p| p.matches(request.uri().path()))
    {
        return proxy.forward(request, &site.inner.reporter).await;
    }
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return response(StatusCode::METHOD_NOT_ALLOWED, &site, Body::empty());
    }
    let uri_path = request.uri().path();
    let uri_path = match &site.inner.public_prefix {
        Some(prefix) => match uri_path.strip_prefix(prefix.as_str()) {
            // Keep the prefix's trailing `/` so the rest is still absolute.
            Some(rest) => uri_path
                .len()
                .checked_sub(rest.len())
                .and_then(|at| at.checked_sub(1))
                .and_then(|at| uri_path.get(at..))
                .unwrap_or(uri_path),
            None if uri_path == prefix.trim_end_matches('/') => "/",
            None => uri_path,
        },
        None => uri_path,
    };
    let Some(rel) = relative(uri_path) else {
        return response(StatusCode::BAD_REQUEST, &site, Body::empty());
    };
    let dist = site
        .inner
        .dist
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    // Before any file is read: a page read just before a build replaced it must not have the
    // new build's id.
    let build = site.state().build();
    let found = tokio::task::spawn_blocking({
        let (fs, rel) = (site.inner.fs.clone(), rel.clone());
        move || find_file(&fs, &dist, &rel)
    });
    let found = found.await.ok().flatten();
    let Some((path, data)) = found else {
        let failed = site.state().error.is_some();
        if site.inner.reload.is_some() && failed && rel.extension().is_none() {
            // The first build failed: a page that shows its error and reloads once one works.
            let mut response = response(
                StatusCode::SERVICE_UNAVAILABLE,
                &site,
                Body::from(inject_script(NO_BUILD_PAGE.as_bytes().to_vec(), &build)),
            );
            response.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            );
            return response;
        }
        return response(StatusCode::NOT_FOUND, &site, Body::from("not found"));
    };
    let data = if site.inner.reload.is_some() && content_type(&path).starts_with("text/html") {
        inject_script(data, &build)
    } else {
        data
    };
    let mut response = contents(&site, &request, content_type(&path), data);
    if is_hashed(&path)
        && !response.status().is_client_error()
        && !site.inner.headers.contains_key(CACHE_CONTROL)
    {
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
    }
    response
}

/// The response to a `GET` or `HEAD` for a file which is `data` as served: all of it, the range
/// asked for, or a 304 if the client has it.
fn contents(site: &Site, request: &Request, kind: &'static str, data: Vec<u8>) -> Response {
    let head = request.method() == Method::HEAD;
    let tag = entity_tag(&data);
    let mut response = if has_tag(request.headers(), &tag) {
        response(StatusCode::NOT_MODIFIED, site, Body::empty())
    } else {
        let len = data.len();
        let range = if head {
            Range::All
        } else {
            range(request.headers(), &tag, len)
        };
        let (status, content_range, data) = match range {
            Range::All => (StatusCode::OK, None, data),
            Range::Part(start, end) => (
                StatusCode::PARTIAL_CONTENT,
                Some(format!("bytes {start}-{end}/{len}")),
                data.get(start..=end).unwrap_or_default().to_vec(),
            ),
            Range::Unsatisfiable => (
                StatusCode::RANGE_NOT_SATISFIABLE,
                Some(format!("bytes */{len}")),
                Vec::new(),
            ),
        };
        let len = data.len();
        let body = if head { Body::empty() } else { data.into() };
        let mut response = response(status, site, body);
        let headers = response.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
        headers.insert(CONTENT_LENGTH, HeaderValue::from(len));
        headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        if let Some(Ok(range)) = content_range.map(HeaderValue::try_from) {
            headers.insert(CONTENT_RANGE, range);
        }
        response
    };
    if let Ok(tag) = HeaderValue::try_from(tag) {
        response.headers_mut().insert(ETAG, tag);
    }
    response
}

/// Names `data` by its contents, so a rebuild which leaves a file as it was keeps its tag.
fn entity_tag(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let mut tag = String::from("\"");
    for byte in Sha256::digest(data).iter().take(16) {
        let _ = write!(tag, "{byte:02x}");
    }
    tag.push('"');
    tag
}

/// Whether `If-None-Match` names `tag`.
fn has_tag(headers: &HeaderMap, tag: &str) -> bool {
    headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|value| value == "*" || value.strip_prefix("W/").unwrap_or(value) == tag)
}

/// What a request asks for of a file.
#[derive(Debug, PartialEq)]
enum Range {
    All,
    /// From the first to the last byte, both included and in the file.
    Part(usize, usize),
    Unsatisfiable,
}

/// The range asked for of a file of `len` bytes with the given tag. Several ranges, and any
/// `Range` that is not understood, ask for all of it, as HTTP allows.
fn range(headers: &HeaderMap, tag: &str, len: usize) -> Range {
    let text = |name: HeaderName| headers.get(name).and_then(|value| value.to_str().ok());
    let Some((first, last)) = text(RANGE)
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|value| value.trim().split_once('-'))
    else {
        return Range::All;
    };
    // The rest of another version is no use to the client.
    if headers.contains_key(IF_RANGE) && text(IF_RANGE) != Some(tag) {
        return Range::All;
    }
    let number = |text: &str| -> Option<usize> {
        let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        // One that doesn't fit is past the end of any file.
        digits.then(|| text.parse().unwrap_or(usize::MAX))
    };
    let end = len.checked_sub(1);
    let part = match (number(first), number(last)) {
        (Some(first), Some(last)) if last < first => return Range::All,
        (Some(first), Some(last)) => end.map(|end| (first, last.min(end))),
        (Some(first), None) if last.is_empty() => end.map(|end| (first, end)),
        // The last `count` bytes.
        (None, Some(count)) if first.is_empty() => end
            .filter(|_| count > 0)
            .map(|end| (len.saturating_sub(count), end)),
        _ => return Range::All,
    };
    match part {
        Some((start, end)) if start <= end => Range::Part(start, end),
        _ => Range::Unsatisfiable,
    }
}

/// For files whose name changes with their contents.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// For everything else trug answers: revalidated on every load, so a reload after a rebuild
/// gets the new build.
const NO_CACHE: &str = "no-cache";

/// Whether `path` is named `<stem>-<hash>.<ext>` as content-hashed outputs are, `<hash>`
/// being 16 lowercase hex digits.
fn is_hashed(path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    path.extension().is_some()
        && stem.rsplit_once('-').is_some_and(|(name, hash)| {
            !name.is_empty()
                && hash.len() == 16
                && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_icon_matches_site_icon() {
        use base64::Engine as _;
        let icon =
            base64::engine::general_purpose::STANDARD.encode(include_str!("../site/icon.svg"));
        assert_eq!(icon_base64!(), icon);
    }

    #[test]
    fn relative_rejects_traversal() {
        assert_eq!(relative("/a/b.js"), Some(PathBuf::from("a/b.js")));
        assert_eq!(relative("/a%20b"), Some(PathBuf::from("a b")));
        assert_eq!(relative("/"), Some(PathBuf::new()));
        assert_eq!(relative("/../x"), None);
        assert_eq!(relative("/%2e%2e/x"), None);
        assert_eq!(relative("/a%2Fb"), Some(PathBuf::from("a/b")));
        assert_eq!(relative("/a/..%2f..%2fx"), None);
        assert_eq!(relative("/..\\x"), None);
        assert_eq!(relative("/%5c%5chost%5cshare"), None);
        assert_eq!(relative("/a%00.js"), None);
    }

    /// `PathBuf::push` replaces the path with one on another drive, and joining that to dist
    /// replaces dist.
    #[cfg(windows)]
    #[test]
    fn relative_rejects_drives_streams_and_devices() {
        for path in [
            "/C:/x",
            "/C:x",
            "/a/D:/x",
            "/a/D:x",
            "/c%3a/x",
            "/C:",
            "/C:%5cx",
            "/app.js:x",
            "/app.js::$DATA",
            "/CON",
            "/a/nul.txt",
            "/..%20/x",
            "/.../x",
        ] {
            assert_eq!(relative(path), None, "{path}");
        }
        assert_eq!(relative("/a/b.js"), Some(PathBuf::from("a/b.js")));
    }

    /// Ordinary file names elsewhere.
    #[cfg(unix)]
    #[test]
    fn relative_keeps_colons_outside_windows() {
        assert_eq!(relative("/C:/x"), Some(PathBuf::from("C:/x")));
        assert_eq!(relative("/a/con"), Some(PathBuf::from("a/con")));
    }

    #[test]
    fn windows_file_names_are_recognised() {
        for name in [
            "C:",
            "C:x",
            "d:",
            "app.js:x",
            ":",
            "con",
            "CON",
            "Con.txt",
            "nul.tar.gz",
            "aux ",
            "aux .txt",
            "COM1",
            "com9.js",
            "lpt¹",
            "CONIN$",
            "app.js.",
            "app.js ",
            ".. ",
            "...",
        ] {
            assert!(!is_windows_file_name(name), "{name}");
        }
        for name in [
            "app.js",
            "console.js",
            "icon",
            "com",
            "com10",
            "common.css",
            "null",
            ".well-known",
            "a b.txt",
        ] {
            assert!(is_windows_file_name(name), "{name}");
        }
    }

    #[test]
    fn a_path_finds_its_file_its_page_or_the_app() {
        let fs = &crate::testing::memory();
        let dist = crate::testing::temp(fs, "find-file");
        fs.create_dir_all(dist.join("docs")).unwrap();
        for file in ["index.html", "app.js", "docs/index.html"] {
            fs.write(dist.join(file), file).unwrap();
        }
        for (path, file) in [
            ("", Some("index.html")),
            ("app.js", Some("app.js")),
            ("docs", Some("docs/index.html")),
            ("some/route", Some("index.html")),
            ("gone.js", None),
        ] {
            let found = find_file(fs, &dist, Path::new(path));
            let want = file.map(|file| (dist.join(file), file.as_bytes().to_vec()));
            assert_eq!(found, want, "{path}");
        }
    }

    #[test]
    fn allowed_hosts_are_names_or_everything_below_one() {
        let site = |hosts: &[&str]| {
            let hosts: Vec<String> = hosts.iter().map(|h| h.to_string()).collect();
            Site::new(&crate::testing::memory(), PathBuf::new(), &BTreeMap::new())
                .unwrap()
                .with_allowed_hosts(&hosts)
        };
        let allowed = site(&["Dev.test", "*.tunnel.test"])
            .unwrap()
            .inner
            .allowed_hosts
            .clone();
        for host in [
            "dev.test",
            "DEV.test",
            "dev.test.",
            "a.tunnel.test",
            "a.b.tunnel.test",
        ] {
            assert!(is_allowed_host(host, &allowed), "{host}");
            assert!(!is_allowed_host(host, &[]), "{host}");
        }
        for host in [
            "a.dev.test",
            "tunnel.test",
            ".tunnel.test",
            "eviltunnel.test",
            "*.tunnel.test.x",
        ] {
            assert!(!is_allowed_host(host, &allowed), "{host}");
        }
        for bad in [
            "",
            "*",
            "*.",
            "https://dev.test",
            "dev.test:8080",
            ".dev.test",
            "a.*.test",
        ] {
            assert!(matches!(site(&[bad]), Err(Error::AllowedHost(_))), "{bad}");
        }
    }

    #[test]
    fn events_carry_each_line() {
        assert_eq!(
            event("build-error", "a\r\n  b"),
            "event: build-error\ndata: a\ndata:   b\n\n"
        );
        assert_eq!(event("build", ""), "event: build\ndata: \n\n");
    }

    #[test]
    fn injects_before_body_end() {
        let script = format!("{RELOAD_SCRIPT_START}id-1{RELOAD_SCRIPT_END}");
        let out = inject_script(b"<body>x</BODY>".to_vec(), "id-1");
        assert_eq!(out, format!("<body>x{script}</BODY>").into_bytes());
        assert!(inject_script(b"<p>".to_vec(), "id-1").ends_with(script.as_bytes()));
    }

    #[test]
    fn content_types_ignore_case() {
        let of = |name: &str| content_type(Path::new(name));
        assert_eq!(of("PHOTO.JPG"), "image/jpeg");
        assert_eq!(of("a/clip.mp4"), "video/mp4");
        assert_eq!(of("app.webmanifest"), "application/manifest+json");
        assert_eq!(of("font.otf"), "font/otf");
        assert_eq!(of("LICENSE"), "application/octet-stream");
    }

    #[test]
    fn single_ranges_are_understood() {
        let of = |text: &str, len| {
            let headers = HeaderMap::from_iter([(RANGE, HeaderValue::try_from(text).unwrap())]);
            range(&headers, "\"tag\"", len)
        };
        assert_eq!(of("bytes=0-3", 10), Range::Part(0, 3));
        assert_eq!(of("bytes=9-9", 10), Range::Part(9, 9));
        assert_eq!(of("bytes=4-", 10), Range::Part(4, 9));
        assert_eq!(of("bytes=4-99999999999999999999999", 10), Range::Part(4, 9));
        assert_eq!(of("bytes=-3", 10), Range::Part(7, 9));
        assert_eq!(of("bytes=-30", 10), Range::Part(0, 9));
        for text in [
            "bytes=10-",
            "bytes=10-20",
            "bytes=99999999999999999999999-",
            "bytes=-0",
        ] {
            assert_eq!(of(text, 10), Range::Unsatisfiable, "{text}");
        }
        for text in ["bytes=0-", "bytes=-1"] {
            assert_eq!(of(text, 0), Range::Unsatisfiable, "{text}");
        }
        for text in [
            "bytes=3-1",
            "bytes=0-1,4-5",
            "bytes=-",
            "bytes=a-b",
            "bytes=+1-2",
            "lines=0-1",
            "",
        ] {
            assert_eq!(of(text, 10), Range::All, "{text}");
        }
    }

    #[test]
    fn hashed_names_are_recognised() {
        assert!(is_hashed(Path::new("app-0123456789abcdef.js")));
        assert!(is_hashed(Path::new("a/app_bg-0123456789abcdef.wasm")));
        assert!(is_hashed(Path::new("my-style-0123456789abcdef.css")));
        assert!(!is_hashed(Path::new("index.html")));
        assert!(!is_hashed(Path::new("app-0123456789ABCDEF.js")));
        assert!(!is_hashed(Path::new("app-0123456789abcde.js")));
        assert!(!is_hashed(Path::new("-0123456789abcdef.js")));
        assert!(!is_hashed(Path::new("app-0123456789abcdef")));
        assert!(!is_hashed(Path::new(
            "snippets/app-0123456789abcdef/inline0.js"
        )));
    }
}
