//! `[[proxy]]`: forwards requests under a path prefix to a backend.

use std::fmt;

use axum::body::{Body, Bytes, HttpBody as _};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequest, Request};
use axum::http::header::{
    CONNECTION, CONTENT_LENGTH, HOST, HeaderName, HeaderValue, LOCATION, ORIGIN,
    SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_EXTENSIONS, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_PROTOCOL,
    TRANSFER_ENCODING, UPGRADE,
};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;

use futures_util::{SinkExt, StreamExt};
use reqwest::redirect::Policy;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite as ts;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;

use crate::config;
use crate::report::{Event, Reporter, error_chain};

const HOP_BY_HOP: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

#[derive(Debug)]
pub enum Error {
    Backend(String, &'static str),
    Path(String),
    Client(reqwest::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Backend(backend, why) => write!(f, "proxy backend `{backend}`: {why}"),
            Error::Path(path) => write!(f, "proxy path `{path}` must start with `/`"),
            Error::Client(error) => write!(f, "proxy client: {error}"),
        }
    }
}

impl std::error::Error for Error {}

/// A prefix trug serves and the backend path it stands for.
#[derive(Clone, Debug)]
struct Mount {
    /// Without a trailing `/`; never empty.
    prefix: String,
    /// The backend path a request's path below `prefix` is appended to, without its leading `/`.
    base: String,
}

impl Mount {
    /// The backend's path and query for a request, without the leading `/`, if it is under
    /// this mount.
    fn below(&self, path: &str, query: Option<&str>) -> Option<String> {
        let rest = path.strip_prefix(self.prefix.as_str())?;
        let rest = match rest.strip_prefix('/') {
            Some(rest) => rest,
            None if rest.is_empty() => rest,
            None => return None,
        };
        let base = &self.base;
        let separator = if !base.is_empty() && !rest.is_empty() && !base.ends_with('/') {
            "/"
        } else {
            ""
        };
        let query = query.map(|q| format!("?{q}")).unwrap_or_default();
        Some(format!("{base}{separator}{rest}{query}"))
    }

    /// The path trug serves `path` of the backend at, if it is under this mount.
    fn above(&self, path: &str) -> Option<String> {
        let rest = path.strip_prefix('/')?;
        let base = self.base.trim_end_matches('/');
        if base.is_empty() {
            return Some(format!("{}/{rest}", self.prefix));
        }
        let rest = rest.strip_prefix(base)?;
        (rest.is_empty() || rest.starts_with('/')).then(|| format!("{}{rest}", self.prefix))
    }
}

#[derive(Clone)]
pub struct Proxy {
    mounts: Vec<Mount>,
    /// `http` or `https`.
    scheme: &'static str,
    /// The backend's host and port.
    host: String,
    /// `user:password@` as `backend` has it, or empty. The client turns it into `Authorization`;
    /// it is kept out of everything that is shown or sent otherwise.
    user_info: String,
    origin: Option<HeaderValue>,
    /// The backend's root, for telling whether a redirect leads to it.
    root: reqwest::Url,
    /// Follows no redirects.
    client: reqwest::Client,
    /// Follows them, for HTTP requests with `follow_redirects`.
    following: Option<reqwest::Client>,
}

impl Proxy {
    pub fn new(config: &config::Proxy) -> Result<Self, Error> {
        let bad = |why| Error::Backend(config.backend.clone(), why);
        let uri: Uri = config.backend.parse().map_err(|_| bad("not a URL"))?;
        let scheme = match uri.scheme_str().ok_or_else(|| bad("missing scheme"))? {
            "http" | "ws" => "http",
            "https" | "wss" => "https",
            _ => return Err(bad("the scheme must be http, https, ws or wss")),
        };
        let authority = uri.authority().ok_or_else(|| bad("missing host"))?.as_str();
        let (user_info, host) = match authority.rsplit_once('@') {
            Some((user_info, host)) => (format!("{user_info}@"), host),
            None => (String::new(), authority),
        };
        let path = uri.path();
        let base = path.trim_start_matches('/');
        let mut mounts = Vec::new();
        if config.paths.is_empty() {
            let prefix = match &config.path {
                Some(prefix) if !prefix.starts_with('/') => {
                    return Err(Error::Path(prefix.clone()));
                }
                Some(prefix) => prefix.as_str(),
                None => path,
            };
            let prefix = prefix.trim_end_matches('/');
            if prefix.is_empty() {
                return Err(bad("needs a path, or a `path` or `paths` to serve it at"));
            }
            mounts.push(Mount {
                prefix: prefix.to_owned(),
                base: base.to_owned(),
            });
        }
        for prefix in &config.paths {
            let Some(below) = prefix.strip_prefix('/') else {
                return Err(Error::Path(prefix.clone()));
            };
            let trimmed = prefix.trim_end_matches('/');
            if trimmed.is_empty() {
                return Err(Error::Path(prefix.clone()));
            }
            let separator = if base.is_empty() || base.ends_with('/') {
                ""
            } else {
                "/"
            };
            mounts.push(Mount {
                prefix: trimmed.to_owned(),
                base: format!("{base}{separator}{below}"),
            });
        }
        let client = |policy| {
            reqwest::Client::builder()
                .redirect(policy)
                .no_proxy()
                .build()
                .map_err(Error::Client)
        };
        let following = if config.follow_redirects {
            Some(client(Policy::limited(10))?)
        } else {
            None
        };
        let client = client(Policy::none())?;
        let root = format!("{scheme}://{host}/");
        let root = reqwest::Url::parse(&root).map_err(|_| bad("not a URL"))?;
        let origin = if config.change_origin {
            Some(
                HeaderValue::try_from(format!("{scheme}://{host}"))
                    .map_err(|_| bad("not a valid origin"))?,
            )
        } else {
            None
        };
        Ok(Self {
            mounts,
            scheme,
            host: host.to_owned(),
            user_info,
            origin,
            root,
            client,
            following,
        })
    }

    /// The URL on the backend for a request path, if it is under a mount, with the HTTP
    /// scheme and without the credentials in `backend`.
    pub fn target(&self, path: &str, query: Option<&str>) -> Option<String> {
        Some(format!(
            "{}://{}/{}",
            self.scheme,
            self.host,
            self.below(path, query)?
        ))
    }

    /// The URL to request, which has the credentials.
    fn request_url(&self, uri: &Uri) -> Option<String> {
        Some(format!(
            "{}://{}{}/{}",
            self.scheme,
            self.user_info,
            self.host,
            self.below(uri.path(), uri.query())?
        ))
    }

    /// The backend's path and query for a request, without the leading `/`.
    fn below(&self, path: &str, query: Option<&str>) -> Option<String> {
        self.mounts
            .iter()
            .find_map(|mount| mount.below(path, query))
    }

    /// Each path prefix it serves, with the backend URL it goes to.
    pub fn routes(&self) -> Vec<(String, String)> {
        self.mounts
            .iter()
            .map(|mount| {
                let target = self.target(&mount.prefix, None).unwrap_or_default();
                (mount.prefix.clone(), target)
            })
            .collect()
    }

    pub fn matches(&self, path: &str) -> bool {
        self.below(path, None).is_some()
    }

    /// Forwards `request`; a failure goes to `reporter` and the client gets a 502. A path with
    /// dot segments gets a 400: resolved by the backend or on the way there, they lead out of
    /// the mount.
    pub async fn forward(&self, request: Request, reporter: &Reporter) -> Response {
        let path = request.uri().path().to_owned();
        if has_dot_segments(&path) {
            let mut response = Response::new(Body::from("bad request"));
            *response.status_mut() = StatusCode::BAD_REQUEST;
            return response;
        }
        let result = if is_upgrade(request.headers()) {
            self.try_upgrade(request).await
        } else {
            self.try_forward(request).await
        };
        match result {
            Ok(response) => response,
            Err(error) => {
                let error = format!("{path}: {}", error_chain(error.as_ref()));
                reporter.emit(&Event::ProxyError(&error));
                let mut response = Response::new(Body::from("bad gateway"));
                *response.status_mut() = StatusCode::BAD_GATEWAY;
                response
            }
        }
    }

    async fn try_upgrade(&self, request: Request) -> Result<Response, Box<dyn std::error::Error>> {
        let url = self
            .request_url(request.uri())
            .ok_or("path outside the proxy mount")?;
        let headers = request.headers().clone();
        let mut upgrade = WebSocketUpgrade::from_request(request, &())
            .await
            .map_err(|e| e.to_string())?;
        // The client's own handshake, its key and protocols included. Not its extensions: trug
        // reads and writes the messages, and supports none.
        let mut handshake = self.outbound(&headers);
        handshake.remove(SEC_WEBSOCKET_EXTENSIONS);
        handshake.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
        handshake.insert(UPGRADE, HeaderValue::from_static("websocket"));
        let answer = self.client.get(url).headers(handshake).send().await?;
        if answer.status() != StatusCode::SWITCHING_PROTOCOLS {
            return Ok(self.passed_on(answer));
        }
        let key = headers.get(SEC_WEBSOCKET_KEY).map(HeaderValue::as_bytes);
        let accept = derive_accept_key(key.unwrap_or_default());
        if answer
            .headers()
            .get(SEC_WEBSOCKET_ACCEPT)
            .is_none_or(|value| value.as_bytes() != accept.as_bytes())
        {
            return Err(
                "the backend's WebSocket handshake has a wrong Sec-WebSocket-Accept".into(),
            );
        }
        // Without one, the client decides whether to go on without a protocol.
        if let Some(protocol) = answer.headers().get(SEC_WEBSOCKET_PROTOCOL) {
            upgrade.set_selected_protocol(protocol.clone());
        }
        let backend = answer.upgrade().await?;
        Ok(upgrade.on_upgrade(|client| async move {
            pipe(
                client,
                WebSocketStream::from_raw_socket(backend, ts::protocol::Role::Client, None).await,
            )
            .await;
        }))
    }

    async fn try_forward(&self, request: Request) -> Result<Response, Box<dyn std::error::Error>> {
        let (parts, body) = request.into_parts();
        let url = self
            .request_url(&parts.uri)
            .ok_or("path outside the proxy mount")?;
        let mut headers = self.outbound(&parts.headers);
        let body = if body.is_end_stream() {
            reqwest::Body::from(Bytes::new())
        } else {
            if !headers.contains_key(CONTENT_LENGTH) {
                // The client leaves a body of unknown length out of a GET otherwise.
                headers.insert(TRANSFER_ENCODING, HeaderValue::from_static("chunked"));
            }
            reqwest::Body::wrap_stream(body.into_data_stream())
        };
        // The client sets `Host` itself, to the server each redirect leads to.
        let upstream = self
            .following
            .as_ref()
            .unwrap_or(&self.client)
            .request(parts.method, url)
            .headers(headers)
            .body(body)
            .send()
            .await?;
        Ok(self.passed_on(upstream))
    }
}

impl Proxy {
    /// The client's headers for the backend, with the page's own `Origin` rewritten if
    /// configured. Any other is left for the backend to refuse: this is how it tells requests
    /// from other sites apart.
    fn outbound(&self, headers: &HeaderMap) -> HeaderMap {
        let mut out = forwarded(headers);
        if let Some(origin) = &self.origin
            && is_own_origin(headers)
        {
            out.insert(ORIGIN, origin.clone());
        }
        out
    }
}

impl Proxy {
    /// The backend's response as the client gets it.
    fn passed_on(&self, upstream: reqwest::Response) -> Response {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = upstream.status();
        for (name, value) in end_to_end(upstream.headers()) {
            let location = (name == LOCATION)
                .then(|| self.location(upstream.url(), value.to_str().ok()?))
                .flatten()
                .and_then(|location| HeaderValue::try_from(location).ok());
            let value = location.unwrap_or_else(|| value.clone());
            response.headers_mut().append(name.clone(), value);
        }
        *response.body_mut() = Body::from_stream(upstream.bytes_stream());
        response
    }

    /// Where the browser finds what `location` names in a response from `url`, or `None` to
    /// leave it as it is.
    ///
    /// What is on the backend is served under a mount. Where no mount has it, only its path is
    /// kept: in production the app and the backend share a host, and `http://<backend>/` is
    /// the app's own page.
    fn location(&self, url: &reqwest::Url, location: &str) -> Option<String> {
        let target = url.join(location).ok()?;
        if target.origin() != self.root.origin() {
            // Relative to the server a followed redirect led to, which the browser didn't see.
            let relative = reqwest::Url::parse(location).is_err();
            return relative.then(|| target.into());
        }
        let path = target.path();
        let mounted = self.mounts.iter().find_map(|mount| mount.above(path));
        let mut out = mounted.unwrap_or_else(|| path.to_owned());
        if out.starts_with("//") {
            // Would name another host.
            return None;
        }
        for (mark, part) in [('?', target.query()), ('#', target.fragment())] {
            if let Some(part) = part {
                out.push(mark);
                out.push_str(part);
            }
        }
        Some(out)
    }
}

/// Whether the request comes from a page trug served: its `Origin` has the host and port of its
/// `Host`.
fn is_own_origin(headers: &HeaderMap) -> bool {
    let text = |name| {
        headers
            .get(name)
            .and_then(|v: &HeaderValue| v.to_str().ok())
    };
    let (Some(origin), Some(host)) = (text(ORIGIN), text(HOST)) else {
        return false;
    };
    // `https` when something in front of trug adds TLS.
    let origin = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"));
    origin.is_some_and(|origin| origin.eq_ignore_ascii_case(host))
}

/// Whether `headers` ask to upgrade to a WebSocket.
fn is_upgrade(headers: &HeaderMap) -> bool {
    headers
        .get(UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|p| p.trim().eq_ignore_ascii_case("websocket"))
        })
}

/// The client's headers for the backend: hop-by-hop ones dropped, `Host` moved
/// to `X-Forwarded-Host`.
fn forwarded(headers: &HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (name, value) in end_to_end(headers) {
        if name == HOST {
            out.insert(HeaderName::from_static("x-forwarded-host"), value.clone());
            out.insert(
                HeaderName::from_static("x-forwarded-proto"),
                HeaderValue::from_static("http"),
            );
        } else {
            out.append(name.clone(), value.clone());
        }
    }
    out
}

/// The headers which are not for the next hop only: neither one of [`HOP_BY_HOP`] nor named by
/// `Connection`.
fn end_to_end(headers: &HeaderMap) -> impl Iterator<Item = (&HeaderName, &HeaderValue)> {
    let named: Vec<&str> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .collect();
    headers.iter().filter(move |(name, _)| {
        !HOP_BY_HOP.contains(&name.as_str())
            && !named.iter().any(|n| n.eq_ignore_ascii_case(name.as_str()))
    })
}

/// Whether `path` has a `.` or `..` segment, percent-encoded or not. A `\` separates segments
/// too, as it does in the URLs of browsers and of the client.
fn has_dot_segments(path: &str) -> bool {
    let mut decoded = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let hex = |b: &u8| {
            char::from(*b)
                .to_digit(16)
                .and_then(|d| u8::try_from(d).ok())
        };
        rest = after;
        if byte == b'%'
            && let [high, low, after @ ..] = after
            && let (Some(high), Some(low)) = (hex(high), hex(low))
        {
            decoded.push((high << 4) | low);
            rest = after;
        } else {
            decoded.push(byte);
        }
    }
    decoded
        .split(|b| matches!(b, b'/' | b'\\'))
        .any(|segment| matches!(segment, b"." | b".."))
}

async fn pipe(client: WebSocket, backend: WebSocketStream<reqwest::Upgraded>) {
    let (mut client_tx, mut client_rx) = client.split();
    let (mut backend_tx, mut backend_rx) = backend.split();
    let up = async {
        while let Some(Ok(message)) = client_rx.next().await {
            if backend_tx.send(to_backend(message)).await.is_err() {
                break;
            }
        }
        let _ = backend_tx.close().await;
    };
    let down = async {
        while let Some(Ok(message)) = backend_rx.next().await {
            let Some(message) = to_client(message) else {
                continue;
            };
            if client_tx.send(message).await.is_err() {
                break;
            }
        }
        let _ = client_tx.close().await;
    };
    tokio::select! {
        _ = up => {}
        _ = down => {}
    }
}

fn to_backend(message: Message) -> ts::Message {
    match message {
        Message::Text(text) => ts::Message::text(text.as_str()),
        Message::Binary(bytes) => ts::Message::Binary(bytes),
        Message::Ping(bytes) => ts::Message::Ping(bytes),
        Message::Pong(bytes) => ts::Message::Pong(bytes),
        Message::Close(frame) => ts::Message::Close(frame.map(|f| ts::protocol::CloseFrame {
            code: f.code.into(),
            reason: f.reason.as_str().into(),
        })),
    }
}

fn to_client(message: ts::Message) -> Option<Message> {
    Some(match message {
        ts::Message::Text(text) => Message::Text(text.as_str().into()),
        ts::Message::Binary(bytes) => Message::Binary(bytes),
        ts::Message::Ping(bytes) => Message::Ping(bytes),
        ts::Message::Pong(bytes) => Message::Pong(bytes),
        ts::Message::Close(frame) => Message::Close(frame.map(|f| CloseFrame {
            code: f.code.into(),
            reason: f.reason.as_str().into(),
        })),
        ts::Message::Frame(_) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxy(backend: &str, path: Option<&str>) -> Proxy {
        Proxy::new(&config::Proxy {
            path: path.map(Into::into),
            ..config::Proxy::new(backend)
        })
        .unwrap()
    }

    fn many(backend: &str, paths: &[&str]) -> Proxy {
        Proxy::new(&config::Proxy {
            paths: paths.iter().map(|p| p.to_string()).collect(),
            ..config::Proxy::new(backend)
        })
        .unwrap()
    }

    #[test]
    fn target_uses_backend_path_as_prefix() {
        let p = proxy("http://127.0.0.1:8150/api/", None);
        assert_eq!(
            p.target("/api/users", Some("a=1")).unwrap(),
            "http://127.0.0.1:8150/api/users?a=1"
        );
        assert_eq!(
            p.target("/api", None).unwrap(),
            "http://127.0.0.1:8150/api/"
        );
        assert_eq!(
            p.target("/api/", None).unwrap(),
            "http://127.0.0.1:8150/api/"
        );
        assert_eq!(p.target("/apix", None), None);
        assert_eq!(p.target("/other", None), None);
    }

    #[test]
    fn target_without_trailing_slash_in_backend() {
        let p = proxy("http://h:1/api", None);
        assert_eq!(p.target("/api/a/b", None).unwrap(), "http://h:1/api/a/b");
        assert_eq!(p.target("/api", None).unwrap(), "http://h:1/api");
    }

    #[test]
    fn empty_segments_are_kept() {
        let p = proxy("http://h:1/api/", None);
        assert_eq!(
            p.target("/api//x//y", None).unwrap(),
            "http://h:1/api//x//y"
        );
        let p = proxy("http://h:1/v2", Some("/api"));
        assert_eq!(p.target("/api//x", None).unwrap(), "http://h:1/v2//x");
        let p = proxy("http://h:1", Some("/api"));
        assert_eq!(p.target("/api//x", None).unwrap(), "http://h:1//x");
    }

    #[test]
    fn dot_segments_are_recognised() {
        for path in [
            "/api/../admin",
            "/api/..",
            "/api/./x",
            "/api/%2e%2e/admin",
            "/api/%2E./admin",
            "/api/.%2e",
            "/api/..%2fadmin",
            "/api/x%2f..%2f..%2fadmin",
            "/api/..\\admin",
            "/api/..%5cadmin",
        ] {
            assert!(has_dot_segments(path), "{path}");
        }
        for path in [
            "/api/x..y/.z",
            "/api/...",
            "/api/.well-known/x",
            "/api/%zz/%2",
            "/api//x",
        ] {
            assert!(!has_dot_segments(path), "{path}");
        }
    }

    #[test]
    fn credentials_are_only_in_the_url_requested() {
        let p = Proxy::new(&config::Proxy {
            path: Some("/api".into()),
            change_origin: true,
            ..config::Proxy::new("http://me:se%40cret@h:1/")
        })
        .unwrap();
        assert_eq!(p.target("/api/x", None).unwrap(), "http://h:1/x");
        assert_eq!(p.routes(), [("/api".to_owned(), "http://h:1/".to_owned())]);
        assert_eq!(p.origin.as_ref().unwrap(), "http://h:1");
        assert_eq!(
            p.request_url(&"/api/x?q".parse().unwrap()).unwrap(),
            "http://me:se%40cret@h:1/x?q"
        );
    }

    #[test]
    fn locations_on_the_backend_become_those_of_the_mount() {
        let at = |proxy: &Proxy, from: &str, location: &str| {
            proxy.location(&from.parse().unwrap(), location)
        };
        let some = |text: &str| Some(text.to_owned());

        let p = proxy("http://h:1/v2/", Some("/api"));
        let from = "http://h:1/v2/session/login";
        for (location, expected) in [
            ("http://h:1/v2/home?a=1#top", "/api/home?a=1#top"),
            ("/v2/home", "/api/home"),
            ("/v2", "/api"),
            ("//h:1/v2/home", "/api/home"),
            ("home", "/api/session/home"),
            ("../home", "/api/home"),
            ("?again", "/api/session/login?again"),
            // Not mounted.
            ("http://h:1/", "/"),
            ("/v2x", "/v2x"),
            ("http://h:1/v2/../admin", "/admin"),
        ] {
            assert_eq!(at(&p, from, location), some(expected), "{location}");
        }
        for location in [
            "https://h:1/v2/home",
            "http://h:2/v2/home",
            "http://login.test/v2/home",
            "http://h:1@login.test/v2",
            "mailto:me@h",
            "http://h:1//evil.test/",
            "http://h:1/\\evil.test/",
            "http://[",
        ] {
            assert_eq!(at(&p, from, location), None, "{location}");
        }
        // Not `None`: the browser would take the port of trug.
        assert_eq!(at(&p, from, "//login.test/x"), some("http://login.test/x"));

        // The backend's root, and default ports.
        let p = proxy("http://h", Some("/api"));
        assert_eq!(at(&p, "http://h/x", "/home"), some("/api/home"));
        assert_eq!(at(&p, "http://h/x", "http://h:80/"), some("/api/"));
        let p = many("http://h:1/v2", &["/api/", "/files"]);
        let from = "http://h:1/v2/api/x";
        assert_eq!(at(&p, from, "/v2/files/a"), some("/files/a"));
        assert_eq!(at(&p, from, "/v2/api/y"), some("/api/y"));
        assert_eq!(at(&p, from, "/login"), some("/login"));

        // After a redirect which was followed to another server.
        assert_eq!(
            at(&p, "http://other.test/a/b", "c"),
            some("http://other.test/a/c")
        );
    }

    #[test]
    fn a_single_file_can_be_proxied() {
        // A backend-rendered file such as `/sw.js` needs its own entry.
        let p = proxy("http://h:1/sw.js", None);
        assert_eq!(p.target("/sw.js", None).unwrap(), "http://h:1/sw.js");
        assert_eq!(p.target("/sw.js.map", None), None);
        assert_eq!(p.target("/other.js", None), None);
    }

    #[test]
    fn path_replaces_the_prefix() {
        let p = proxy("http://h:1/", Some("/api/"));
        assert_eq!(p.target("/api/users", None).unwrap(), "http://h:1/users");
        let p = proxy("http://h:1/v2", Some("/api"));
        assert_eq!(p.target("/api/users", None).unwrap(), "http://h:1/v2/users");
        assert_eq!(p.target("/v2/users", None), None);
    }

    #[test]
    fn paths_are_forwarded_as_they_are() {
        let p = many("http://h:1", &["/api/", "/jump", "/opensearch.xml", "/ws"]);
        assert_eq!(p.target("/api/a", None).unwrap(), "http://h:1/api/a");
        assert_eq!(p.target("/api", None).unwrap(), "http://h:1/api/");
        assert_eq!(
            p.target("/jump", Some("q=1")).unwrap(),
            "http://h:1/jump?q=1"
        );
        assert_eq!(p.target("/jump/x", None).unwrap(), "http://h:1/jump/x");
        assert_eq!(
            p.target("/opensearch.xml", None).unwrap(),
            "http://h:1/opensearch.xml"
        );
        assert_eq!(p.target("/ws", None).unwrap(), "http://h:1/ws");
        assert_eq!(p.target("/jumps", None), None);
        assert_eq!(p.target("/", None), None);
        // Below the backend's own path.
        let p = many("http://h:1/v2", &["/api"]);
        assert_eq!(p.target("/api/a", None).unwrap(), "http://h:1/v2/api/a");
        let p = many("http://h:1/v2/", &["/api"]);
        assert_eq!(p.target("/api/a", None).unwrap(), "http://h:1/v2/api/a");
    }

    #[test]
    fn routes_name_each_prefix_and_its_backend_url() {
        let p = many("http://h:1", &["/api/", "/ws"]);
        assert_eq!(
            p.routes(),
            [
                ("/api".to_owned(), "http://h:1/api/".to_owned()),
                ("/ws".to_owned(), "http://h:1/ws".to_owned()),
            ]
        );
        let p = proxy("ws://h:1/events", Some("/ws"));
        assert_eq!(
            p.routes(),
            [("/ws".to_owned(), "http://h:1/events".to_owned())]
        );
    }

    #[test]
    fn schemes_map_to_http_or_https() {
        let p = proxy("ws://h:1/ws", None);
        assert_eq!(p.target("/ws", None).unwrap(), "http://h:1/ws");
        let p = proxy("wss://h/ws", None);
        assert_eq!(p.target("/ws", None).unwrap(), "https://h/ws");
        let p = proxy("https://h/api", None);
        assert_eq!(p.target("/api/x", None).unwrap(), "https://h/api/x");
    }

    #[test]
    fn upgrades_are_recognised() {
        let headers = |value: &'static str| {
            let mut h = HeaderMap::new();
            h.insert(UPGRADE, HeaderValue::from_static(value));
            h
        };
        assert!(is_upgrade(&headers("websocket")));
        assert!(is_upgrade(&headers("WebSocket")));
        assert!(is_upgrade(&headers("h2c, websocket")));
        assert!(!is_upgrade(&headers("h2c")));
        assert!(!is_upgrade(&HeaderMap::new()));
    }

    #[test]
    fn rejects_unusable_config() {
        let bad = |backend: &str, path: Option<&str>| {
            Proxy::new(&config::Proxy {
                path: path.map(Into::into),
                ..config::Proxy::new(backend)
            })
            .is_err()
        };
        assert!(bad("http://h:1", None));
        assert!(bad("http://h:1/x", Some("api")));
        assert!(bad("ftp://h/x", None));
        assert!(bad("/x", None));
        let bad_paths = |paths: &[&str]| {
            Proxy::new(&config::Proxy {
                paths: paths.iter().map(|p| p.to_string()).collect(),
                ..config::Proxy::new("http://h:1")
            })
            .is_err()
        };
        assert!(bad_paths(&["api"]));
        assert!(bad_paths(&["/"]));
        assert!(!bad_paths(&["/api"]));
    }
}
