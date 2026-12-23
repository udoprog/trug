# Serving, live reload and proxies

`trug serve` builds the app, serves `dist` and rebuilds when a source changes.
It takes every flag `trug build` takes.

```sh
trug serve                       # 127.0.0.1:8080
trug serve --port 3000 --address 0.0.0.0
trug serve --release             # serve an optimized build
trug serve --open                # open the page in your browser
```

If the first build fails, `trug serve` prints the error, still starts the
server, and waits for you to fix the files. Open pages show the error overlay
(over the previous `dist` if one already exists) and reload once a build
succeeds. With `--no-watch`, a failed first build exits immediately with the
error.

trug answers to `localhost` and IP addresses only, so that other websites can't
reach your app through a name of theirs. To open it by another name, such as a
tunnel's, list that name in Trug.toml ([Hosts](reference/serve.md#hosts)):

```toml
[serve]
allowed_hosts = ["my-laptop.local"]
```

## Live reload

Once serving, trug watches the directory of `Trug.toml` (or the current
directory without one), the style directories of crates that ship Sass, and any
files read by build modules. After a file changes, trug waits 200 ms for
further edits to settle before starting a rebuild, and changes that arrive
during a build queue one follow-up rebuild. Only the build steps whose inputs
changed run again; the rest reuse their previous output.

- After a build succeeds and its `dist` is swapped in, every open page reloads.
  A page that was not connected then, such as while you restarted `trug serve`,
  reloads as soon as it is again.
- After a build fails, open pages stay on the last working build and show the
  error (including Cargo diagnostics) in an overlay. Click the overlay to
  dismiss it; the next successful build clears it automatically.

trug injects a small live-reload script into the HTML it serves, listening on
`/_trug/reload`. Pass `trug serve --no-watch` to serve the initial build only,
with no file watching and no injected script.

`dist`, its staging directories, `target` and `.git` are never watched, and
neither is what git ignores unless the build reads it (`[watch] gitignore =
false` turns that off). Ignore more with globs, in `Trug.toml` or for one run:

```toml
[watch]
ignore = ["style/generated/**", "*.log"]
```

```sh
trug serve --ignore 'src/shaders/**'
```

A write that leaves a file's contents unchanged does not trigger a rebuild, so
a `pre_build` hook that regenerates identical output will not loop. A hook
whose output changes on every run (for example, writing a timestamp) will
rebuild continuously unless its output path is ignored: list it in the hook's
`outputs`, which the watcher never watches.

Each rebuild reads `Trug.toml` again, so edits to `[build]`, `[[module]]`,
`[[hooks]]`, and `[watch]` paths take effect on the next rebuild. `[serve]`,
`[[proxy]]`, `[watch] debounce_ms`, `[build] dist`, and the public URL stay
fixed once the server is running; trug warns if one changes so you know to
restart the server.

## Single-page apps

In a single-page app (SPA), a client-side router handles URLs such as
`/settings/profile` inside the browser. When the browser requests a path that
matches no file in `dist` and has no file extension, `trug serve` returns
`index.html` so reloading those routes still works. A missing file with an
extension, such as `/logo.png`, still returns 404.

## Headers

You can add custom HTTP headers to every response trug serves itself—for
example, the cross-origin isolation headers needed for `SharedArrayBuffer` or
WebAssembly threads:

```toml
[serve]
headers = { "Cross-Origin-Opener-Policy" = "same-origin", "Cross-Origin-Embedder-Policy" = "require-corp" }
```

## Caching

`trug serve` sends `Cache-Control: no-cache` on `index.html` and other files,
so a reload after a rebuild always gets the new build (files that did not change
are not sent again), and marks the
content-hashed files (`app-0a1b2c3d4e5f6a7b.css`) `immutable`, since their
names change with their contents. A `Cache-Control` in `[serve] headers`
replaces both.

## Proxying to a backend

If your frontend talks to a local API server, `trug serve` can forward a path
prefix to that backend. Because the page and the API then share the same host
and port, you avoid cross-origin (CORS) issues while developing:

```toml
[[proxy]]
backend = "http://127.0.0.1:3000/api"
```

Requests under `/api` now go to `http://127.0.0.1:3000/api`; `/api/users?id=1`
becomes `http://127.0.0.1:3000/api/users?id=1`. Proxies are tried before
files and the single-page fallback.

To serve the backend under a different prefix, use `path`. With

```toml
[[proxy]]
path = "/api"
backend = "http://127.0.0.1:3000/v2"
```

`/api/users` goes to `http://127.0.0.1:3000/v2/users`.

When several prefixes go to one backend as they are, list them in `paths`:

```toml
[[proxy]]
backend = "http://127.0.0.1:3000"
paths = ["/api/", "/files/", "/opensearch.xml", "/ws"]
```

Any proxy also forwards WebSocket upgrades, so `/ws` above needs no entry of
its own. `https://` and `wss://` backends work too.

The client's headers, cookies included, go to the backend. Its redirects go to
the browser, and one to the backend itself is rewritten to stay on trug, so a
login which sets a cookie and redirects works as in production. With
`follow_redirects = true`, trug follows them itself instead; the browser then
sees neither them nor the cookies set on them.

For backends that check the `Origin` header, `change_origin = true` rewrites
your page's to the backend's own. A backend that is down gives
`502 Bad Gateway`.

Every `[[proxy]]` key is in [Trug.toml](reference/trug-toml.md#proxy), and
how requests are routed is in [The dev server](reference/serve.md).

Next: [Wasm modules](modules.md).
