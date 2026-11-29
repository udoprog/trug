# Serving, live reload and proxies

`trug serve` builds the app, serves `dist` and rebuilds when a source changes.
It takes every flag `trug build` takes.

```sh
trug serve                       # 127.0.0.1:8080
trug serve --port 3000 --address 0.0.0.0
trug serve --release             # serve an optimized build
```

The first build has to succeed; if it fails, `trug serve` exits with the error.

## Live reload

Once serving, trug watches the directory of `Trug.toml` (or the current
directory without one), plus the style directories of every crate that ships
Sass. A change waits for 200 ms of quiet, then starts one rebuild; changes that
arrive during a build queue exactly one more.

- After a build succeeds and its `dist` is swapped in, every open page reloads.
- After a build fails, the pages stay as they were and show the error (cargo's
  diagnostics included) in an overlay. Click it to dismiss it; the next good
  build clears it.

trug injects a small script into the HTML it serves to do this. It listens on
`/_trug/reload`. `trug serve --no-watch` serves the first build only, with no
watching and no script.

`dist`, its staging directories, `target` and `.git` are never watched. Ignore
more with globs, in `Trug.toml` or for one run:

```toml
[watch]
ignore = ["style/generated/**", "*.log"]
```

```sh
trug serve --ignore 'src/shaders/**'
```

A write that leaves a file's content unchanged is not a change, so a hook that
regenerates identical output does not loop. A hook whose output differs every
time (a timestamp, say) rebuilds forever unless you ignore what it writes.

Each rebuild reads `Trug.toml` again, so module, hook and `[build]` edits
apply to the next build. `[serve]`, `[[proxy]]`, `[watch] debounce_ms` and
`[build] dist` are fixed once the server is up; trug warns when one changes,
and a restart applies it.

## Single-page apps

A request for a path that has no file and no extension gets `index.html`, so a
client-side router's URLs (`/settings/profile`) work on reload. A missing
`/logo.png` is still a 404.

## Headers

Add headers to every response, for example the ones that cross-origin
isolation needs:

```toml
[serve]
headers = { "Cross-Origin-Opener-Policy" = "same-origin", "Cross-Origin-Embedder-Policy" = "require-corp" }
```

## Proxying to a backend

An app with a backend can have `trug serve` forward a path prefix to it, so
the page and its API share an origin while you develop:

```toml
[[proxy]]
backend = "http://127.0.0.1:3000/api"
```

Requests under `/api` now go to `http://127.0.0.1:3000/api`; `/api/users?id=1`
becomes `http://127.0.0.1:3000/api/users?id=1`. Proxies are tried before
files and the single-page fallback.

To serve the backend under a different prefix, use `rewrite`. With

```toml
[[proxy]]
rewrite = "/api"
backend = "http://127.0.0.1:3000/v2"
```

`/api/users` goes to `http://127.0.0.1:3000/v2/users`.

WebSockets need their own entry with `ws = true` and a `ws://` backend:

```toml
[[proxy]]
rewrite = "/ws"
backend = "ws://127.0.0.1:3000/events"
ws = true
```

The client's headers, cookies included, go to the backend. trug follows the
backend's redirects itself unless `no_redirect = true`, and rewrites the
`Origin` header to the backend's own with `change_origin = true`, for backends
that check it. A backend that is down gives `502 Bad Gateway`.

Every `[[proxy]]` key is in [Trug.toml](reference/trug-toml.md#proxy), and
how requests are routed is in [The dev server](reference/serve.md).

Next: [Wasm modules](modules.md).
