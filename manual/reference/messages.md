# Machine-readable output

`trug build`, `trug check` and `trug serve` take `--message-format json`, for
a tool that runs trug and shows its progress its own way, as cargo's
`--message-format json` does for cargo.

| Flag | Default | Does |
| --- | --- | --- |
| `--message-format human\|json` | `human` | `json` writes one JSON object per line to stdout and none of the human output: no status lines, live status line, colours or summary, and `trug build` does not print the `dist` path line. |

```sh
trug build --release --message-format json | while read -r line; do …; done
```

Each line is a whole JSON object, written and flushed as it happens. Everything
the programs trug runs (cargo, hooks, wasm-bindgen, wasm-opt) print goes to
stderr, what they write to stdout included, so stdout holds nothing but
messages. `--color` still decides whether cargo colours its diagnostics, and
`-q` still runs cargo with `--quiet`.

The exit status is as without the flag: non-zero when the command fails, after
a `build_failed` message.

## Versioning

The first message is always `trug_version`. Its `format` is the version of
this format, now `1`. It is raised when a message or field is removed or
changes meaning; new messages and new fields do not raise it, so a reader
should ignore a `reason` or field it does not know.

```json
{"reason":"trug_version","format":1,"version":"0.3.1","command":"build"}
```

`command` is `build`, `check` or `serve`.

## Messages

Every message has a `reason`, which names it. Durations are whole
milliseconds (`took_ms`), sizes are bytes, and paths are strings. A field
shown as `null` is always present and may be `null`.

### Steps

```json
{"reason":"step_started","step":"styles","child_output":false}
{"reason":"step_finished","step":"styles","took_ms":12}
{"reason":"step_failed","step":"cargo","took_ms":3510}
```

`step` is one of `hooks`, `styles`, `modules`, `cargo`, `wasm-bindgen`,
`wasm-opt`, `output` and `swap` (the new `dist` replacing the old). Steps run
one at a time: `step_finished` or `step_failed` ends the step that started
last. `child_output` is `true` when a program the step runs (cargo, a hook)
writes to the terminal while it runs. A step whose last result is reused
neither starts nor finishes; `build_finished` lists it under `reused`.

### Cargo's progress

```json
{"reason":"cargo_progress","package":"syn","version":"3.0.10","fresh":false,"done":8,"total":12}
{"reason":"cargo_progress","package":"serde_core","version":"1.0.230","fresh":null,"done":9,"total":12}
```

During the `cargo` step, one for each unit of work cargo finishes: a crate
compiled, or found up to date (`fresh` is `true`), or a build script run
(`fresh` is `null`, since cargo does not say). A package can have several
units: its build script, that script's run, and the crate itself for the host
and for wasm. `version` is `null` when cargo's package id has none.

`done` counts the units finished in this step, this one included, and goes up
by one each time. `total` is how many units the step has, or `null` when not
known: cargo gives it only in the progress bar it draws once it has something
to compile, so units that are up to date usually come before it, and a step
where everything is has none. `done` is never more than a `total` in the same
message.

To get the count when stderr is not a terminal, trug has cargo draw its bar
and takes it out of what it passes on to stderr. Cargo's
`Downloading crates ...` line is left out with it; the `Downloaded` lines are
not.

### Commands and tools

```json
{"reason":"command","command":"cargo build --target wasm32-unknown-unknown"}
{"reason":"tool","name":"wasm-bindgen","path":"/home/me/.cache/trug/wasm-bindgen/0.2.100/bin/wasm-bindgen"}
```

`command` is a program about to run, quoted as a shell would need it. `tool`
is a tool found and about to be used.

### Downloads and installs

```json
{"reason":"download_started","name":"wasm-bindgen","version":"0.2.100"}
{"reason":"download_progress","name":"wasm-bindgen","done":1048576,"total":4194304}
{"reason":"download_finished","name":"wasm-bindgen","version":"0.2.100"}
{"reason":"download_failed","name":"wasm-bindgen"}
{"reason":"installing","name":"wasm-bindgen-cli","version":"0.2.100"}
```

`total` is `null` when the server does not say. `download_progress` comes at
most every 100 ms, and once more when the last byte has arrived unless that
count was already sent. `version` is the release's number, so binaryen's
`version_134.a` is `"134.a"`. A failed download is followed
by a `warning` or the `build_failed` that names its error. `installing` means
the tool is being built with `cargo install`, whose output goes to stderr.

### Diagnostics

```json
{"reason":"warning","message":"careful\n    style/app.scss 3:1  root stylesheet","location":{"file":"style/app.scss","line":3,"column":1}}
{"reason":"info","message":"wrote dist/install.sh"}
{"reason":"debug","message":"style/app.scss:4 DEBUG: 12px","location":null}
```

`warning` is a Sass `@warn` or deprecation, a `Trug.toml` warning, a missing
tool, a module's warning or a watch error. `info` is a module's info log and
the like; `debug` is a Sass `@debug`. `message` is the text the human output
shows, Sass's source snippet and stack trace included, without a leading
`WARNING: `.

`location` is where the diagnostic is when it comes from Sass: the innermost
stack frame, with `file` as Sass shows it (relative to the current directory
when below it) and 1-based `line` and `column`. It is `null` when there is
none. `build_failed` has the same `location`.

The command's own final error is `build_failed`.

```json
{"reason":"compiler_message","level":"warning","message":"function `unused` is never used","code":"dead_code",
 "rendered":"warning: function `unused` is never used\n --> src/lib.rs:12:4\n…","package":"app",
 "location":{"file":"src/lib.rs","line":12,"column":4}}
```

(Shown on several lines here; trug writes it on one.)

`compiler_message` is a diagnostic from rustc, for any crate in the build.
Cargo repeats the warnings of a crate that is up to date. The same text still
goes to stderr, so a reader that shows stderr should not show these too; that
is why they are not `warning` messages.

- `level`: as rustc names it: `error`, `warning`, `note`, `help`,
  `failure-note` (such as the pointer to `rustc --explain`) or
  `error: internal compiler error`.
- `message`: the short text; `rendered` is the whole diagnostic as rustc
  prints it, without colours.
- `code`: the error code or lint, such as `E0308` or `dead_code`, or `null`.
- `package`: the package being compiled.
- `location`: the start of the diagnostic's first primary span, or `null`.
  `file` is as rustc names it: relative to the workspace root for the
  workspace's own crates, absolute for most others.

### End of a build

```json
{"reason":"build_finished","success":true,"release":false,"took_ms":2140,"dist":"/app/dist",
 "outputs":[{"path":"app-1f2e3d4c.css","kind":"css","size":407,"gzip_size":333,"files":null},
            {"path":"assets","kind":"assets","size":20480,"gzip_size":9120,"files":3}],
 "stylesheets":[{"source":"style/app.scss","size":30,"pruned_classes":[],"pruned_rules":0,"pruned_bytes":0}],
 "modules":[{"name":"tiny","obtained":"built","cached":false,"denied":0}],
 "wasm_opt":"dev_build","wasm_unoptimized":null,"reused":["metadata","style:0","cargo"]}
```

(Shown on several lines here; trug writes it on one.)

`build_finished` ends every good build, and under `serve` every good rebuild.
It holds what the human summary shows:

- `dist`: the absolute path of `dist`, the line `trug build` prints to stdout
  without the flag.
- `outputs`: what the build wrote to `dist`, in the order it was written.
  `path` is relative to `dist` with `/` separators; `kind` is one of `html`,
  `wasm`, `js`, `css`, `icon`, `assets` (a copied directory, with its file
  count in `files`), `file` and `module`; `gzip_size` is `null` when not
  computed (a file or directory over 64 MiB).
- `stylesheets`: each `rel="scss"` stylesheet's compiled size, and what
  [`[style] prune`](trug-toml.md#pruning) dropped from it.
- `modules`: each `[[module]]` run: `obtained` is `prebuilt` or `built`,
  `cached` whether its outputs came from the output cache, `denied` how many
  calls its sandbox denied, not counting paths which don't exist.
- `wasm_opt`: `ran`, `cached`, `dev_build`, `disabled` (`[build] wasm_opt =
  false`), `missing` (no wasm-opt found) or `no_app`; `wasm_unoptimized` is the
  wasm's size before wasm-opt, when it ran.
- `reused`: the steps whose last result was used again: `hooks`, `metadata`,
  `style:N` and `static:N` (the page's Nth stylesheet or copied file),
  `module:0` (for every module), `cargo`, `wasm-bindgen`, `wasm-opt` and
  `output`.

```json
{"reason":"build_failed","success":false,"step":"styles","message":"style/app.scss: Undefined variable.\n  ╷\n1 │ .a { b: $x }\n  │         ^^\n  ╵\n  style/app.scss 1:9  root stylesheet","location":{"file":"style/app.scss","line":1,"column":9}}
```

`build_failed` is the error a command ends with, and under `serve` a failed
build or rebuild, after which the server keeps serving the last good build (or
waits for a change). `step` is the step that failed, named as in `step_failed`,
or `null` when the error came from no step, such as a bad `Trug.toml` or the
findings of `trug check`. `message` is the whole error, with its causes. For a cargo
failure, cargo's own diagnostics went to stderr as it ran, and rustc's came as
`compiler_message`.

### trug check

```json
{"reason":"finding","message":"dead: .a-unused is styled and written by no source; remove it, or allow it with [style] dynamic or foreign"}
{"reason":"check_finished","success":true,"classes":42,"message":"42 classes against 7 Rust files, 3 single-use"}
```

Each finding is a `finding`; with any, the check ends with `build_failed`
(`trug check: N findings in M classes`), else with `check_finished`, whose
`classes` is how many classes it checked.

### trug serve

```json
{"reason":"serving","urls":["http://127.0.0.1:8080/"],"proxies":[{"mount":"/api","backend":"http://localhost:3000/api"}],"watching":[".","/src/sockel/style"]}
{"reason":"changed","paths":["style/app.scss"]}
{"reason":"skipped","paths":["notes.md"]}
{"reason":"reloaded","pages":1}
{"reason":"proxy_error","message":"/api/users: error sending request for url (http://localhost:3000/api/users): client error (Connect): tcp connect error: Connection refused (os error 111)"}
```

`serving` comes once the server listens, after the first build's
`build_finished` or `build_failed`: the URLs it serves, the proxied mounts and
every watched path (relative to the project root when below it). `changed`
names the files whose change starts a rebuild (relative to the project root
when below it); `skipped` names changed files no build step reads, so nothing
is built. `reloaded` follows a good rebuild with how many open pages were told
to reload. `proxy_error` is a proxied request that failed and got a 502: its
path, then the error with its causes, whose text varies by system; unlike
the human output, every one is reported.
