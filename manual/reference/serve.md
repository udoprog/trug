# The dev server

`trug serve` builds once, then serves `dist` over HTTP/1 and, unless
`--no-watch`, rebuilds on changes and reloads open pages. If that first build
fails, `trug serve` still starts (unless `--no-watch`, where it exits with the
error). It prints the error and waits for a change to rebuild; pages get the
error overlay, over the previous `dist` if there is one. It listens on every
address of `[serve] addresses` (or `--address`) at `[serve] port` (or
`--port`), `127.0.0.1:8080` by default, and stops on Ctrl-C or, except on
Windows, SIGTERM. A build which runs then is ended with the hooks and cargo it
started, which get three seconds before they are killed.

It listens before that first build starts, so a port in use, an invalid address
or a bad `[serve]` or `[[proxy]]` entry is reported at once. So is
[a `dist` trug won't replace](dist.md#which-directories-can-be-dist): trug exits
with the error, and serves nothing of it. A page opened during the build loads
once it is done.

## What it shows

Each build is a line once it is done: how it went, its profile, the steps it
reused and how many open pages were told to reload, then what changed to start
it. When stderr is a terminal, a last line stays below them with the URLs it
serves and what it is doing. Without a terminal, that line is printed whenever
it changes:

```text
✓   1.2s build · dev
    info proxying /api to http://localhost:3000/api
    info watching ., ../shared/style
●        trug serve · http://127.0.0.1:8080/ · waiting for changes
✓   0.1s build · dev, reused metadata, cargo, reloaded 1 page · style/app.scss changed
✗   0.0s build › compiling styles · failed
✗   0.0s build · style/app.scss: Undefined variable. · style/app.scss changed
           ╷
         1 │ .a { color: $nope; }
           │             ^^^^^
           ╵
           style/app.scss 1:13  root stylesheet
●        trug serve · http://127.0.0.1:8080/ · serving the last good build
○        build · skipped: no step reads it · notes.md changed
```

A failed build is shown with its error, and the step it failed in. Its steps
are only shown while they run, or if they fail; `-v` shows all of them. Ctrl-C
ends it with a line counting the builds, and exit code 0.

## Opening a browser

`trug serve --open` opens the page in the default browser once the server is
listening, also when the first build failed and the page shows its error. It
opens once, not on rebuilds. The URL is the first of those trug shows.

Those are each address with the page's public URL path, or with `/` when the
public URL is on another host, since the page is served here all the same.
`0.0.0.0` and `::`, which listen on every address, are shown as `127.0.0.1` and
`::1`.

On Linux and the BSDs, the `BROWSER` environment variable picks another browser. If
none can be opened, trug prints a warning and keeps serving.

## Hosts

trug answers requests whose `Host` is an IP address, `localhost` or a name
below it (`app.localhost`), with any port. Any other gets 403, proxied paths
and the reload stream included: a website can point a name of its own at
`127.0.0.1`, and would then read what is served here and use the proxied
backend as if it were the app.

To reach trug by another name, such as this machine's name on the network or a
tunnel's, list it:

```toml
[serve]
allowed_hosts = ["my-laptop.local", "*.tunnel.example"]
```

`*.` stands for every name below the one after it, but not that name itself.

## Routing

Each request is answered by the first of these that applies:

1. **`/_trug/`** paths are trug's own. `/_trug/reload` is the reload stream
   (without `--no-watch`); any other `/_trug/` path is a 404.
2. **Proxies**, in the order of the `[[proxy]]` entries: the first whose
   prefix matches the path forwards the request. A prefix matches the path
   itself and anything below it (`/api` matches `/api` and `/api/users`, not
   `/apis`).
3. **Files** in `dist`, for `GET` and `HEAD`; other methods get 405. When the
   page has a public URL other than `/`, a path under it is served as if the
   prefix were not there, and other paths are served from the `dist` root as
   usual. A directory serves its `index.html`. A path that could lead out of
   `dist` (`..`, a `\`, or on Windows a `:` or a device name such as `NUL`)
   gets 400.
4. **The single-page app (SPA) fallback**: a path with no file and no extension
   gets `dist/index.html`.
5. **No build yet**: while the first build has failed and there is no file to
   serve, a path with no extension gets a 503 page that shows the error
   overlay and reloads once a build succeeds.
6. Otherwise 404.

`dist` is looked up on every request, so each swapped-in build is served from
the next request on. `[serve] headers` are added to every response trug
answers itself, but not to proxied ones.

The content type comes from the file extension, in upper or lower case; any
other than these is `application/octet-stream`:

- pages and code: `html`, `htm`, `css`, `js`, `mjs`, `json`, `map`, `wasm`,
  `webmanifest`;
- text and documents: `txt`, `md`, `csv`, `vtt`, `xml`, `pdf`, `zip`;
- images: `svg`, `png`, `apng`, `jpg`, `jpeg`, `gif`, `webp`, `avif`, `bmp`,
  `ico`;
- fonts: `woff`, `woff2`, `ttf`, `otf`;
- audio and video: `mp3`, `m4a`, `aac`, `ogg`, `oga`, `opus`, `flac`, `wav`,
  `weba`, `mp4`, `m4v`, `webm`, `ogv`, `mov`.

A `Range` request for one range of a file gets that part (206), which browsers
need to seek in audio and video. One for several ranges gets the whole file.

## Caching

trug sets `Cache-Control` on every response it answers itself:

- **Content-hashed files**, named `<stem>-<hash>.<ext>` with a 16-digit
  lowercase hex `<hash>` ([dist](dist.md#what-dist-holds)), get
  `public, max-age=31536000, immutable`: their name changes with their
  contents, so the browser never asks again.
- **Everything else**, `index.html`, the single-page app fallback, unhashed
  files and errors, gets `no-cache`: the browser revalidates each load, so a
  reload after a rebuild gets the new build.

A `Cache-Control` in `[serve] headers` replaces both. Proxied responses keep
the backend's headers.

Every file has an `ETag` made from its contents, so a browser that has the
file and revalidates it gets a 304 without the contents if they are the same,
also after a rebuild.

## Watching and rebuilding

- **What is watched:** each `[watch] watch` path (the project root by
  default), `Trug.toml` (and, without `-c`, the `Trunk.toml` beside it, which
  is read when there is no `Trug.toml`), the `index.html` it names, `Trug.lock`, and what
  each build step read (its inputs):
  - styles: each stylesheet, every file it loaded, `pkg:` ones included, and
    the directories its URLs were resolved in, so a new file that would
    change what a URL resolves to rebuilds;
  - cargo: what Cargo's `.d` dependency file lists for the app's `.wasm` (the
    sources of path packages, `include_str!` files, and build scripts'
    `rerun-if-changed` paths), minus anything under the target directory or
    `$CARGO_HOME`, plus every path package that has a build script, as cargo
    lists its files: its directory less its `target`, the cargo target
    directory, `.git`, what git ignores there and nested packages, so a path
    dependency's build output and ignored worktrees never rebuild; and the
    `.cargo/config.toml` and `rust-toolchain.toml` of each directory above the
    app, whether or not there is one;
  - the sources of `copy-file`, `copy-dir` and `icon` directives;
  - for each module, the files it read and the leading literal path of each
    `read` grant (`docs` for `docs/**/*.md`), under its `root`.

  These are watched even outside the `[watch]` paths. A failed build still
  watches what it read before failing: the files a stylesheet loaded before
  its error, what a failed module read, and every path package, listed so,
  when cargo fails. Grants are watched from the start, before the module has
  run, so a module that fails on the first build rebuilds once you fix its
  input. Files are watched through their directory, so editors that replace
  a file are seen. A path that does not exist is watched through its nearest
  existing directory, so creating it rebuilds, also after it was deleted. A
  directory that can't be watched is named in a warning. Windows refuses to
  rename a directory while one below it is watched: stop `trug serve` first.
- **What is ignored:** `dist`, its staging directories, `target` and `.git`
  in the project root, the app's cargo target directory, the `outputs` of
  `[[hooks]]`, and paths matching `[watch] ignore` or `--ignore`. Paths git
  ignores (`.gitignore`, `.ignore`, `.git/info/exclude` and git's global
  excludes file) are ignored too, unless a build step reads them;
  `[watch] gitignore = false` turns that off. On Linux, where each watched
  directory counts against the user's `fs.inotify.max_user_watches`, ignored
  directories are not watched at all; trug says when that limit is reached.
- **What counts as a change:** a file whose content, once writes to it have
  stopped, differs from what was last seen. Rewriting a file with the same bytes
  is not a change, and neither is a temporary file which is gone by then.
- **When it rebuilds:** after `debounce_ms` (200) of quiet following a change.
  Changes no step reads don't prolong the wait for one that a step does, and it
  is never longer than ten times `debounce_ms`. One build runs at a time;
  changes during a build, the first one included, queue one more build, however
  many there were. If the system reports that it lost track of changes, the
  steps are checked as after any change.
- **What a rebuild runs:** only the steps whose inputs (the list above, by
  content), configuration or upstream output changed; the rest reuse their
  last output, named after `reused` in the build's line. A hook with `inputs` runs only when
  they changed or an output is missing; a hook without `inputs` always runs,
  and while there is one, so does cargo. `dist` is still replaced whole, and
  is the same as a fresh build's.
- **A change no step reads:** with no `[watch] watch` key, nothing is built:
  editing `notes.md` shows a skipped build ("no step reads it") naming it, and
  the page is not reloaded. Every step runs instead when the file is under a path
  `[watch] watch` lists, under a path module's directory, or when there is a
  hook without `inputs`. Give hooks `inputs` and `outputs` (see
  [hooks](trug-toml.md#declared-inputs-and-outputs)) so their files are tracked
  like any step's. List a directory in `[watch] watch` for other inputs trug
  can't see, such as a `build.rs` without `rerun-if-changed`.
- **Editing `Trug.toml`:** every rebuild reads it again, so `[build]`,
  `[[module]]` and hook changes apply to the next build, and `[watch] watch`
  and `ignore` change what is watched. A few settings are fixed once the
  server is up: `[serve]`, `[[proxy]]`, `[watch] debounce_ms`, `[build] dist`
  and the public URL. Changing one prints a warning to restart
  `trug serve`, and the old value stays in use until then. A `Trug.toml`
  that doesn't parse fails the build like any other error: the page shows
  it, and the last good `dist` is still served.

## Reload and the error overlay

Every HTML response gets a small script inserted before the last `</body>` (or
at the end) that opens an `EventSource` (Server-Sent Events) connection on
`/_trug/reload`:

- each good build has an id, which the script knows for its own page and the
  server sends when the page connects and after each build is swapped in. When
  they differ, the page reloads. So a page also reloads if it missed a build:
  while the connection was down, the computer slept or `trug serve` was
  restarted;
- after a build fails, it sends a `build-error` event with the error, cargo's
  diagnostics included, and the page shows it in a full-page overlay. A click
  dismisses it. Pages that connect while the last build is failed get the
  overlay at once; the next good build clears it.

`--no-watch` turns all of this off: no watching, no script, no
`/_trug/reload`.

## Proxies

Each `[[proxy]]` ([keys](trug-toml.md#proxy)) mounts a backend under one or
more prefixes, each without a trailing `/`:

- by default, the backend URL's path; a request's path below it, and its
  query, are appended to the backend's path;
- with `path`, that prefix instead, replaced by the backend's path in the same
  way;
- with `paths`, each of them, forwarded as they are: the request's whole path
  is appended to the backend's path.

| `backend` | Key | Request | Forwarded to |
| --- | --- | --- | --- |
| `http://127.0.0.1:3000/api` | | `/api/users?id=1` | `http://127.0.0.1:3000/api/users?id=1` |
| `http://127.0.0.1:3000/v2/` | `path = "/api"` | `/api/users` | `http://127.0.0.1:3000/v2/users` |
| `ws://127.0.0.1:3000/events` | `path = "/ws"` | `/ws` (upgrade) | `ws://127.0.0.1:3000/events` |
| `http://127.0.0.1:3000` | `paths = ["/api", "/ws"]` | `/api/users`, `/ws` (upgrade) | `http://127.0.0.1:3000/api/users`, `ws://127.0.0.1:3000/ws` |

A request with `Upgrade: websocket` is proxied as a WebSocket, any other as
HTTP, whatever the backend's scheme: `http://` and `ws://` are plain, `https://`
and `wss://` are TLS, checked against the system's root certificates.

The rest of the path is forwarded as it is, empty segments (`/api//users`)
included, but one with a `.` or `..` segment, percent-encoded or not, gets 400:
it could lead to a path outside of the mount.

A user and password in `backend` (`http://user:password@127.0.0.1:3000`) are
sent as `Authorization`, unless the request has its own, and are not shown.

**HTTP** proxies forward the method, body, and headers, minus hop-by-hop
(connection-specific) headers such as `Connection` and those it names,
`Keep-Alive`, `Transfer-Encoding`, and `Upgrade`. The body is passed on as it
arrives. `Host` is set to the backend's host, and
the client's original host goes in `X-Forwarded-Host` alongside
`X-Forwarded-Proto: http`. The response is streamed back with its status and
headers. System proxy settings are not used.

Redirects go to the browser, with the cookies set on them, so a login which
answers with a session cookie and a redirect works as it does in production. A
`Location` on the backend is rewritten to where trug serves it. With
`path = "/api"` and `backend = "http://127.0.0.1:3000/v2"`:

| The backend's `Location` | The browser gets |
| --- | --- |
| `http://127.0.0.1:3000/v2/home` or `/v2/home` | `/api/home` |
| `http://127.0.0.1:3000/`, on the backend but under no mount | `/`, the app itself |
| `https://login.example.com/`, on another host | the same |

With `follow_redirects = true`, trug follows up to 10 redirects itself, and the
browser gets the last response as the answer to its own request. It sees nothing
of the redirects:

- cookies set on one are lost, and are not sent to where it leads either;
- the address stays the one it asked for, so relative links in a page it lands
  on resolve against that.

A 307 or 308 answering a request with a body asks for the body to be sent again,
which trug has not kept, so it goes to the browser all the same.

**WebSocket** upgrades connect to the backend with the client's headers
(cookies, `Origin`, ...) and, once it accepts, upgrade the client and pipe
text, binary, ping, pong and close frames both ways. The subprotocols the client
asks for (`Sec-WebSocket-Protocol`) go to the backend, and the one it chooses to
the client; if it chooses none, the client is connected without one, which
browsers take as a failure. Extensions, such as compression, are not forwarded.
A backend that refuses the upgrade has its response passed to the client, a
redirect included.

With `change_origin`, the `Origin` header of a request from a page trug serves,
one whose host and port are the request's `Host`, is replaced by the backend's
origin (`ws://` backends as `http://`, `wss://` as `https://`). Any other
`Origin` is passed on as it is, so a backend which checks it still refuses other
sites. Browsers let any page open a WebSocket to this machine, so a backend
which takes them should check it.

A backend that cannot be reached gives `502 Bad Gateway`, and the request's
path and the error, with its causes, are printed as a warning.
