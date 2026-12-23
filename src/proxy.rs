//! `[[proxy]]`: forwards requests under a path prefix to a backend.

use std::fmt;

use axum::body::Body;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequest, Request};
use axum::http::header::{HOST, HeaderName, HeaderValue, ORIGIN, UPGRADE};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite as ts;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::config;
use crate::report::{Event, Reporter};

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

#[derive(Clone)]
pub struct Proxy {
    mounts: Vec<Mount>,
    /// `http` or `https`.
    scheme: &'static str,
    authority: String,
    origin: Option<HeaderValue>,
    client: reqwest::Client,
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
        let authority = uri.authority().ok_or_else(|| bad("missing host"))?;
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
        let policy = if config.no_redirect {
            reqwest::redirect::Policy::none()
        } else {
            reqwest::redirect::Policy::limited(10)
        };
        let client = reqwest::Client::builder()
            .redirect(policy)
            .no_proxy()
            .build()
            .map_err(Error::Client)?;
        let origin = if config.change_origin {
            Some(
                HeaderValue::try_from(format!("{scheme}://{authority}"))
                    .map_err(|_| bad("not a valid origin"))?,
            )
        } else {
            None
        };
        Ok(Self {
            mounts,
            scheme,
            authority: authority.to_string(),
            origin,
            client,
        })
    }

    /// The URL on the backend for a request path, if it is under a mount, with the HTTP
    /// scheme; [`Proxy::forward`] uses the WebSocket one for an upgrade.
    pub fn target(&self, path: &str, query: Option<&str>) -> Option<String> {
        self.mounts
            .iter()
            .find_map(|mount| self.target_in(mount, path, query))
    }

    fn target_in(&self, mount: &Mount, path: &str, query: Option<&str>) -> Option<String> {
        let rest = path.strip_prefix(mount.prefix.as_str())?;
        if !rest.is_empty() && !rest.starts_with('/') {
            return None;
        }
        let rest = rest.trim_start_matches('/');
        let base = &mount.base;
        let separator = if !base.is_empty() && !rest.is_empty() && !base.ends_with('/') {
            "/"
        } else {
            ""
        };
        let query = query.map(|q| format!("?{q}")).unwrap_or_default();
        Some(format!(
            "{}://{}/{base}{separator}{rest}{query}",
            self.scheme, self.authority
        ))
    }

    /// Each path prefix it serves, with the backend URL it goes to.
    pub fn routes(&self) -> Vec<(String, String)> {
        self.mounts
            .iter()
            .map(|mount| {
                let target = self
                    .target_in(mount, &mount.prefix, None)
                    .unwrap_or_default();
                (mount.prefix.clone(), target)
            })
            .collect()
    }

    pub fn matches(&self, path: &str) -> bool {
        self.target(path, None).is_some()
    }

    /// Forwards `request`; a failure goes to `reporter` and the client gets a 502.
    pub async fn forward(&self, request: Request, reporter: &Reporter) -> Response {
        let result = if is_upgrade(request.headers()) {
            self.try_upgrade(request).await
        } else {
            self.try_forward(request).await
        };
        match result {
            Ok(response) => response,
            Err(error) => {
                reporter.emit(&Event::ProxyError(&error.to_string()));
                let mut response = Response::new(Body::from("bad gateway"));
                *response.status_mut() = StatusCode::BAD_GATEWAY;
                response
            }
        }
    }

    async fn try_upgrade(&self, request: Request) -> Result<Response, Box<dyn std::error::Error>> {
        let url = self
            .target(request.uri().path(), request.uri().query())
            .ok_or("path outside the proxy mount")?;
        // `http://` and `https://` become `ws://` and `wss://`.
        let url = format!("ws{}", url.strip_prefix("http").unwrap_or(&url));
        let headers = request.headers().clone();
        let upgrade = WebSocketUpgrade::from_request(request, &())
            .await
            .map_err(|e| e.to_string())?;
        let mut handshake = url.into_client_request()?;
        for (name, value) in &self.outbound(&headers) {
            if !name.as_str().starts_with("sec-websocket-") {
                handshake.headers_mut().append(name.clone(), value.clone());
            }
        }
        let backend = match tokio_tungstenite::connect_async(handshake).await {
            Ok((backend, _)) => backend,
            Err(ts::Error::Http(refusal)) => return Ok(refused(*refusal)),
            Err(error) => return Err(error.into()),
        };
        Ok(upgrade.on_upgrade(|client| pipe(client, backend)))
    }

    async fn try_forward(&self, request: Request) -> Result<Response, Box<dyn std::error::Error>> {
        let (parts, body) = request.into_parts();
        let url = self
            .target(parts.uri.path(), parts.uri.query())
            .ok_or("path outside the proxy mount")?;
        let body = axum::body::to_bytes(body, usize::MAX).await?;
        let mut headers = self.outbound(&parts.headers);
        headers.insert(HOST, HeaderValue::try_from(self.authority.as_str())?);
        let upstream = self
            .client
            .request(parts.method, url)
            .headers(headers)
            .body(body)
            .send()
            .await?;
        let status = upstream.status();
        let upstream_headers = upstream.headers().clone();
        let mut response = Response::new(Body::from_stream(upstream.bytes_stream()));
        *response.status_mut() = status;
        for (name, value) in &upstream_headers {
            if !HOP_BY_HOP.contains(&name.as_str()) {
                response.headers_mut().append(name.clone(), value.clone());
            }
        }
        Ok(response)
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
    for (name, value) in headers {
        if name == HOST {
            out.insert(HeaderName::from_static("x-forwarded-host"), value.clone());
            out.insert(
                HeaderName::from_static("x-forwarded-proto"),
                HeaderValue::from_static("http"),
            );
        } else if !HOP_BY_HOP.contains(&name.as_str()) {
            out.append(name.clone(), value.clone());
        }
    }
    out
}

/// A backend's refusal of the upgrade, passed through to the client.
fn refused(refusal: ts::http::Response<Option<Vec<u8>>>) -> Response {
    let (parts, body) = refusal.into_parts();
    let mut response = Response::new(Body::from(body.unwrap_or_default()));
    *response.status_mut() = parts.status;
    for (name, value) in &parts.headers {
        if !HOP_BY_HOP.contains(&name.as_str()) {
            response.headers_mut().append(name.clone(), value.clone());
        }
    }
    response
}

type Backend =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn pipe(client: WebSocket, backend: Backend) {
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
