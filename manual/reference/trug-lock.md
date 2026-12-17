# Trug.lock

`Trug.lock` pins the exact versions of the [`[[module]]`](trug-toml.md#module)
crates, and their dependencies, that a project's build runs. It sits beside
`Trug.toml`, is in cargo's `Cargo.lock` format, and **is meant to be
committed**, for the same reason an application commits its `Cargo.lock`: it
fixes the programs that generate files you publish.

A project without `[[module]]` entries has no `Trug.lock`.

## How it is kept

Cargo only reads a lock file sitting beside its workspace root, so trug syncs
`Trug.lock` in and out of the [modules' workspace](modules.md#resolving):

1. It writes the workspace's manifest from `Trug.toml`.
2. It copies `Trug.lock`, when there is one, to
   `<target>/trug/modules/Cargo.lock`.
3. It runs `cargo metadata` there, which resolves the modules and updates the
   working lock if `Trug.toml` asks for something it does not have.
4. It copies the working lock back to `Trug.lock` if it differs. An unchanged
   lock is not rewritten, and `--locked` never writes it.

So adding a module or changing its `version` updates `Trug.lock` on the next
build; nothing else moves it.

## `--locked` and path modules

`--locked` does not count the version of a crate taken by `path`, whether a
module or one of its path dependencies. Releasing a module that lives in the
repository therefore does not make `Trug.lock` stale; the next build without
`--locked` records the new version. Every other change still fails: a package
added or removed, a crates.io or git package at another version, or different
dependencies.

The exception is two path crates with the same name, whose versions are what
tells them apart and so are checked.

## Commands

| Command | Does |
| --- | --- |
| `trug build --locked`, `trug serve --locked` | Fail when `Trug.lock` would change, [path versions aside](#--locked-and-path-modules) (and pass `--locked` to the app's cargo too). For CI. |
| `trug modules update` | `cargo update` every module to the newest version `Trug.toml` allows, and write `Trug.lock`. |
| `trug modules update <package>` | The same for one module (`cargo update --package <package>`). |
| `trug modules outdated` | List the crates.io modules with their locked version, the newest version `Trug.toml` allows, and the newest release. |

Nothing moves `Trug.lock` when a module publishes a new release, so projects
drift behind. Run `trug modules outdated` now and then to see it.

`trug serve` watches `Trug.lock`, so checking out another version of it
rebuilds. Modules can never read it.
