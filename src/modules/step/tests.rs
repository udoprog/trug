use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;

fn temp(fs: &Filesystem, name: &str) -> PathBuf {
    crate::testing::temp(fs, name)
}

/// Reads `a.txt` and writes it to `out.txt`, or `missing` when the read fails.
fn copier() -> Vec<u8> {
    wat::parse_str(
        r#"(module
  (import "trug" "read" (func $read (param i32 i32) (result i64)))
  (import "trug" "write" (func $write (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 65536))
  (func (export "trug_abi") (result i32) (i32.const 0x10000))
  (func (export "trug_alloc") (param $len i32) (result i32)
    (local $p i32)
    (local.set $p (global.get $heap))
    (global.set $heap (i32.add (global.get $heap) (local.get $len)))
    (local.get $p))
  (func (export "trug_run") (param i32 i32) (result i32)
    (local $r i64)
    (local.set $r (call $read (i32.const 0) (i32.const 5)))
    (if (result i32) (i64.lt_s (local.get $r) (i64.const 0))
      (then (call $write (i32.const 8) (i32.const 7) (i32.const 16) (i32.const 7)))
      (else (call $write (i32.const 8) (i32.const 7)
        (i32.wrap_i64 (i64.shr_u (local.get $r) (i64.const 32)))
        (i32.wrap_i64 (local.get $r))))))
  (data (i32.const 0) "a.txt")
  (data (i32.const 8) "out.txt")
  (data (i32.const 16) "missing"))"#,
    )
    .unwrap()
}

fn grants(read: &[&str]) -> Grants {
    Grants {
        read: read.iter().map(|s| s.to_string()).collect(),
        env: Vec::new(),
    }
}

/// Looks `wasm` up in `cache` and runs it on a miss, as the step does.
fn run_cached(
    fs: &Filesystem,
    cache: &Cache,
    root: &Path,
    wasm: &[u8],
    grants: &Grants,
) -> (Vec<u8>, bool) {
    run_in(cache, Sandbox::new(fs, root, grants).unwrap(), wasm, grants)
}

fn run_in(cache: &Cache, sandbox: Sandbox, wasm: &[u8], grants: &Grants) -> (Vec<u8>, bool) {
    run_declared(cache, sandbox, wasm, grants, Abi::new(1, 0)).unwrap()
}

/// As [`run_in`], for a module whose metadata declares `abi`.
fn run_declared(
    cache: &Cache,
    sandbox: Sandbox,
    wasm: &[u8],
    grants: &Grants,
    abi: Abi,
) -> Result<(Vec<u8>, bool), module::Error> {
    let sandbox = Arc::new(sandbox);
    let key = cache_key(wasm, abi, b"{}", grants, &Limits::default());
    if let Some(outcome) = cache.lookup(&key, &sandbox) {
        return Ok((outcome.files["out.txt"].clone(), true));
    }
    let runtime = Runtime::new(None)?;
    let loaded = runtime.load("copier", wasm)?.declared(abi);
    let outcome = runtime.run(&loaded, &sandbox, b"{}")?;
    cache.store(&key, &outcome);
    Ok((outcome.files["out.txt"].clone(), false))
}

#[test]
fn cache_hits_until_an_observed_file_or_a_grant_changes() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "cache");
    let cache = Cache::new(fs, root.join("cache"));
    let project = root.join("project");
    fs.create_dir_all(&project).unwrap();
    fs.write(project.join("a.txt"), "one").unwrap();
    fs.write(project.join("b.txt"), "unrelated").unwrap();
    let wasm = copier();
    let granted = grants(&["a.txt"]);

    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &granted),
        (b"one".to_vec(), false)
    );
    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &granted),
        (b"one".to_vec(), true)
    );

    // A file the module never observed does not matter.
    fs.write(project.join("b.txt"), "changed").unwrap();
    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &granted),
        (b"one".to_vec(), true)
    );

    // The observed file changed: the trace no longer matches and the module runs again.
    fs.write(project.join("a.txt"), "two").unwrap();
    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &granted),
        (b"two".to_vec(), false)
    );
    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &granted),
        (b"two".to_vec(), true)
    );

    // Without the grant the read is denied: another key, so another run.
    let none = grants(&[]);
    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &none),
        (b"missing".to_vec(), false)
    );
    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &none),
        (b"missing".to_vec(), true)
    );
    // A denied read stays denied when the file changes, so the entry still holds.
    fs.write(project.join("a.txt"), "three").unwrap();
    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &none),
        (b"missing".to_vec(), true)
    );
}

#[test]
fn a_cached_run_does_not_hide_a_wrong_declared_abi() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "declared-abi");
    let cache = Cache::new(fs, root.join("cache"));
    let project = root.join("project");
    fs.create_dir_all(&project).unwrap();
    fs.write(project.join("a.txt"), "one").unwrap();
    let wasm = copier();
    let granted = grants(&["a.txt"]);
    let run = |abi| {
        let sandbox = Sandbox::new(fs, &project, &granted).unwrap();
        run_declared(&cache, sandbox, &wasm, &granted, abi)
    };
    assert_eq!(run(Abi::new(1, 0)).unwrap(), (b"one".to_vec(), false));
    assert_eq!(run(Abi::new(1, 0)).unwrap(), (b"one".to_vec(), true));
    let error = run(Abi::new(1, 1)).unwrap_err().to_string();
    assert!(error.contains("its metadata declares ABI 1.1"), "{error}");
}

#[test]
fn a_missing_file_that_appears_misses_the_cache() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "appears");
    let cache = Cache::new(fs, root.join("cache"));
    let project = root.join("project");
    fs.create_dir_all(&project).unwrap();
    let wasm = copier();
    let granted = grants(&["*.txt"]);
    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &granted),
        (b"missing".to_vec(), false)
    );
    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &granted),
        (b"missing".to_vec(), true)
    );
    fs.write(project.join("a.txt"), "new").unwrap();
    assert_eq!(
        run_cached(fs, &cache, &project, &wasm, &granted),
        (b"new".to_vec(), false)
    );
}

#[test]
fn keys_cover_what_a_run_depends_on() {
    let wasm = copier();
    let key = |abi, input: &[u8], read, limits| cache_key(&wasm, abi, input, &grants(read), limits);
    let abi = Abi::new(1, 0);
    let limits = Limits::default();
    let fewer = Limits {
        write_files: 1,
        ..limits
    };
    let base = key(abi, b"{}", &["a.txt"], &limits);
    assert_eq!(base, key(abi, b"{}", &["a.txt"], &limits));
    assert_ne!(base, key(Abi::new(1, 1), b"{}", &["a.txt"], &limits));
    assert_ne!(base, key(abi, b"{\"a\":1}", &["a.txt"], &limits));
    assert_ne!(base, key(abi, b"{}", &["b.txt"], &limits));
    assert_ne!(base, key(abi, b"{}", &["a.txt"], &fewer));
}

#[test]
fn watch_paths_are_observations_and_grant_prefixes() {
    let fs = &crate::testing::memory();
    let root = fs.canonicalize(temp(fs, "watch-paths")).unwrap();
    let trace = vec![
        Observation::Read {
            path: "a.txt".into(),
            answer: module::Answer::Error(-2),
        },
        Observation::Env {
            name: "X".into(),
            answer: module::Answer::Error(-1),
        },
    ];
    let sandbox = Sandbox::new(fs, &root, &grants(&["docs/**/*.md", "a.txt", "*.toml"])).unwrap();
    let watch = watch_paths(&trace, &sandbox);
    assert_eq!(watch, [root.clone(), root.join("a.txt"), root.join("docs")]);
}

#[test]
fn grant_paths_are_under_each_modules_root_before_any_run() {
    let fs = &crate::testing::memory();
    let base = temp(fs, "grant-paths");
    let project = base.join("site");
    fs.create_dir_all(project.join("content")).unwrap();
    fs.create_dir_all(base.join("manual")).unwrap();
    let modules: Vec<Module> = [
        "package = \"a\"\npath = \"a\"\nread = [\"content/**/*.md\"]",
        "package = \"b\"\npath = \"b\"\nroot = \"..\"\nread = [\"manual/*.md\", \"name.txt\"]",
        "package = \"c\"\npath = \"c\"\nroot = \"gone\"\nread = [\"x/*\"]",
    ]
    .iter()
    .map(|entry| toml::from_str(entry).unwrap())
    .collect();
    let base = fs.canonicalize(&base).unwrap();
    assert_eq!(
        grant_paths(fs, &modules, &project),
        [
            base.join("manual"),
            base.join("name.txt"),
            base.join("site/content"),
        ]
    );
}

/// Reads `a.txt`, then fails.
fn failing() -> Vec<u8> {
    wat::parse_str(
        r#"(module
  (import "trug" "read" (func $read (param i32 i32) (result i64)))
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 65536))
  (func (export "trug_abi") (result i32) (i32.const 0x10000))
  (func (export "trug_alloc") (param $len i32) (result i32)
    (local $p i32)
    (local.set $p (global.get $heap))
    (global.set $heap (i32.add (global.get $heap) (local.get $len)))
    (local.get $p))
  (func (export "trug_run") (param i32 i32) (result i32)
    (drop (call $read (i32.const 0) (i32.const 5)))
    (i32.const 1))
  (data (i32.const 0) "a.txt"))"#,
    )
    .unwrap()
}

#[test]
fn a_failed_run_returns_what_it_observed() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "failed-trace");
    let granted = grants(&["a.txt"]);
    let sandbox = Arc::new(Sandbox::new(fs, &root, &granted).unwrap());
    let runtime = Runtime::new(None).unwrap();
    let loaded = runtime.load("failing", &failing()).unwrap();
    let Err((error, trace)) = runtime.run_traced(&loaded, &sandbox, b"{}") else {
        panic!("the run should fail");
    };
    assert!(error.to_string().contains("failed"), "{error}");
    assert!(
        matches!(&trace[..], [Observation::Read { path, .. }] if path == "a.txt"),
        "{trace:?}"
    );
    assert_eq!(
        watch_paths(&trace, &sandbox),
        [sandbox.root().join("a.txt")]
    );
}

#[test]
fn output_dirs_stay_inside_dist() {
    let mut module: Module = toml::from_str("package = \"m\"\npath = \"m\"").unwrap();
    assert_eq!(output_dir(&module).unwrap(), PathBuf::new());
    module.dir = Some("./a/b".into());
    assert_eq!(output_dir(&module).unwrap(), PathBuf::from("a/b"));
    module.dir = Some("../a".into());
    assert!(output_dir(&module).is_err());
    module.dir = Some("/a".into());
    assert!(output_dir(&module).is_err());
}

/// A project at `repo/site` whose module reads `repo/a.txt` through `root = ".."`.
fn wider(fs: &Filesystem, name: &str) -> (PathBuf, PathBuf, Module) {
    let dir = temp(fs, name);
    let repo = dir.join("repo");
    let site = repo.join("site");
    fs.create_dir_all(&site).unwrap();
    let module: Module = toml::from_str("package = \"m\"\npath = \"m\"\nroot = \"..\"").unwrap();
    (dir, site, module)
}

#[test]
fn a_wider_root_reads_and_invalidates_outside_trug_toml() {
    let fs = &crate::testing::memory();
    let (dir, site, module) = wider(fs, "wider");
    let repo = site.parent().unwrap().to_owned();
    fs.write(repo.join("a.txt"), "outside").unwrap();
    let cache = Cache::new(fs, dir.join("cache"));
    let wasm = copier();
    let granted = grants(&["a.txt"]);
    let root = module_root(fs, &module, &site).unwrap();
    let open = || sandbox(fs, &root, &site, &granted, &[]).unwrap();
    assert_eq!(open().root(), fs.canonicalize(&repo).unwrap());

    assert_eq!(
        run_in(&cache, open(), &wasm, &granted),
        (b"outside".to_vec(), false)
    );
    assert_eq!(
        run_in(&cache, open(), &wasm, &granted),
        (b"outside".to_vec(), true)
    );
    // Editing the file outside `Trug.toml`'s directory misses the cache.
    fs.write(repo.join("a.txt"), "edited").unwrap();
    assert_eq!(
        run_in(&cache, open(), &wasm, &granted),
        (b"edited".to_vec(), false)
    );
    let watch = watch_paths(&[], &open());
    assert_eq!(watch, [fs.canonicalize(&repo).unwrap().join("a.txt")]);
}

#[cfg(unix)]
#[test]
fn a_wider_root_keeps_never_readable_paths() {
    let fs = &crate::testing::memory();
    let (dir, site, module) = wider(fs, "never");
    let repo = site.parent().unwrap().to_owned();
    let target = site.join("target");
    fs.create_dir_all(target.join("trug/modules")).unwrap();
    fs.write(target.join("trug/modules/Cargo.toml"), "x")
        .unwrap();
    fs.create_dir_all(site.join("dist")).unwrap();
    fs.write(site.join("dist/index.html"), "x").unwrap();
    fs.write(site.join("Trug.lock"), "x").unwrap();
    fs.write(site.join("ok.txt"), "x").unwrap();
    let wasm = copier();
    let root = module_root(fs, &module, &site).unwrap();
    let dist = site.join("dist");
    for path in [
        "site/Trug.lock",
        "site/target/trug/modules/Cargo.toml",
        "site/dist/index.html",
        "site/ok.txt",
    ] {
        // Put the file where the copier reads it: `a.txt` links to `path`.
        let link = repo.join("a.txt");
        let _ = fs.remove_file(&link);
        fs.symlink(repo.join(path), &link).unwrap();
        let granted = grants(&["a.txt", "site/**"]);
        let sandbox = sandbox(fs, &root, &site, &granted, &[&target, &dist]).unwrap();
        let cache = Cache::new(fs, dir.join("cache").join(path));
        let (out, _) = run_in(&cache, sandbox, &wasm, &granted);
        let expected: &[u8] = if path == "site/ok.txt" {
            b"x"
        } else {
            b"missing"
        };
        assert_eq!(out, expected, "{path}");
    }
}

#[test]
fn a_root_must_be_a_directory() {
    let fs = &crate::testing::memory();
    let (_, site, mut module) = wider(fs, "root");
    fs.write(site.join("file"), "").unwrap();
    for root in ["missing", "file"] {
        module.root = Some(root.into());
        let error = module_root(fs, &module, &site).unwrap_err().to_string();
        assert!(error.contains("m: root") && error.contains(root), "{error}");
    }
    module.root = None;
    assert_eq!(module_root(fs, &module, &site).unwrap(), site);
}

/// Reads `a.txt`, includes it as `inc/a.txt` and writes `done` to `out.txt` (ABI 1.1).
fn includer() -> Vec<u8> {
    wat::parse_str(
        r#"(module
  (import "trug" "read" (func $read (param i32 i32) (result i64)))
  (import "trug" "write" (func $write (param i32 i32 i32 i32) (result i32)))
  (import "trug" "include" (func $include (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 65536))
  (func (export "trug_abi") (result i32) (i32.const 0x10001))
  (func (export "trug_alloc") (param $len i32) (result i32)
    (local $p i32)
    (local.set $p (global.get $heap))
    (global.set $heap (i32.add (global.get $heap) (local.get $len)))
    (local.get $p))
  (func (export "trug_run") (param i32 i32) (result i32)
    (local $r i64)
    (local.set $r (call $read (i32.const 0) (i32.const 5)))
    (drop (call $include (i32.const 8) (i32.const 9)
      (i32.wrap_i64 (i64.shr_u (local.get $r) (i64.const 32)))
      (i32.wrap_i64 (local.get $r))))
    (call $write (i32.const 24) (i32.const 7) (i32.const 32) (i32.const 4)))
  (data (i32.const 0) "a.txt")
  (data (i32.const 8) "inc/a.txt")
  (data (i32.const 24) "out.txt")
  (data (i32.const 32) "done"))"#,
    )
    .unwrap()
}

#[test]
fn the_cache_replays_includes() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "include-cache");
    let cache = Cache::new(fs, root.join("cache"));
    let project = root.join("project");
    fs.create_dir_all(&project).unwrap();
    fs.write(project.join("a.txt"), "one").unwrap();
    let wasm = includer();
    let granted = grants(&["a.txt"]);
    let sandbox = Arc::new(Sandbox::new(fs, &project, &granted).unwrap());
    let key = cache_key(&wasm, Abi::new(1, 1), b"{}", &granted, &Limits::default());
    assert!(cache.lookup(&key, &sandbox).is_none());

    let runtime = Runtime::new(None).unwrap();
    let loaded = runtime.load("includer", &wasm).unwrap();
    let outcome = runtime.run(&loaded, &sandbox, b"{}").unwrap();
    assert_eq!(outcome.includes["inc/a.txt"], b"one");
    cache.store(&key, &outcome);

    let replayed = cache.lookup(&key, &sandbox).unwrap();
    assert_eq!(replayed.files, outcome.files);
    assert_eq!(replayed.includes, outcome.includes);

    // The included file's source changed: the trace misses and the module runs again.
    fs.write(project.join("a.txt"), "two").unwrap();
    assert!(cache.lookup(&key, &sandbox).is_none());
}
