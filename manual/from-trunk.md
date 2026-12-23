# Moving from trunk

trug uses the same configuration layout and HTML directive style as
[trunk](https://trunkrs.dev). For projects that use the shared features, moving
over starts with two renames in `index.html`:

| trunk | trug |
| --- | --- |
| `<link data-trunk rel="...">` | `<link data-trug rel="...">` |
| `<base data-trunk-public-url>` | `<base data-trug-public-url>` |

trug does not read the `data-trunk` forms, so rename every occurrence.

Renaming `Trunk.toml` to `Trug.toml` can wait. Without a `Trug.toml`, trug
reads `Trunk.toml` and warns on every run until you rename it. It skips the
keys trug does not support, with a warning naming each, instead of failing on
them.

## What carries over

`Trug.toml` keeps trunk's shape for what trug supports: `[build]` with
`target` and `dist`, `[[hooks]]` with `stage = "pre_build"`, `command` and
`command_arguments` (and trug's `inputs` and `outputs`), `[serve]` with `addresses`, `port` and `headers`
(and trug's `allowed_hosts`),
`[watch]` with `watch` and `ignore`, and `[[proxy]]` with `backend`. trunk's
`rewrite` is trug's `path`, `ws` is not needed, since any proxy forwards
WebSocket upgrades, and neither is `no_redirect`, which is the default. A
`Trunk.toml` is translated for you; in a `Trug.toml`, `rewrite`, `ws` and
`no_redirect` are errors that say so. Any other key is an error, so trug tells you what it does not support instead of ignoring it. Once you
rename the file, remove the keys trug warned about. All keys are in
[Trug.toml](reference/trug-toml.md).

The directives trug supports are `rust`, `scss`, `css`, `copy-dir`,
`copy-file` and `icon`; any other `rel` is an error. See
[index.html directives](reference/directives.md).

## What differs

- **The output.** `index.html` has no Subresource Integrity (SRI) `integrity`
  attributes, no `window.wasmBindings` global, and no `TrunkApplicationStarted`
  event. The WebAssembly file is named `<name>_bg-<hash>.wasm`, where trunk
  writes `<name>-<hash>_bg.wasm`. There is no `.trunk-lock`.
- **Failed builds do not touch `dist`.** trug builds into a staging directory
  and swaps it into place only when every step succeeds. While serving,
  `trug serve` reloads open pages only after a successful swap.
- **A `dist` trunk left has to go first.** trug
  [replaces only what it built](reference/dist.md#which-directories-can-be-dist),
  so delete the old `dist`, or run `trug clean`, before the first build.
- **Proxied redirects go to the browser.** trunk follows a backend's redirects
  unless `no_redirect` is set, which loses the cookies set on them. trug does so
  only with [`follow_redirects = true`](reference/trug-toml.md#proxy).
- **Sass needs no dart-sass.** trug compiles it in-process, and resolves
  `pkg:<crate>` URLs to the Sass your dependencies ship. See
  [Sass from crates](sass-from-crates.md).
- **Tools are pinned.** wasm-bindgen is always the version in your
  `Cargo.lock`, fetched and cached by trug.
- **Plain files are not copied.** Only what a directive names reaches `dist`;
  a file the page links to by a plain `<link>` or `<a>` needs a
  `rel="copy-file"` or `rel="copy-dir"` directive.

That is the end of the guide. The [reference](README.md#reference) has
every command, key and directive.
