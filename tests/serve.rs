#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests may use the disk"
)]

mod common;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};

use trug::serve::{Site, bind};

fn start(dist: &std::path::Path) -> (SocketAddr, Site) {
    let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
    let headers = BTreeMap::from([("Cache-Control".to_string(), "no-cache".to_string())]);
    let site = Site::new(&terrarium::Real::new().into(), dist.to_owned(), &headers).unwrap();
    let listeners = rt.block_on(bind(&["127.0.0.1".to_string()], 0)).unwrap();
    let addr = listeners[0].local_addr().unwrap();
    let serving = site.clone();
    rt.spawn(async move { serving.serve(listeners).await });
    (addr, site)
}

fn request(addr: SocketAddr, method: &str, path: &str) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

fn dist(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("trug-serve-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("index.html"), "<p>index</p>").unwrap();
    std::fs::write(dir.join("app.js"), "let a;").unwrap();
    std::fs::write(dir.join("sub/index.html"), "<p>sub</p>").unwrap();
    dir
}

/// The response to a request written as it is.
fn raw(addr: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

/// The id of the build a page says it is of.
fn page_build(page: &str) -> String {
    let (_, rest) = page.split_once("const b=\"").unwrap();
    rest.split_once('"').unwrap().0.to_owned()
}

/// The first event a page which connects now gets, which is the id of the last good build.
fn first_event(addr: SocketAddr) -> String {
    use std::io::BufRead;
    let mut stream = TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "GET /_trug/reload HTTP/1.1\r\nHost: localhost\r\n\r\n"
    )
    .unwrap();
    let mut lines = std::io::BufReader::new(stream).lines().map(Result::unwrap);
    lines.find(|line| line == "event: build").unwrap();
    let data = lines.next().unwrap();
    data.strip_prefix("data: ").unwrap().to_owned()
}

#[test]
fn hosts_which_are_not_this_machine_are_refused() {
    let dir = dist("hosts");
    let (addr, _site) = start(&dir);
    let get = |path: &str, host: &str| {
        raw(
            addr,
            &format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"),
        )
    };
    for host in [
        "evil.test",
        "evil.test:8080",
        "localhost.evil.test",
        "127.0.0.1.evil.test",
        "127.0.0.1@evil.test",
        "evil.test@127.0.0.1",
        "[::1].evil.test",
        "notlocalhost",
        ".localhost",
        "<b>",
        "",
    ] {
        for path in ["/", "/app.js", "/users/42", "/_trug/reload"] {
            let res = get(path, host);
            assert!(res.starts_with("HTTP/1.1 403"), "{host} {path}: {res}");
            assert!(res.contains("allowed_hosts"), "{host} {path}: {res}");
            assert!(res.contains("content-type: text/plain"), "{host}: {res}");
        }
    }
    for host in [
        "localhost",
        "localhost.",
        "LocalHost:8080",
        "app.localhost:8080",
        "127.0.0.1",
        "192.168.1.2:3000",
        "[::1]",
        "[::1]:8080",
    ] {
        let res = get("/app.js", host);
        assert!(res.starts_with("HTTP/1.1 200"), "{host}: {res}");
    }
    // A second name, in a second header or in the target, is checked too.
    for request in [
        "GET / HTTP/1.1\r\nHost: localhost\r\nHost: evil.test\r\nConnection: close\r\n\r\n",
        "GET http://evil.test/ HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    ] {
        let res = raw(addr, request);
        assert!(res.starts_with("HTTP/1.1 403"), "{res}");
    }
}

#[test]
fn serves_files_with_headers_and_types() {
    let dir = dist("files");
    let (addr, _site) = start(&dir);
    let res = request(addr, "GET", "/app.js");
    assert!(res.starts_with("HTTP/1.1 200"), "{res}");
    assert!(
        res.to_lowercase().contains("cache-control: no-cache"),
        "{res}"
    );
    assert!(res.contains("content-type: text/javascript"), "{res}");
    assert!(res.ends_with("let a;"), "{res}");
    assert!(request(addr, "GET", "/sub/").ends_with("<p>sub</p>"));
    let head = request(addr, "HEAD", "/app.js");
    assert!(
        head.contains("content-length: 6") && !head.ends_with("let a;"),
        "{head}"
    );
    assert!(request(addr, "POST", "/").starts_with("HTTP/1.1 405"));
}

#[test]
fn caching_defaults_to_no_cache_and_immutable_for_hashed_files() {
    let dir = dist("cache");
    std::fs::write(dir.join("app-0123456789abcdef.js"), "let b;").unwrap();
    let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
    let site = Site::new(&terrarium::Real::new().into(), dir, &BTreeMap::new()).unwrap();
    let listeners = rt.block_on(bind(&["127.0.0.1".to_string()], 0)).unwrap();
    let addr = listeners[0].local_addr().unwrap();
    rt.spawn(async move { site.serve(listeners).await });
    for path in ["/", "/app.js", "/users/42", "/missing.js"] {
        let res = request(addr, "GET", path).to_lowercase();
        assert!(res.contains("cache-control: no-cache\r\n"), "{path}: {res}");
    }
    let res = request(addr, "GET", "/app-0123456789abcdef.js").to_lowercase();
    assert!(
        res.contains("cache-control: public, max-age=31536000, immutable\r\n"),
        "{res}"
    );
}

/// The value of a header in a response.
fn header<'a>(response: &'a str, name: &str) -> Option<&'a str> {
    let (head, _) = response.split_once("\r\n\r\n").unwrap();
    head.lines()
        .filter_map(|line| line.split_once(": "))
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

fn get_with(addr: SocketAddr, path: &str, headers: &str) -> String {
    raw(
        addr,
        &format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n{headers}Connection: close\r\n\r\n"),
    )
}

#[test]
fn unchanged_files_are_not_sent_again() {
    let dir = dist("etag");
    let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
    let site = Site::new(
        &terrarium::Real::new().into(),
        dir.clone(),
        &BTreeMap::new(),
    )
    .unwrap()
    .with_reload();
    let listeners = rt.block_on(bind(&["127.0.0.1".to_string()], 0)).unwrap();
    let addr = listeners[0].local_addr().unwrap();
    let serving = site.clone();
    rt.spawn(async move { serving.serve(listeners).await });

    let first = request(addr, "GET", "/app.js");
    let tag = header(&first, "etag").unwrap();
    for sent in [
        tag.to_owned(),
        format!("W/{tag}"),
        format!("\"other\", {tag}"),
        "*".to_owned(),
    ] {
        let res = get_with(addr, "/app.js", &format!("If-None-Match: {sent}\r\n"));
        assert!(res.starts_with("HTTP/1.1 304"), "{sent}: {res}");
        assert!(res.ends_with("\r\n\r\n"), "{res}");
        assert_eq!(header(&res, "etag"), Some(tag), "{res}");
        assert_eq!(header(&res, "cache-control"), Some("no-cache"), "{res}");
    }
    let sent = format!("If-None-Match: {tag}\r\n");
    std::fs::write(dir.join("app.js"), "let b;").unwrap();
    let res = get_with(addr, "/app.js", &sent);
    assert!(
        res.starts_with("HTTP/1.1 200") && res.ends_with("let b;"),
        "{res}"
    );

    // A page has its build's id, so it is another after each build.
    let page = request(addr, "GET", "/");
    let sent = format!("If-None-Match: {}\r\n", header(&page, "etag").unwrap());
    assert!(get_with(addr, "/", &sent).starts_with("HTTP/1.1 304"));
    site.notify_reload();
    assert!(get_with(addr, "/", &sent).starts_with("HTTP/1.1 200"));
}

#[test]
fn ranges_of_files_are_served() {
    let dir = dist("range");
    std::fs::write(dir.join("clip.mp4"), "0123456789").unwrap();
    let (addr, _site) = start(&dir);
    let whole = request(addr, "GET", "/clip.mp4");
    assert_eq!(header(&whole, "accept-ranges"), Some("bytes"), "{whole}");
    assert_eq!(header(&whole, "content-type"), Some("video/mp4"), "{whole}");
    let tag = header(&whole, "etag").unwrap();

    let res = get_with(addr, "/clip.mp4", "Range: bytes=2-5\r\n");
    assert!(
        res.starts_with("HTTP/1.1 206") && res.ends_with("\r\n\r\n2345"),
        "{res}"
    );
    assert_eq!(header(&res, "content-range"), Some("bytes 2-5/10"), "{res}");
    assert_eq!(header(&res, "content-length"), Some("4"), "{res}");
    assert_eq!(header(&res, "content-type"), Some("video/mp4"), "{res}");
    assert_eq!(header(&res, "etag"), Some(tag), "{res}");

    let res = get_with(addr, "/clip.mp4", "Range: bytes=10-\r\n");
    assert!(res.starts_with("HTTP/1.1 416"), "{res}");
    assert_eq!(header(&res, "content-range"), Some("bytes */10"), "{res}");

    // The rest of the file the client has a part of, or all of the one which replaced it.
    let res = get_with(
        addr,
        "/clip.mp4",
        &format!("Range: bytes=8-\r\nIf-Range: {tag}\r\n"),
    );
    assert!(
        res.starts_with("HTTP/1.1 206") && res.ends_with("\r\n\r\n89"),
        "{res}"
    );
    let res = get_with(
        addr,
        "/clip.mp4",
        "Range: bytes=8-\r\nIf-Range: \"old\"\r\n",
    );
    assert!(
        res.starts_with("HTTP/1.1 200") && res.ends_with("0123456789"),
        "{res}"
    );
}

#[test]
fn serve_headers_override_caching() {
    let dir = dist("cache-override");
    std::fs::write(dir.join("app-0123456789abcdef.js"), "let b;").unwrap();
    let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
    let headers = BTreeMap::from([("Cache-Control".to_string(), "no-store".to_string())]);
    let site = Site::new(&terrarium::Real::new().into(), dir, &headers).unwrap();
    let listeners = rt.block_on(bind(&["127.0.0.1".to_string()], 0)).unwrap();
    let addr = listeners[0].local_addr().unwrap();
    rt.spawn(async move { site.serve(listeners).await });
    for path in ["/", "/app-0123456789abcdef.js"] {
        let res = request(addr, "GET", path).to_lowercase();
        assert!(res.contains("cache-control: no-store\r\n"), "{path}: {res}");
        assert_eq!(res.matches("cache-control").count(), 1, "{path}: {res}");
    }
}

#[test]
fn spa_fallback_and_missing_files() {
    let dir = dist("spa");
    let (addr, _site) = start(&dir);
    let res = request(addr, "GET", "/users/42");
    assert!(
        res.starts_with("HTTP/1.1 200") && res.ends_with("<p>index</p>"),
        "{res}"
    );
    assert!(res.contains("text/html"), "{res}");
    let res = request(addr, "GET", "/missing.js");
    assert!(res.starts_with("HTTP/1.1 404"), "{res}");
    assert!(
        res.to_lowercase().contains("cache-control: no-cache"),
        "{res}"
    );
    assert!(request(addr, "GET", "/%2e%2e/x.toml").starts_with("HTTP/1.1 400"));
}

/// Asks for a file beside dist by its path on its drive, for one in the current directory of
/// that drive, for a file's alternate stream and for a device.
#[cfg(windows)]
#[test]
fn windows_drives_and_streams_are_not_served() {
    let dir = dist("drives");
    let (addr, _site) = start(&dir);
    let secret = dir.with_extension("txt");
    std::fs::write(&secret, "secret").unwrap();
    let secret = secret.to_str().unwrap().replace('\\', "/");
    let (drive, _) = secret.split_once(':').unwrap();
    for path in [
        format!("/{secret}"),
        format!("/sub/{secret}"),
        format!("/{}", secret.replace(':', "%3A")),
        format!("/{drive}:Cargo.toml"),
        format!("/{drive}:/"),
        "/app.js::$DATA".to_string(),
        "/NUL".to_string(),
    ] {
        let res = request(addr, "GET", &path);
        assert!(res.starts_with("HTTP/1.1 400"), "{path}: {res}");
    }
    assert!(request(addr, "GET", "/app.js").ends_with("let a;"));
}

#[test]
fn follows_dist_replaced_by_rename() {
    let dir = dist("swap");
    let (addr, site) = start(&dir);
    assert!(request(addr, "GET", "/").ends_with("<p>index</p>"));
    let new = dir.with_extension("new");
    std::fs::create_dir_all(&new).unwrap();
    std::fs::write(new.join("index.html"), "<p>new</p>").unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::rename(&new, &dir).unwrap();
    assert!(request(addr, "GET", "/").ends_with("<p>new</p>"));
    let other = dist("other");
    std::fs::write(other.join("index.html"), "<p>other</p>").unwrap();
    site.set_dist(other);
    assert!(request(addr, "GET", "/").ends_with("<p>other</p>"));
}

mod proxy {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};

    use trug::config::Proxy;
    use trug::serve::{Site, bind};

    /// Replies 200 echoing the request line, Host and Origin headers; `/redir` gives a 302 to `/landed`.
    fn backend() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut host = String::new();
                let mut origin = String::new();
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("host:") {
                        host = v.trim().to_string();
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("origin:") {
                        origin = v.trim().to_string();
                    }
                }
                let target = line.split(' ').nth(1).unwrap().to_string();
                let reply = if target.ends_with("/redir") {
                    "HTTP/1.1 302 Found\r\nLocation: /landed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                } else if target == "/landed" {
                    "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nlanded"
                        .to_string()
                } else {
                    let body = format!("{target} host={host} origin={origin}");
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        addr
    }

    /// Answers each request, given its head in lower case, with what `reply` returns.
    fn backend_with(reply: impl Fn(&str) -> String + Send + 'static) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                while !head.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut head).unwrap() == 0 {
                        break;
                    }
                }
                stream
                    .write_all(reply(&head.to_ascii_lowercase()).as_bytes())
                    .unwrap();
            }
        });
        addr
    }

    /// A 200 with `body`, after which the connection closes.
    fn ok(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn start(proxies: &[Proxy]) -> SocketAddr {
        start_reporting(proxies, Default::default())
    }

    fn start_reporting(proxies: &[Proxy], reporter: trug::Reporter) -> SocketAddr {
        let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("trug-proxy-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<p>index</p>").unwrap();
        let site = Site::new(&terrarium::Real::new().into(), dir, &Default::default())
            .unwrap()
            .with_proxies(proxies)
            .unwrap()
            .with_reporter(reporter);
        let listeners = rt.block_on(bind(&["127.0.0.1".to_string()], 0)).unwrap();
        let addr = listeners[0].local_addr().unwrap();
        rt.spawn(async move { site.serve(listeners).await });
        addr
    }

    fn get(addr: SocketAddr, path: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        out
    }

    fn proxy(backend: String, path: Option<&str>, follow_redirects: bool) -> Proxy {
        Proxy {
            path: path.map(Into::into),
            follow_redirects,
            ..Proxy::new(backend)
        }
    }

    #[test]
    fn backend_path_is_the_prefix() {
        let b = backend();
        let addr = start(&[proxy(format!("http://{b}/api/"), None, false)]);
        let out = get(addr, "/api/users?x=1");
        assert!(out.starts_with("HTTP/1.1 200"), "{out}");
        assert!(
            out.ends_with(&format!("/api/users?x=1 host={b} origin=")),
            "{out}"
        );
        assert!(get(addr, "/").ends_with("<p>index</p>"));
    }

    #[test]
    fn change_origin_rewrites_only_the_page_s_own_origin() {
        let b = backend();
        let mut on = proxy(format!("http://{b}/on/"), None, false);
        on.change_origin = true;
        let off = proxy(format!("http://{b}/off/"), None, false);
        let addr = start(&[on, off]);
        let send = |path: &str, host: &str, origin: &str| {
            super::raw(
                addr,
                &format!(
                    "GET {path} HTTP/1.1\r\nHost: {host}\r\n{origin}Connection: close\r\n\r\n"
                ),
            )
        };
        let own = "Origin: http://localhost:8080\r\n";
        let rewritten = format!("origin=http://{b}");
        assert!(send("/on/x", "localhost:8080", own).ends_with(&rewritten));
        assert!(send("/on/x", "LOCALHOST:8080", own).ends_with(&rewritten));
        assert!(send("/off/x", "localhost:8080", own).ends_with("origin=http://localhost:8080"));
        assert!(send("/on/x", "localhost:8080", "").ends_with("origin="));
        // Behind a tunnel which adds TLS.
        let secure = "Origin: https://localhost\r\n";
        assert!(send("/on/x", "localhost", secure).ends_with(&rewritten));
        for origin in [
            "http://evil.test",
            "http://localhost",
            "http://localhost:3000",
            "http://localhost:8080.evil.test",
            "http://localhost:8080@evil.test",
            "http://127.0.0.1:8080",
            "chrome-extension://localhost:8080",
            "null",
        ] {
            let out = send("/on/x", "localhost:8080", &format!("Origin: {origin}\r\n"));
            assert!(
                out.ends_with(&format!("origin={origin}")),
                "{origin}: {out}"
            );
        }
    }

    #[test]
    fn foreign_hosts_reach_no_backend() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let b = listener.local_addr().unwrap();
        let addr = start(&[Proxy {
            paths: vec!["/api".into(), "/ws".into()],
            change_origin: true,
            ..Proxy::new(format!("http://{b}"))
        }]);
        let upgrade = "Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
                       Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nOrigin: http://evil.test\r\n";
        for (path, headers) in [("/api/x", "Connection: close\r\n"), ("/ws", upgrade)] {
            let mut stream = TcpStream::connect(addr).unwrap();
            let patience = std::time::Duration::from_secs(10);
            stream.set_read_timeout(Some(patience)).unwrap();
            write!(
                stream,
                "GET {path} HTTP/1.1\r\nHost: evil.test\r\n{headers}\r\n"
            )
            .unwrap();
            let mut status = [0; 12];
            stream.read_exact(&mut status).unwrap();
            assert_eq!(&status, b"HTTP/1.1 403", "{path}");
        }
        assert!(listener.accept().is_err(), "the backend was reached");
    }

    #[test]
    fn path_replaces_the_prefix() {
        let b = backend();
        let addr = start(&[proxy(format!("http://{b}/v2/"), Some("/api/"), false)]);
        assert!(get(addr, "/api/users").contains("\r\n\r\n/v2/users host="));
        assert!(get(addr, "/v2/users").ends_with("<p>index</p>"));
    }

    #[test]
    fn paths_share_one_backend() {
        let b = backend();
        let addr = start(&[Proxy {
            paths: vec!["/api/".into(), "/jump".into()],
            ..Proxy::new(format!("http://{b}"))
        }]);
        assert!(get(addr, "/api/users").contains("\r\n\r\n/api/users host="));
        assert!(get(addr, "/jump?q=1").contains("\r\n\r\n/jump?q=1 host="));
        assert!(get(addr, "/other").ends_with("<p>index</p>"));
    }

    /// An `http://` entry proxies WebSocket upgrades too.
    #[test]
    #[allow(clippy::result_large_err)]
    fn http_backend_upgrades_websockets() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;

        let std_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let b = std_listener.local_addr().unwrap();
        let addr = start(&[Proxy {
            paths: vec!["/api".into(), "/ws".into()],
            ..Proxy::new(format!("http://{b}"))
        }]);
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::from_std(std_listener).unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_hdr_async(
                    stream,
                    |req: &tokio_tungstenite::tungstenite::handshake::server::Request, res| {
                        assert_eq!(req.uri().path(), "/ws");
                        Ok(res)
                    },
                )
                .await
                .unwrap();
                while let Some(Ok(message)) = ws.next().await {
                    if message.is_text() {
                        ws.send(message).await.unwrap();
                    }
                }
            });
            let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
                .await
                .unwrap();
            ws.send(Message::text("hi")).await.unwrap();
            assert_eq!(ws.next().await.unwrap().unwrap(), Message::text("hi"));
        });
    }

    #[test]
    fn redirects_go_to_the_browser_unless_followed() {
        let b = backend();
        let addr = start(&[
            proxy(format!("http://{b}/keep/"), None, false),
            proxy(format!("http://{b}/follow/"), None, true),
        ]);
        let out = get(addr, "/keep/redir");
        assert!(out.starts_with("HTTP/1.1 302"), "{out}");
        assert!(out.to_lowercase().contains("location: /landed"), "{out}");
        assert!(get(addr, "/follow/redir").ends_with("landed"));
    }

    /// The backend names itself by the `Host` it is asked with, as frameworks do.
    #[test]
    fn redirects_to_the_backend_stay_on_the_mount() {
        let b = backend_with(|head| {
            let host = head.split("\r\nhost: ").nth(1).unwrap();
            let host = host.split("\r\n").next().unwrap();
            let location = match head.split(' ').nth(1).unwrap() {
                "/v2/absolute" => format!("http://{host}/v2/home?a=1"),
                "/v2/path" => "/v2/home".to_owned(),
                "/v2/app" => format!("http://{host}/"),
                "/v2/elsewhere" => "https://login.test/v2/home?back=/v2/".to_owned(),
                _ => return ok(head),
            };
            format!(
                "HTTP/1.1 303 See Other\r\nLocation: {location}\r\nContent-Length: 0\r\n\
                 Connection: close\r\n\r\n"
            )
        });
        let addr = start(&[proxy(format!("http://{b}/v2"), Some("/api"), false)]);
        for (path, location) in [
            ("/api/absolute", "/api/home?a=1"),
            ("/api/path", "/api/home"),
            ("/api/app", "/"),
            ("/api/elsewhere", "https://login.test/v2/home?back=/v2/"),
        ] {
            let out = get(addr, path);
            assert!(out.starts_with("HTTP/1.1 303"), "{path}: {out}");
            assert_eq!(super::header(&out, "location"), Some(location), "{out}");
        }
        assert!(get(addr, "/api/home?a=1").contains("get /v2/home?a=1 http/1.1"));
    }

    #[test]
    fn a_followed_redirect_names_the_host_it_leads_to() {
        let other = backend_with(ok);
        let b = backend_with(move |_| {
            format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{other}/landed\r\nContent-Length: 0\r\n\
                 Connection: close\r\n\r\n"
            )
        });
        let addr = start(&[proxy(format!("http://{b}/api/"), None, true)]);
        let out = get(addr, "/api/x");
        assert!(out.contains("get /landed http/1.1\r\n"), "{out}");
        assert!(out.contains(&format!("\r\nhost: {other}\r\n")), "{out}");
        assert!(!out.contains(&format!("\r\nhost: {b}\r\n")), "{out}");
    }

    /// A login which answers with a session cookie and a redirect works by default. The browser
    /// doesn't see a redirect which is followed, so not its cookie either.
    #[test]
    fn cookies_set_on_a_redirect_reach_the_browser() {
        let b = backend_with(|head| {
            if head.contains("/login ") {
                "HTTP/1.1 302 Found\r\nSet-Cookie: session=abc\r\nLocation: /home\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_owned()
            } else {
                ok("home")
            }
        });
        let addr = start(&[
            proxy(format!("http://{b}/keep/"), None, false),
            proxy(format!("http://{b}/follow/"), None, true),
        ]);
        let out = get(addr, "/keep/login").to_ascii_lowercase();
        assert!(out.starts_with("http/1.1 302"), "{out}");
        assert!(out.contains("\r\nset-cookie: session=abc\r\n"), "{out}");
        assert!(out.contains("\r\nlocation: /home\r\n"), "{out}");
        let out = get(addr, "/follow/login").to_ascii_lowercase();
        assert!(
            out.starts_with("http/1.1 200") && out.ends_with("home"),
            "{out}"
        );
        assert!(!out.contains("set-cookie"), "{out}");
    }

    #[test]
    fn unreachable_backend_is_bad_gateway() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let b = free.local_addr().unwrap();
        drop(free);
        let (tx, errors) = std::sync::mpsc::channel();
        let reporter = trug::Reporter::new(move |event| {
            if let trug::Event::ProxyError(error) = event {
                tx.send(error.to_string()).unwrap();
            }
        });
        let backend = format!("http://me:secret@{b}/api/");
        let addr = start_reporting(&[proxy(backend, None, false)], reporter);
        assert!(get(addr, "/api/x").starts_with("HTTP/1.1 502"));
        let error = errors.recv().unwrap();
        assert!(error.starts_with("/api/x: "), "{error}");
        // The system's own words for it.
        assert!(error.contains("refused"), "{error}");
        assert!(!error.contains("secret"), "{error}");
    }

    #[test]
    fn backend_credentials_go_into_authorization_only() {
        let b = backend_with(ok);
        let addr = start(&[proxy(format!("http://me:secret@{b}/api/"), None, false)]);
        let out = get(addr, "/api/x");
        assert!(out.contains(&format!("\r\nhost: {b}\r\n")), "{out}");
        // `me:secret`, lowercased with the rest of the head.
        assert!(
            out.contains("\r\nauthorization: basic bwu6c2vjcmv0\r\n"),
            "{out}"
        );
        assert!(!out.contains("secret"), "{out}");
    }

    #[test]
    fn paths_stay_below_the_mount() {
        let b = backend_with(ok);
        let addr = start(&[
            proxy(format!("http://{b}/api/"), None, false),
            proxy(format!("ws://{b}/ws/"), None, false),
        ]);
        for path in [
            "/api/../admin",
            "/api/%2e%2e/admin",
            "/api/.%2E/admin",
            "/api/..%2fadmin",
            "/api/x/..\\..\\admin",
            "/api/..",
        ] {
            let out = get(addr, path);
            assert!(out.starts_with("HTTP/1.1 400"), "{path}: {out}");
        }
        let upgrade = super::raw(
            addr,
            "GET /ws/../admin HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade, close\r\n\
             Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        );
        assert!(upgrade.starts_with("HTTP/1.1 400"), "{upgrade}");
        let out = get(addr, "/api//x//y");
        assert!(out.contains("get /api//x//y http/1.1\r\n"), "{out}");
    }

    #[test]
    fn headers_named_by_connection_are_not_forwarded() {
        let b = backend_with(|head| {
            let body = head.replace("\r\n", "|");
            format!(
                "HTTP/1.1 200 OK\r\nX-Hop: 1\r\nX-End: 2\r\nConnection: close, x-hop\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
        });
        let addr = start(&[proxy(format!("http://{b}/api/"), None, false)]);
        let out = super::raw(
            addr,
            "GET /api/x HTTP/1.1\r\nHost: localhost\r\nX-Mine: 1\r\nX-Other: 2\r\n\
             Connection: close, X-Mine\r\n\r\n",
        );
        assert!(!out.contains("x-mine"), "{out}");
        assert!(out.contains("|x-other: 2|"), "{out}");
        assert!(!out.contains("x-hop"), "{out}");
        assert!(out.contains("x-end: 2"), "{out}");
    }

    /// The backend gets the start of a body before its end was sent, with its length if known.
    #[test]
    fn request_bodies_are_streamed() {
        for (length, first, last, wire) in [
            ("Content-Length: 10", "first", " last", "first"),
            (
                "Transfer-Encoding: chunked",
                "5\r\nfirst\r\n",
                "5\r\n last\r\n0\r\n\r\n",
                "5\r\nfirst\r\n",
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let b = listener.local_addr().unwrap();
            let addr = start(&[proxy(format!("http://{b}/api/"), None, false)]);
            let patience = Some(std::time::Duration::from_secs(30));
            let mut client = TcpStream::connect(addr).unwrap();
            client.set_read_timeout(patience).unwrap();
            write!(
                client,
                "PUT /api/x HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{length}\r\n\r\n{first}"
            )
            .unwrap();

            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(patience).unwrap();
            let mut backend = BufReader::new(stream);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert_ne!(backend.read_line(&mut head).unwrap(), 0, "{head}");
            }
            assert!(
                head.to_ascii_lowercase()
                    .contains(&length.to_ascii_lowercase()),
                "{head}"
            );
            let mut body = vec![0; wire.len()];
            backend.read_exact(&mut body).unwrap();
            assert_eq!(body, wire.as_bytes());

            client.write_all(last.as_bytes()).unwrap();
            let mut body = vec![0; last.len()];
            backend.read_exact(&mut body).unwrap();
            assert_eq!(body, last.as_bytes());
            backend.get_mut().write_all(ok("done").as_bytes()).unwrap();
            let mut out = String::new();
            client.read_to_string(&mut out).unwrap();
            assert!(out.ends_with("done"), "{out}");
        }
    }

    #[test]
    fn followed_redirects_which_repeat_a_body_go_to_the_browser() {
        let b = backend_with(|head| {
            if head.contains("/redir ") {
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: /landed\r\nContent-Length: 0\r\n\
                 Connection: close\r\n\r\n"
                    .to_owned()
            } else {
                ok(head)
            }
        });
        let addr = start(&[proxy(format!("http://{b}/api/"), None, true)]);
        let post = |length: &str| {
            super::raw(
                addr,
                &format!(
                    "POST /api/redir HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{length}"
                ),
            )
        };
        let out = post("Content-Length: 2\r\n\r\nhi");
        assert!(out.starts_with("HTTP/1.1 307"), "{out}");
        let out = post("Content-Length: 0\r\n\r\n");
        assert!(out.contains("post /landed http/1.1\r\n"), "{out}");
    }

    #[test]
    fn websocket_round_trip() {
        websocket_round_trip_with(false, "http://FRONT", "http://FRONT");
    }

    #[test]
    fn websocket_change_origin_rewrites_only_the_page_s_own_origin() {
        websocket_round_trip_with(true, "http://FRONT", "http://BACKEND");
        websocket_round_trip_with(true, "http://app.test", "http://app.test");
    }

    #[allow(clippy::result_large_err)]
    fn websocket_round_trip_with(change_origin: bool, origin: &str, expected_origin: &str) {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;

        let std_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let b = std_listener.local_addr().unwrap();
        let mut p = proxy(format!("ws://{b}/ws"), Some("/socket"), false);
        p.change_origin = change_origin;
        let addr = start(&[p]);
        let named = |origin: &str| {
            origin
                .replace("FRONT", &addr.to_string())
                .replace("BACKEND", &b.to_string())
        };
        let (origin, expected_origin) = (named(origin), named(expected_origin));
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::from_std(std_listener).unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_hdr_async(
                    stream,
                    |req: &tokio_tungstenite::tungstenite::handshake::server::Request, res| {
                        assert_eq!(req.uri().path(), "/ws");
                        assert_eq!(req.uri().query(), Some("a=1"));
                        let header = |name| req.headers()[name].to_str().unwrap();
                        assert_eq!(header("cookie"), "session=abc");
                        assert_eq!(header("origin"), expected_origin);
                        assert_eq!(header("host"), b.to_string());
                        assert_eq!(header("x-forwarded-host"), addr.to_string());
                        Ok(res)
                    },
                )
                .await
                .unwrap();
                while let Some(Ok(message)) = ws.next().await {
                    if message.is_text() || message.is_binary() {
                        ws.send(message).await.unwrap();
                    }
                }
            });
            let mut request = format!("ws://{addr}/socket?a=1")
                .into_client_request()
                .unwrap();
            let headers = request.headers_mut();
            headers.insert("cookie", "session=abc".parse().unwrap());
            headers.insert("origin", origin.parse().unwrap());
            let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
            ws.send(Message::text("hello")).await.unwrap();
            assert_eq!(ws.next().await.unwrap().unwrap(), Message::text("hello"));
            ws.send(Message::binary(vec![1u8, 2, 3])).await.unwrap();
            assert_eq!(
                ws.next().await.unwrap().unwrap(),
                Message::binary(vec![1u8, 2, 3])
            );
            ws.close(None).await.unwrap();
            assert!(
                ws.next()
                    .await
                    .is_none_or(|m| m.is_err() || m.unwrap().is_close())
            );
        });
    }

    /// Has a WebSocket client ask for `graphql-ws` and `mqtt` through trug, and a backend which
    /// checks that and chooses `chosen`. Returns trug's answer to the handshake, in lower case,
    /// after a message went there and back.
    #[allow(clippy::result_large_err)]
    fn websocket_protocol(chosen: Option<&'static str>) -> String {
        use futures_util::{SinkExt, StreamExt};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_tungstenite::WebSocketStream;
        use tokio_tungstenite::tungstenite::Message;
        use tokio_tungstenite::tungstenite::protocol::Role;

        let std_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let b = std_listener.local_addr().unwrap();
        let addr = start(&[proxy(format!("ws://{b}/ws"), None, false)]);
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::from_std(std_listener).unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_hdr_async(
                    stream,
                    |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                     mut res: tokio_tungstenite::tungstenite::handshake::server::Response| {
                        assert_eq!(req.headers()["sec-websocket-protocol"], "graphql-ws, mqtt");
                        assert!(!req.headers().contains_key("sec-websocket-extensions"));
                        if let Some(chosen) = chosen {
                            res.headers_mut()
                                .insert("sec-websocket-protocol", chosen.parse().unwrap());
                        }
                        Ok(res)
                    },
                )
                .await
                .unwrap();
                while let Some(Ok(message)) = ws.next().await {
                    if message.is_text() {
                        ws.send(message).await.unwrap();
                    }
                }
            });
            // By hand, since tungstenite's client gives up without a protocol.
            let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            stream
                .write_all(
                    b"GET /ws HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n\
                      Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
                      Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                      Sec-WebSocket-Extensions: permessage-deflate\r\n\
                      Sec-WebSocket-Protocol: graphql-ws, mqtt\r\n\r\n",
                )
                .await
                .unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(stream.read_u8().await.unwrap());
            }
            let mut ws = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
            ws.send(Message::text("hi")).await.unwrap();
            assert_eq!(ws.next().await.unwrap().unwrap(), Message::text("hi"));
            String::from_utf8(head).unwrap().to_ascii_lowercase()
        })
    }

    #[test]
    fn websocket_protocols_are_negotiated_with_the_backend() {
        let head = websocket_protocol(Some("mqtt"));
        assert!(head.starts_with("http/1.1 101"), "{head}");
        assert!(
            head.contains("\r\nsec-websocket-protocol: mqtt\r\n"),
            "{head}"
        );
        // RFC 6455's own example.
        assert!(
            head.contains("\r\nsec-websocket-accept: s3pplmbitxaq9kygzzhzrbk+xoo=\r\n"),
            "{head}"
        );
        assert!(!head.contains("extensions"), "{head}");
    }

    #[test]
    fn a_websocket_whose_backend_chooses_no_protocol_is_connected_without_one() {
        let head = websocket_protocol(None);
        assert!(head.starts_with("http/1.1 101"), "{head}");
        assert!(!head.contains("sec-websocket-protocol"), "{head}");
    }

    #[test]
    fn a_websocket_handshake_is_not_redirected_nor_taken_unproven() {
        let handshake = "HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n\
                         Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
                         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
        let status = |b: SocketAddr| {
            let addr = start(&[proxy(format!("ws://me:secret@{b}/ws"), None, false)]);
            let mut stream = TcpStream::connect(addr).unwrap();
            write!(stream, "GET /ws {handshake}").unwrap();
            let mut status = [0; 12];
            stream.read_exact(&mut status).unwrap();
            String::from_utf8(status.to_vec()).unwrap()
        };
        let redirects = backend_with(|head| {
            assert!(head.starts_with("get /ws "), "{head}");
            assert!(head.contains("\r\nauthorization: basic "), "{head}");
            "HTTP/1.1 302 Found\r\nLocation: /landed\r\nContent-Length: 0\r\n\r\n".to_owned()
        });
        assert_eq!(status(redirects), "HTTP/1.1 302");
        let unproven = backend_with(|_| {
            "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Accept: bm8=\r\n\r\n"
                .to_owned()
        });
        assert_eq!(status(unproven), "HTTP/1.1 502");
    }

    #[test]
    fn websocket_refusal_passes_through() {
        use std::io::{Read, Write};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let b = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0; 4096];
            let _ = stream.read(&mut buf).unwrap();
            stream
                .write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 4\r\n\r\nnope")
                .unwrap();
        });
        let p = proxy(format!("ws://{b}/ws"), None, false);
        let addr = start(&[p]);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let error = rt
            .block_on(tokio_tungstenite::connect_async(format!("ws://{addr}/ws")))
            .unwrap_err();
        let tokio_tungstenite::tungstenite::Error::Http(response) = error else {
            panic!("{error}");
        };
        assert_eq!(response.status(), 401);
        assert_eq!(response.body().as_deref(), Some(&b"nope"[..]));
    }

    /// TLS backends get a TLS handshake: a backend that is not one gives a 502, both for
    /// HTTP and WebSocket requests.
    #[test]
    fn tls_backends_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let b = listener.local_addr().unwrap();
        let hellos = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = hellos.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut first = [0u8; 1];
                // 0x16: a TLS handshake record.
                if stream.read_exact(&mut first).is_ok() && first[0] == 0x16 {
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            }
        });
        let addr = start(&[
            proxy(format!("https://{b}/api"), None, false),
            proxy(format!("wss://{b}/ws"), None, false),
        ]);
        assert!(get(addr, "/api/x").starts_with("HTTP/1.1 502"));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let error = rt
            .block_on(tokio_tungstenite::connect_async(format!("ws://{addr}/ws")))
            .unwrap_err();
        let tokio_tungstenite::tungstenite::Error::Http(response) = error else {
            panic!("{error}");
        };
        assert_eq!(response.status(), 502);
        assert_eq!(hellos.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn websocket_backend_down_is_bad_gateway() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let b = free.local_addr().unwrap();
        drop(free);
        let p = proxy(format!("ws://{b}/ws"), None, false);
        let addr = start(&[p]);
        let out = get(addr, "/ws");
        assert!(out.starts_with("HTTP/1.1 502"), "{out}");
    }
}

#[test]
fn reload_events_follow_notify_and_inject_script() {
    let dir = dist("reload");
    let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
    let site = Site::new(
        &terrarium::Real::new().into(),
        dir.clone(),
        &BTreeMap::new(),
    )
    .unwrap()
    .with_reload();
    let listeners = rt.block_on(bind(&["127.0.0.1".to_string()], 0)).unwrap();
    let addr = listeners[0].local_addr().unwrap();
    let serving = site.clone();
    rt.spawn(async move { serving.serve(listeners).await });

    let page = request(addr, "GET", "/");
    assert!(page.contains("/_trug/reload"), "{page}");
    assert!(
        !std::fs::read_to_string(dir.join("index.html"))
            .unwrap()
            .contains("_trug")
    );
    assert!(request(addr, "GET", "/_trug/other").starts_with("HTTP/1.1 404"));

    let mut stream = TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "GET /_trug/reload HTTP/1.1\r\nHost: localhost\r\n\r\n"
    )
    .unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_millis(500)))
        .unwrap();
    let mut seen = String::new();
    let mut buf = [0u8; 1024];
    let mut read = |seen: &mut String| {
        if let Ok(n) = stream.read(&mut buf) {
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
    };
    while !seen.contains(": connected") {
        read(&mut seen);
    }
    assert!(seen.contains("text/event-stream"), "{seen}");
    let build = |page: &str| format!("event: build\ndata: {}\n\n", page_build(page));
    while !seen.contains(&build(&page)) {
        read(&mut seen);
    }
    read(&mut seen);
    assert_eq!(seen.matches("event: ").count(), 1, "{seen}");
    site.notify_reload();
    let new = build(&request(addr, "GET", "/"));
    assert_ne!(new, build(&page));
    while !seen.contains(&new) {
        read(&mut seen);
    }
}

#[test]
fn pages_which_connect_after_their_build_was_replaced_are_told() {
    let site = |dir: &std::path::Path| {
        let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
        let site = Site::new(
            &terrarium::Real::new().into(),
            dir.to_owned(),
            &BTreeMap::new(),
        )
        .unwrap()
        .with_reload();
        let listeners = rt.block_on(bind(&["127.0.0.1".to_string()], 0)).unwrap();
        let addr = listeners[0].local_addr().unwrap();
        let serving = site.clone();
        rt.spawn(async move { serving.serve(listeners).await });
        (addr, site)
    };
    let dir = dist("outdated");
    let (addr, running) = site(&dir);
    let page = page_build(&request(addr, "GET", "/"));
    assert_eq!(first_event(addr), page);
    // A failed build leaves the page the newest there is.
    running.notify_error("styles failed");
    assert_eq!(first_event(addr), page);
    running.notify_reload();
    let rebuilt = page_build(&request(addr, "GET", "/users/42"));
    assert_ne!(rebuilt, page);
    assert_eq!(first_event(addr), rebuilt);
    // `trug serve` was restarted, though nothing changed.
    let (addr, _restarted) = site(&dir);
    let restarted = first_event(addr);
    assert!(restarted != page && restarted != rebuilt, "{restarted}");
}

#[test]
fn plain_site_has_no_reload() {
    let dir = dist("noreload");
    let (addr, _site) = start(&dir);
    assert!(request(addr, "GET", "/_trug/reload").starts_with("HTTP/1.1 404"));
    assert!(request(addr, "GET", "/").ends_with("<p>index</p>"));
}

#[test]
fn serves_dist_under_the_public_url() {
    let dir = dist("public-url");
    let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
    let site = Site::new(&terrarium::Real::new().into(), dir, &BTreeMap::new())
        .unwrap()
        .with_public_url("/app/");
    let listeners = rt.block_on(bind(&["127.0.0.1".to_string()], 0)).unwrap();
    let addr = listeners[0].local_addr().unwrap();
    rt.spawn(async move { site.serve(listeners).await });

    assert!(request(addr, "GET", "/app/app.js").ends_with("let a;"));
    assert!(request(addr, "GET", "/app/").ends_with("<p>index</p>"));
    assert!(request(addr, "GET", "/app").ends_with("<p>index</p>"));
    assert!(request(addr, "GET", "/app/sub/").ends_with("<p>sub</p>"));
    assert!(request(addr, "GET", "/app.js").ends_with("let a;"));
}

#[test]
fn build_errors_reach_connected_and_new_pages_until_a_reload() {
    let dir = dist("overlay");
    let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
    let site = Site::new(&terrarium::Real::new().into(), dir, &BTreeMap::new())
        .unwrap()
        .with_reload();
    let listeners = rt.block_on(bind(&["127.0.0.1".to_string()], 0)).unwrap();
    let addr = listeners[0].local_addr().unwrap();
    let serving = site.clone();
    rt.spawn(async move { serving.serve(listeners).await });
    assert!(request(addr, "GET", "/").contains("build-error"));

    let events = |until: &str| {
        let mut stream = TcpStream::connect(addr).unwrap();
        write!(
            stream,
            "GET /_trug/reload HTTP/1.1\r\nHost: localhost\r\n\r\n"
        )
        .unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_millis(300)))
            .unwrap();
        let mut seen = String::new();
        let mut buf = [0u8; 1024];
        let mut read = move |seen: &mut String| {
            if let Ok(n) = stream.read(&mut buf) {
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        };
        while !seen.contains(until) {
            read(&mut seen);
        }
        (seen, read)
    };

    let (mut seen, mut read) = events(": connected");
    assert_eq!(site.notify_error("styles failed\nmain.scss:3"), 1);
    while !seen.contains("data: main.scss:3\n\n") {
        read(&mut seen);
    }
    assert!(
        seen.contains("event: build-error\ndata: styles failed\ndata: main.scss:3\n\n"),
        "{seen}"
    );

    let (late, _late) = events("data: main.scss:3\n\n");
    assert!(late.contains("event: build-error"), "{late}");

    assert_eq!(site.notify_reload(), 2);
    let build = format!(
        "event: build\ndata: {}\n\n",
        page_build(&request(addr, "GET", "/"))
    );
    while !seen.contains(&build) {
        read(&mut seen);
    }
    let (fresh, mut read) = events(&build);
    let mut fresh = fresh;
    read(&mut fresh);
    assert!(!fresh.contains("build-error"), "{fresh}");
}

#[test]
fn a_failed_first_build_serves_pages_that_show_the_error() {
    let dir = std::env::temp_dir().join(format!("trug-serve-nobuild-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
    let site = Site::new(
        &terrarium::Real::new().into(),
        dir.clone(),
        &BTreeMap::new(),
    )
    .unwrap()
    .with_reload();
    let listeners = rt.block_on(bind(&["127.0.0.1".to_string()], 0)).unwrap();
    let addr = listeners[0].local_addr().unwrap();
    let serving = site.clone();
    rt.spawn(async move { serving.serve(listeners).await });

    // No dist and no error: nothing to serve.
    assert!(request(addr, "GET", "/").starts_with("HTTP/1.1 404"));

    site.notify_error("module hello failed: name.txt: not found");
    for path in ["/", "/docs/intro"] {
        let page = request(addr, "GET", path);
        assert!(page.starts_with("HTTP/1.1 503"), "{page}");
        assert!(page.contains("data-trug-no-build"), "{page}");
        assert!(page.contains("/_trug/reload"), "{page}");
    }
    assert!(request(addr, "GET", "/app.js").starts_with("HTTP/1.1 404"));

    // The first good build is served as usual.
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), "<p>index</p>").unwrap();
    site.notify_reload();
    let page = request(addr, "GET", "/");
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("<p>index</p>"), "{page}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A page `trug serve` can build without cargo, with `config` as its Trug.toml, and the command
/// to serve it.
fn page(name: &str, config: &str) -> (std::path::PathBuf, std::process::Command) {
    let dir = std::env::temp_dir().join(format!("trug-serve-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("index.html"),
        "<html><head></head><body>hi</body></html>",
    )
    .unwrap();
    std::fs::write(dir.join("Trug.toml"), config).unwrap();
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_trug"));
    command
        .current_dir(&dir)
        .env("TRUG_CACHE_DIR", dir.join("cache"))
        .args(["serve", "--offline"]);
    (dir, command)
}

#[test]
fn setup_errors_come_before_the_first_build() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    for (name, config, args, message) in [
        (
            "port",
            "",
            ["--port", port.as_str()],
            "cannot bind 127.0.0.1",
        ),
        (
            "address",
            "",
            ["--address", "my-laptop"],
            "invalid address `my-laptop`: expected an IP address or `localhost`",
        ),
        (
            "header",
            "[serve]\nheaders = { \"a b\" = \"c\" }",
            ["--port", "0"],
            "invalid header `a b`",
        ),
        (
            "host",
            "[serve]\nallowed_hosts = [\"https://dev.test\"]",
            ["--port", "0"],
            "invalid `allowed_hosts` entry `https://dev.test`",
        ),
        (
            "proxy",
            "[[proxy]]\nbackend = \"http://127.0.0.1:1\"",
            ["--port", "0"],
            "needs a path",
        ),
    ] {
        let (dir, mut command) = page(name, config);
        let output = command
            .args(args)
            .args(["--message-format", "json"])
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(!output.status.success(), "{name}: {stdout}");
        assert!(stdout.contains(message), "{name}: {stdout}");
        assert!(!stdout.contains("step_started"), "{name}: {stdout}");
        assert!(!dir.join("dist").exists(), "{name}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The directory [`held_hook`] and the test which runs it tell each other in.
const HELD: &str = "TRUG_TEST_HELD";

/// Not a test: the hook of [`held_page`]. Says it runs, and ends once it is let go.
#[test]
#[ignore]
fn held_hook() {
    let Some(held) = std::env::var_os(HELD).map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::write(held.join("started"), std::process::id().to_string()).unwrap();
    for _ in 0..600 {
        if held.join("go").exists() {
            std::fs::write(held.join("ended"), "").unwrap();
            return;
        }
        if !held.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// [`page`] with a hook which runs until `go` is written to the second directory returned.
fn held_page(
    name: &str,
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    std::process::Command,
) {
    let config = format!(
        "[[hooks]]\nstage = \"pre_build\"\ncommand = {:?}\n\
         command_arguments = [\"--exact\", \"held_hook\", \"--ignored\", \"--quiet\"]\n\
         inputs = [\"index.html\"]\noutputs = []\n",
        std::env::current_exe().unwrap()
    );
    let (dir, mut command) = page(name, &config);
    let held = dir.with_extension("held");
    let _ = std::fs::remove_dir_all(&held);
    std::fs::create_dir_all(&held).unwrap();
    command.env(HELD, &held).args(["--port", "0"]);
    (dir, held, command)
}

/// Waits for a file another process writes, and returns what is in it.
fn wait_for_file(path: &std::path::Path) -> String {
    for _ in 0..600 {
        match std::fs::read_to_string(path) {
            Ok(text) if !text.is_empty() => return text,
            _ => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
    panic!("{} was not written", path.display());
}

#[test]
fn an_edit_during_the_first_build_is_built() {
    let (dir, held, command) = held_page("first-edit");
    let mut serve = common::Serve::spawn(command);
    wait_for_file(&held.join("started"));
    // The build has read the page by now.
    std::fs::write(
        dir.join("index.html"),
        "<html><head></head><body>edited</body></html>",
    )
    .unwrap();
    std::fs::write(held.join("go"), "").unwrap();
    let url = common::url(&serve.wait_for("trug serve ·"));
    let addr = url.trim_start_matches("http://").trim_end_matches('/');
    let addr: SocketAddr = addr.parse().unwrap();
    serve.wait_for("index.html changed");
    let page = request(addr, "GET", "/");
    assert!(page.contains("edited"), "{page}");
    drop(serve);
    for dir in [&dir, &held] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// What runs is ended rather than waited for, and what is queued never starts.
#[cfg(unix)]
#[test]
fn stopping_ends_the_running_build() {
    let html = |text: &str| format!("<html><head></head><body>{text}</body></html>");
    for (name, signal, json, first) in [
        ("term", libc::SIGTERM, false, false),
        ("int", libc::SIGINT, false, false),
        ("term-json", libc::SIGTERM, true, false),
        ("int-json", libc::SIGINT, true, false),
        ("term-first", libc::SIGTERM, false, true),
        ("int-json-first", libc::SIGINT, true, true),
    ] {
        let (dir, held, mut command) = held_page(name);
        if json {
            command.args(["--message-format", "json"]);
            command.stdout(std::process::Stdio::null());
        }
        if !first {
            std::fs::write(held.join("go"), "").unwrap();
        }
        // SIGINT is ignored in what a shell runs in the background, and so in its children.
        unsafe {
            use std::os::unix::process::CommandExt;
            command.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                Ok(())
            });
        }
        let mut serve = common::Serve::spawn(command);
        if !first {
            wait_for_file(&dir.join("dist/index.html"));
            // The hook has ended.
            for file in ["go", "started", "ended"] {
                std::fs::remove_file(held.join(file)).unwrap();
            }
            std::fs::write(dir.join("index.html"), html("two")).unwrap();
        }
        wait_for_file(&held.join("started"));
        std::fs::remove_file(held.join("started")).unwrap();
        std::fs::write(dir.join("index.html"), html("three")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(400));

        let (status, took) = serve.end_with(signal);
        assert_eq!(status.code(), Some(0), "{name}: {status}");
        assert!(
            took < std::time::Duration::from_secs(10),
            "{name}: {took:?}"
        );
        // The hook would say that it ended, had it not been.
        std::fs::write(held.join("go"), "").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        for file in ["started", "ended"] {
            assert!(!held.join(file).exists(), "{name}: {file}");
        }
        for dir in [&dir, &held] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Serving a refused dist would hand out the project, or files trug knows nothing of.
#[test]
fn a_refused_dist_is_not_served() {
    for (name, dist, message) in [
        ("dist-root", ".", "it is the project root"),
        ("dist-foreign", "photos", "trug did not build it"),
        ("dist-file", "secret.txt", "is not a directory"),
    ] {
        let (dir, mut command) = page(name, "");
        std::fs::create_dir(dir.join("photos")).unwrap();
        std::fs::write(dir.join("photos/a.txt"), "a").unwrap();
        std::fs::write(dir.join("secret.txt"), "secret").unwrap();
        let output = command
            .args(["--port", "0", "--dist", dist, "--message-format", "json"])
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(!output.status.success(), "{name}: {stdout}");
        assert!(stdout.contains(message), "{name}: {stdout}");
        assert!(!stdout.contains("step_started"), "{name}: {stdout}");
        assert!(!stdout.contains("serving"), "{name}: {stdout}");
        assert!(dir.join("photos/a.txt").is_file(), "{name}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_url_shown_is_the_one_served_here() {
    for (name, public_url, path) in [
        ("relative", "/app/", "/app/"),
        ("absolute", "https://example.com/app/", "/"),
    ] {
        let (dir, mut command) = page(name, "");
        command.args(["--port", "0", "--address", "localhost"]);
        command.args(["--public-url", public_url]);
        let mut serve = common::Serve::spawn(command);
        let url = common::url(&serve.wait_for("trug serve ·"));
        let addr = url
            .strip_prefix("http://")
            .and_then(|url| url.strip_suffix(path))
            .unwrap_or_else(|| panic!("{url}"));
        let addr: SocketAddr = addr.parse().unwrap_or_else(|_| panic!("{url}"));
        assert!(addr.ip().is_loopback(), "{url}");
        let res = request(addr, "GET", path);
        assert!(res.starts_with("HTTP/1.1 200"), "{url}: {res}");
        drop(serve);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
