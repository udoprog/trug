use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;

fn temp(fs: &Filesystem, name: &str) -> PathBuf {
    crate::testing::temp(fs, name)
}

fn file(fs: &Filesystem, root: &Path, rel: &str, contents: &str) {
    let path = root.join(rel);
    fs.create_dir_all(path.parent().unwrap()).unwrap();
    fs.write(path, contents).unwrap();
}

/// A test module: every call's result is logged, data at info level and
/// errors (from `last_error`) as warnings.
#[derive(Default)]
struct Wat {
    data: Vec<u8>,
    body: String,
    /// Imports `include`; the module then exports this ABI, 1.1 unless set.
    include: Option<Abi>,
    /// Imports `style`; the module then exports this ABI, 1.2 unless set.
    style: Option<Abi>,
}

impl Wat {
    fn str(&mut self, s: &str) -> (usize, usize) {
        let at = self.data.len();
        self.data.extend_from_slice(s.as_bytes());
        (at, s.len())
    }

    fn call(mut self, func: &str, arg: &str) -> Self {
        let (p, l) = self.str(arg);
        writeln!(
            self.body,
            "(call $echo (call ${func} (i32.const {p}) (i32.const {l})))"
        )
        .unwrap();
        self
    }

    fn write(mut self, path: &str, data: &str) -> Self {
        let (p, l) = self.str(path);
        let (d, dl) = self.str(data);
        writeln!(
            self.body,
            "(call $code (call $write (i32.const {p}) (i32.const {l}) (i32.const {d}) (i32.const {dl})))"
        )
        .unwrap();
        self
    }

    fn include(mut self, path: &str, data: &str) -> Self {
        let (p, l) = self.str(path);
        let (d, dl) = self.str(data);
        writeln!(
            self.body,
            "(call $code (call $include (i32.const {p}) (i32.const {l}) (i32.const {d}) (i32.const {dl})))"
        )
        .unwrap();
        self.include.get_or_insert(INCLUDE_ABI);
        self
    }

    /// Calls `style` with `source` and checks it returned `code`, trapping otherwise.
    fn style(mut self, source: &str, code: i32) -> Self {
        let (p, l) = self.str(source);
        writeln!(
            self.body,
            "(if (i32.ne (call $style (i32.const {p}) (i32.const {l})) (i32.const {code})) (then unreachable))"
        )
        .unwrap();
        self.style.get_or_insert(STYLE_ABI);
        self
    }

    fn raw(mut self, body: &str) -> Self {
        self.body.push_str(body);
        self
    }

    fn build(self) -> Vec<u8> {
        let data: String = self.data.iter().map(|b| format!("\\{b:02x}")).collect();
        let include = match self.include {
            Some(_) => {
                r#"(import "trug" "include" (func $include (param i32 i32 i32 i32) (result i32)))"#
            }
            None => "",
        };
        let style = match self.style {
            Some(_) => r#"(import "trug" "style" (func $style (param i32 i32) (result i32)))"#,
            None => "",
        };
        let abi = self
            .style
            .or(self.include)
            .unwrap_or(Abi::new(1, 0))
            .encode();
        let wat = format!(
            r#"(module
  (import "trug" "read" (func $read (param i32 i32) (result i64)))
  (import "trug" "list" (func $list (param i32 i32) (result i64)))
  (import "trug" "stat" (func $stat (param i32 i32) (result i64)))
  (import "trug" "env" (func $env (param i32 i32) (result i64)))
  (import "trug" "write" (func $write (param i32 i32 i32 i32) (result i32)))
  (import "trug" "log" (func $log (param i32 i32 i32)))
  (import "trug" "fail" (func $fail (param i32 i32)))
  (import "trug" "last_error" (func $last_error (result i64)))
  {include}
  {style}
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 65536))
  (func (export "trug_abi") (result i32) (i32.const {abi}))
  (func (export "trug_alloc") (param $len i32) (result i32)
    (local $p i32)
    (local.set $p (global.get $heap))
    (global.set $heap (i32.add (global.get $heap) (local.get $len)))
    (if (i32.gt_u (global.get $heap) (i32.mul (memory.size) (i32.const 65536)))
      (then (drop (memory.grow (i32.add (i32.shr_u (local.get $len) (i32.const 16)) (i32.const 1))))))
    (local.get $p))
  (func $show (param $r i64) (param $level i32)
    (call $log (local.get $level)
      (i32.wrap_i64 (i64.shr_u (local.get $r) (i64.const 32)))
      (i32.wrap_i64 (local.get $r))))
  (func $echo (param $r i64)
    (if (i64.lt_s (local.get $r) (i64.const 0))
      (then (call $show (call $last_error) (i32.const 1)))
      (else (call $show (local.get $r) (i32.const 0)))))
  (func $code (param $c i32)
    (if (i32.ne (local.get $c) (i32.const 0))
      (then (call $show (call $last_error) (i32.const 1)))))
  (func (export "trug_run") (param i32 i32) (result i32)
    {body}
    (i32.const 0))
  (data (i32.const 0) "{data}"))"#,
            body = self.body,
        );
        wat::parse_str(&wat).unwrap()
    }
}

fn sandbox(fs: &Filesystem, root: &Path, read: &[&str], env: &[&str]) -> Sandbox {
    let grants = Grants {
        read: read.iter().map(|s| s.to_string()).collect(),
        env: env.iter().map(|s| s.to_string()).collect(),
    };
    Sandbox::new(fs, root, &grants).unwrap()
}

fn run(sandbox: Sandbox, wat: Wat) -> Result<Outcome, Error> {
    let runtime = Runtime::new(None).unwrap();
    let loaded = runtime.load("test", &wat.build())?;
    runtime.run(&loaded, &Arc::new(sandbox), b"{}")
}

fn logs(outcome: &Outcome) -> Vec<(Level, &str)> {
    outcome.logs.iter().map(|(l, m)| (*l, m.as_str())).collect()
}

#[cfg(unix)]
fn info_owned(m: &str) -> (Level, String) {
    (Level::Info, m.to_owned())
}

fn info(m: &str) -> (Level, &str) {
    (Level::Info, m)
}

fn warn(outcome: &Outcome, index: usize, contains: &str) {
    let (level, message) = &outcome.logs[index];
    assert_eq!(*level, Level::Warning, "{message}");
    assert!(message.contains(contains), "{message:?} lacks {contains:?}");
}

fn answers(outcome: &Outcome) -> Vec<Answer> {
    outcome
        .trace
        .iter()
        .map(|o| match o {
            Observation::Read { answer, .. }
            | Observation::List { answer, .. }
            | Observation::Stat { answer, .. }
            | Observation::Env { answer, .. } => answer.clone(),
        })
        .collect()
}

#[test]
fn reads_granted_files() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "read");
    file(fs, &root, "a.txt", "hello");
    file(fs, &root, "docs/x.md", "doc");
    let wat = Wat::default()
        .call("read", "a.txt")
        .call("read", "docs/x.md");
    let out = run(sandbox(fs, &root, &["a.txt", "docs/*.md"], &[]), wat).unwrap();
    assert_eq!(logs(&out), [info("hello"), info("doc")]);
    assert_eq!(
        out.trace[0],
        Observation::Read {
            path: "a.txt".into(),
            answer: Answer::Sha256(sha256(b"hello")),
        }
    );
    assert!(out.denied.is_empty());
}

#[test]
fn denies_ungranted_and_missing() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "deny");
    file(fs, &root, "a.txt", "hello");
    file(fs, &root, "secret.txt", "no");
    let wat = Wat::default()
        .call("read", "secret.txt")
        .call("read", "missing.txt");
    let out = run(sandbox(fs, &root, &["a.txt", "missing.txt"], &[]), wat).unwrap();
    warn(&out, 0, "not covered by a read grant");
    warn(&out, 1, "does not exist");
    assert_eq!(
        answers(&out),
        [Answer::Error(DENIED), Answer::Error(NOT_FOUND)]
    );
    assert_eq!(
        out.denied,
        [Denial {
            path: Some("secret.txt".into()),
            message: "\"secret.txt\" is not covered by a read grant".into(),
            grant: Some(GrantKind::Read),
        }]
    );
}

#[test]
fn only_denials_of_what_exists_are_reportable() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "reportable");
    file(fs, &root, "secret.txt", "no");
    let wat = Wat::default()
        .call("list", "icons")
        .call("read", "secret.txt")
        .call("stat", "gone.txt")
        .call("env", "HOME")
        .call("read", "pkg:kit/a.svg");
    let open = || sandbox(fs, &root, &[], &[]);
    let out = run(open(), wat).unwrap();
    assert_eq!(answers(&out), vec![Answer::Error(DENIED); 5]);

    // An environment variable and an ungranted package can't be checked.
    let reported = open().reportable(&out.denied);
    assert_eq!(reported.len(), 3, "{reported:?}");
    assert!(reported[0].starts_with("\"secret.txt\""), "{reported:?}");
    assert!(reported[1].starts_with("$HOME"), "{reported:?}");
    assert!(reported[2].starts_with("\"pkg:kit/a.svg\""), "{reported:?}");

    crate::files::create_dir(fs, root.join("icons")).unwrap();
    let reported = open().reportable(&out.denied);
    assert_eq!(reported.len(), 4, "{reported:?}");
    assert!(reported[0].starts_with("\"icons\""), "{reported:?}");
}

#[cfg(unix)]
#[test]
fn a_denial_names_a_grant_only_when_one_would_help() {
    let fs = &crate::testing::memory();
    let base = temp(fs, "denial-hints");
    let root = base.join("root");
    file(fs, &base, "outside.txt", "x");
    file(fs, &base, "kit/secret.txt", "x");
    for path in ["secret.txt", "dist/a.txt", "dir/a.txt"] {
        file(fs, &root, path, "x");
    }
    fs.symlink(base.join("outside.txt"), root.join("out.txt"))
        .unwrap();
    fs.symlink(root.join("secret.txt"), root.join("in.txt"))
        .unwrap();
    let dirs = BTreeMap::from([("kit".to_owned(), base.join("kit"))]);

    let denied = |read: &[&str], func: &str, arg: &str| {
        let open = || {
            let mut sandbox = sandbox(fs, &root, read, &[]).with_packages(&dirs);
            sandbox.forbid(&root.join("dist"));
            sandbox
        };
        let out = run(open(), Wat::default().call(func, arg)).unwrap();
        assert_eq!(answers(&out), [Answer::Error(DENIED)], "{func} {arg}");
        open().reportable(&out.denied).concat()
    };

    const READ: &str = "; grant it with `read = [...]` in its [[module]]";
    const ENV: &str = "; grant it with `env = [...]` in its [[module]]";

    for (read, func, arg, expected) in [
        (
            &[][..],
            "read",
            "secret.txt",
            format!("\"secret.txt\" is not covered by a read grant{READ}"),
        ),
        (
            &[],
            "list",
            "dir",
            format!("\"dir\" is not covered by a read grant{READ}"),
        ),
        (
            &["in.txt"],
            "read",
            "in.txt",
            format!("\"in.txt\" links to \"secret.txt\", which no read grant covers{READ}"),
        ),
        (
            &["pkg:kit/*.svg"],
            "read",
            "pkg:kit/secret.txt",
            format!("\"pkg:kit/secret.txt\" is not covered by a read grant{READ}"),
        ),
        (
            &[],
            "env",
            "HOME",
            format!("$HOME is not covered by an env grant{ENV}"),
        ),
        // The message names the grant itself.
        (
            &[],
            "read",
            "pkg:kit/secret.txt",
            "\"pkg:kit/secret.txt\" is not covered by a read grant; \
             add one like `read = [\"pkg:kit/...\"]`"
                .to_owned(),
        ),
        // No grant helps.
        (
            &["**"],
            "read",
            "dist/a.txt",
            "\"dist/a.txt\" is never readable by modules".to_owned(),
        ),
        (
            &[],
            "read",
            "dist/a.txt",
            "\"dist/a.txt\" is never readable by modules".to_owned(),
        ),
        (
            &["**"],
            "read",
            "out.txt",
            "\"out.txt\" leads outside the project root".to_owned(),
        ),
    ] {
        assert_eq!(denied(read, func, arg), expected);
    }
}

#[test]
fn rejects_escaping_paths() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "escape");
    let wat = Wat::default()
        .call("read", "../x")
        .call("read", "/etc/passwd")
        .call("read", "a/./b")
        .call("read", "a\\b");
    let out = run(sandbox(fs, &root, &["**"], &[]), wat).unwrap();
    assert_eq!(answers(&out), vec![Answer::Error(INVALID_PATH); 4]);
}

#[cfg(unix)]
#[test]
fn symlinks_are_checked_where_they_lead() {
    let fs = &crate::testing::memory();
    let base = temp(fs, "symlink");
    let root = base.join("root");
    file(fs, &base, "outside.txt", "outside");
    file(fs, &root, "secret.txt", "secret");
    file(fs, &root, "ok.txt", "ok");
    fs.symlink(base.join("outside.txt"), root.join("out"))
        .unwrap();
    fs.symlink(root.join("secret.txt"), root.join("in"))
        .unwrap();
    fs.symlink(root.join("ok.txt"), root.join("good")).unwrap();
    let wat = Wat::default()
        .call("read", "out")
        .call("read", "in")
        .call("read", "good");
    let out = run(
        sandbox(fs, &root, &["out", "in", "good", "ok.txt"], &[]),
        wat,
    )
    .unwrap();
    warn(&out, 0, "outside the project root");
    warn(&out, 1, "no read grant covers");
    assert_eq!(out.logs[2], (Level::Info, "ok".into()));
}

#[test]
fn forbidden_paths_stay_unreadable() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "forbid");
    file(fs, &root, "Trug.lock", "lock");
    file(fs, &root, "dist/index.html", "dist");
    file(fs, &root, "a.txt", "a");
    let mut sandbox = sandbox(fs, &root, &["**"], &[]);
    sandbox.forbid(&root.join("dist"));
    let wat = Wat::default()
        .call("read", "Trug.lock")
        .call("read", "dist/index.html")
        .call("list", "");
    let out = run(sandbox, wat).unwrap();
    warn(&out, 0, "never readable");
    warn(&out, 1, "never readable");
    assert_eq!(
        out.logs[2],
        (Level::Info, r#"[{"name":"a.txt","kind":"file"}]"#.into())
    );
}

#[cfg(unix)]
#[test]
fn a_linked_never_readable_directory_is_not_listed() {
    let fs = &crate::testing::memory();
    let base = temp(fs, "forbid-link");
    let root = base.join("root");
    file(fs, &root, "a.txt", "a");
    file(fs, &base, "build/x.txt", "x");
    file(fs, &base, "other/y.txt", "y");
    fs.symlink(base.join("build"), root.join("target")).unwrap();
    fs.symlink(base.join("other"), root.join("other")).unwrap();
    let mut sandbox = sandbox(fs, &root, &["**"], &[]);
    sandbox.forbid(&root.join("target"));
    let out = run(sandbox, Wat::default().call("list", "")).unwrap();
    // A link which only leads outside the root is still listed.
    assert_eq!(
        out.logs[0].1,
        r#"[{"name":"a.txt","kind":"file"},{"name":"other","kind":"dir"}]"#
    );
}

/// Runs `f` on another thread and fails when it takes too long, so a call which blocks
/// forever is a failure and not a hang.
#[cfg(unix)]
fn returns<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || send.send(f()));
    receive
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the call panicked or blocked")
}

#[cfg(unix)]
#[test]
fn only_regular_files_are_read() {
    // A pipe is only made on this machine.
    let fs: &'static Filesystem = Box::leak(Box::new(terrarium::Real::new().into()));
    use std::os::unix::ffi::OsStrExt;

    let root = std::env::temp_dir().join(format!("trug-module-pipe-{}", std::process::id()));
    let _ = fs.remove_dir_all(&root);
    file(fs, &root, "docs/a/x.md", "x");
    file(fs, &root, "docs/b", "b");
    let open = {
        let root = root.clone();
        move || sandbox(fs, &root, &["docs/**"], &[])
    };
    let read = |path: &str| Wat::default().call("read", path);
    let before = run(open(), read("docs/b")).unwrap();
    assert_eq!(logs(&before), [info("b")]);

    fs.remove_file(root.join("docs/b")).unwrap();
    let pipe = std::ffi::CString::new(root.join("docs/b").as_os_str().as_bytes()).unwrap();
    // SAFETY: `pipe` is a nul-terminated string which outlives the call.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);

    let wat = read("docs/b").call("read", "docs/a").call("list", "docs");
    let run_open = open.clone();
    let out = returns(move || run(run_open(), wat)).unwrap();
    assert_eq!(
        answers(&out)[..2],
        [Answer::Error(INVALID_PATH), Answer::Error(INVALID_PATH)]
    );
    warn(&out, 0, "is not a regular file");
    warn(&out, 1, "is not a regular file");
    assert_eq!(
        out.logs[2].1,
        r#"[{"name":"a","kind":"dir"},{"name":"b","kind":"other"}]"#
    );

    let replays = move |trace: Vec<Observation>| {
        let sandbox = open();
        returns(move || sandbox.replay(&trace))
    };
    assert!(!replays(before.trace));
    assert!(replays(out.trace));
}

#[test]
fn a_recursive_glob_in_braces_leads_to_every_directory() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "braces");
    file(fs, &root, "docs/a/b/c/d/x.md", "x");
    for pattern in [
        "{**/*.md,**/*.txt}",
        "docs/{**/*.md,**/*.txt}",
        "docs/{**/*.md,*.txt}",
        "docs/{*.txt,**/*.md}",
        "docs/**/*.{md,txt}",
    ] {
        let wat = Wat::default()
            .call("list", "docs")
            .call("list", "docs/a/b")
            .call("list", "docs/a/b/c")
            .call("read", "docs/a/b/c/d/x.md");
        let out = run(sandbox(fs, &root, &[pattern], &[]), wat).unwrap();
        assert_eq!(
            logs(&out),
            [
                info(r#"[{"name":"a","kind":"dir"}]"#),
                info(r#"[{"name":"c","kind":"dir"}]"#),
                info(r#"[{"name":"d","kind":"dir"}]"#),
                info("x"),
            ],
            "{pattern}"
        );
    }
}

#[test]
fn lists_and_stats_what_grants_lead_to() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "list");
    file(fs, &root, "docs/a.md", "a");
    file(fs, &root, "docs/b.txt", "b");
    file(fs, &root, "docs/sub/c.md", "c");
    file(fs, &root, "other.txt", "o");
    let wat = Wat::default()
        .call("list", "")
        .call("list", "docs")
        .call("stat", "docs/sub/c.md")
        .call("stat", "docs")
        .call("stat", "docs/b.txt")
        .call("list", "docs/a.md");
    let out = run(sandbox(fs, &root, &["docs/**/*.md"], &[]), wat).unwrap();
    assert_eq!(out.logs[0].1, r#"[{"name":"docs","kind":"dir"}]"#);
    assert_eq!(
        out.logs[1].1,
        r#"[{"name":"a.md","kind":"file"},{"name":"sub","kind":"dir"}]"#
    );
    assert_eq!(out.logs[2].1, r#"{"kind":"file","len":1}"#);
    assert!(out.logs[3].1.starts_with(r#"{"kind":"dir""#));
    warn(&out, 4, "not covered");
    warn(&out, 5, "not a directory");
}

#[cfg(unix)]
#[test]
fn pkg_grants_read_a_package_of_the_graph() {
    let fs = &crate::testing::memory();
    let base = temp(fs, "pkg");
    let root = base.join("app");
    let kit = base.join("kit");
    file(fs, &root, "a.txt", "a");
    file(fs, &kit, "icons/x-mark.svg", "<svg/>");
    file(fs, &kit, "icons/sub/deep.svg", "deep");
    file(fs, &kit, "src/lib.rs", "secret");
    file(fs, &base, "other/icons/y.svg", "other");
    fs.symlink(kit.join("src/lib.rs"), kit.join("icons/link.svg"))
        .unwrap();
    fs.symlink(base.join("other/icons/y.svg"), kit.join("icons/out.svg"))
        .unwrap();
    let dirs = BTreeMap::from([("my-kit".to_owned(), kit.clone())]);
    let sandbox = sandbox(fs, &root, &["pkg:my_kit/icons/*.svg"], &[]).with_packages(&dirs);
    let wat = Wat::default()
        .call("read", "pkg:my-kit/icons/x-mark.svg")
        // Crate names normalize `_` to `-`, as Sass's `pkg:` does.
        .call("read", "pkg:my_kit/icons/x-mark.svg")
        .call("list", "pkg:my-kit/icons")
        .call("list", "pkg:my-kit")
        .call("stat", "pkg:my-kit/icons/x-mark.svg")
        .call("read", "pkg:my-kit/src/lib.rs")
        .call("read", "pkg:my-kit/icons/link.svg")
        .call("read", "pkg:my-kit/icons/out.svg")
        .call("read", "pkg:my-kit/../app/a.txt")
        .call("read", "pkg:other/icons/y.svg")
        .call("read", "a.txt");
    let out = run(sandbox, wat).unwrap();
    assert_eq!(out.logs[0], info_owned("<svg/>"));
    assert_eq!(out.logs[1], info_owned("<svg/>"));
    assert_eq!(
        out.logs[2].1,
        concat!(
            r#"[{"name":"link.svg","kind":"file"},{"name":"out.svg","kind":"file"},"#,
            r#"{"name":"x-mark.svg","kind":"file"}]"#
        )
    );
    assert_eq!(out.logs[3].1, r#"[{"name":"icons","kind":"dir"}]"#);
    assert_eq!(out.logs[4].1, r#"{"kind":"file","len":6}"#);
    warn(&out, 5, "not covered by a read grant");
    warn(&out, 6, "no read grant covers");
    warn(&out, 7, "leads outside package my-kit");
    assert_eq!(answers(&out)[8], Answer::Error(INVALID_PATH));
    warn(&out, 9, r#"add one like `read = ["pkg:other/..."]`"#);
    // A pkg: grant grants nothing under the root.
    warn(&out, 10, "not covered by a read grant");
}

#[test]
fn pkg_grant_on_a_package_the_graph_lacks_reads_as_not_found() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "pkg-absent");
    let sandbox = sandbox(fs, &root, &["pkg:kit/icons/*.svg"], &[]).with_packages(&BTreeMap::new());
    let wat = Wat::default()
        .call("list", "pkg:kit/icons")
        .call("read", "pkg:kit/icons/x.svg");
    let out = run(sandbox, wat).unwrap();
    warn(&out, 0, "the app's dependency graph has no package kit");
    assert_eq!(
        answers(&out),
        [Answer::Error(NOT_FOUND), Answer::Error(NOT_FOUND)]
    );
    assert!(out.denied.is_empty());
}

#[test]
fn pkg_grants_must_name_a_crate_and_a_glob() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "pkg-bad");
    for bad in ["pkg:", "pkg:kit", "pkg:kit/", "pkg:k/it/../x", "pkg:k!t/x"] {
        let grants = Grants {
            read: vec![bad.to_owned()],
            env: Vec::new(),
        };
        let error = Sandbox::new(fs, &root, &grants).err().unwrap();
        assert!(
            error.to_string().contains("pkg:<crate>/<glob>"),
            "{bad}: {error}"
        );
    }
}

#[test]
fn pkg_paths_replay_against_the_graph() {
    let fs = &crate::testing::memory();
    let base = temp(fs, "pkg-replay");
    let root = base.join("app");
    let kit = base.join("kit");
    fs.create_dir_all(&root).unwrap();
    file(fs, &kit, "icons/a.svg", "a");
    let dirs = BTreeMap::from([("kit".to_owned(), kit.clone())]);
    let make = |dirs: &BTreeMap<String, PathBuf>| {
        sandbox(fs, &root, &["pkg:kit/icons/*.svg"], &[]).with_packages(dirs)
    };
    let wat = Wat::default()
        .call("list", "pkg:kit/icons")
        .call("read", "pkg:kit/icons/a.svg");
    let out = run(make(&dirs), wat).unwrap();
    assert!(make(&dirs).replay(&out.trace));
    assert_eq!(
        make(&dirs).absolute("pkg:kit/icons/a.svg"),
        Some(fs.canonicalize(&kit).unwrap().join("icons/a.svg"))
    );
    assert_eq!(
        make(&dirs).grant_dirs(),
        [fs.canonicalize(&kit).unwrap().join("icons")]
    );
    // The package gated off: the trace no longer holds.
    assert!(!make(&BTreeMap::new()).replay(&out.trace));
    assert_eq!(make(&BTreeMap::new()).absolute("pkg:kit/icons/a.svg"), None);
    // A new icon in it changes the listing.
    file(fs, &kit, "icons/b.svg", "b");
    assert!(!make(&dirs).replay(&out.trace));
}

#[test]
fn env_needs_a_grant() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "env");
    let sandbox = sandbox(fs, &root, &[], &["SET", "UNSET"])
        .with_env_lookup(|name| (name == "SET" || name == "OTHER").then(|| "value".to_string()));
    let wat = Wat::default()
        .call("env", "SET")
        .call("env", "UNSET")
        .call("env", "OTHER");
    let out = run(sandbox, wat).unwrap();
    assert_eq!(out.logs[0], (Level::Info, "value".into()));
    warn(&out, 1, "is not set");
    warn(&out, 2, "not covered by an env grant");
    assert_eq!(
        answers(&out),
        [
            Answer::Sha256(sha256(b"value")),
            Answer::Error(NOT_FOUND),
            Answer::Error(DENIED)
        ]
    );
}

#[test]
fn writes_collect_outputs() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "write");
    let wat = Wat::default()
        .write("install.sh", "#!/bin/sh")
        .write("a/b.txt", "b")
        .write("../x", "x")
        .write("", "x");
    let out = run(sandbox(fs, &root, &[], &[]), wat).unwrap();
    assert_eq!(out.files.len(), 2);
    assert_eq!(out.files["install.sh"], b"#!/bin/sh");
    assert_eq!(out.files["a/b.txt"], b"b");
    warn(&out, 0, "invalid output path");
    warn(&out, 1, "invalid output path");
}

#[test]
fn includes_collect_apart_from_writes() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "include");
    let wat = Wat::default()
        .write("manual.json", "dist")
        .include("manual.json", "app")
        .include("a/b.json", "b")
        .include("../x", "x")
        .include("", "x");
    let out = run(sandbox(fs, &root, &[], &[]), wat).unwrap();
    assert_eq!(out.files.len(), 1);
    assert_eq!(out.files["manual.json"], b"dist");
    assert_eq!(out.includes.len(), 2);
    assert_eq!(out.includes["manual.json"], b"app");
    assert_eq!(out.includes["a/b.json"], b"b");
    warn(&out, 0, "inside the include dir");
    warn(&out, 1, "inside the include dir");
}

#[test]
fn including_a_path_twice_fails_the_run() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "include-twice");
    let wat = Wat::default().include("a.json", "1").include("a.json", "2");
    let error = run(sandbox(fs, &root, &[], &[]), wat).unwrap_err();
    assert!(
        matches!(&error, Error::Trap { message, .. } if message.contains("included \"a.json\" twice")),
        "{error}"
    );
}

#[test]
fn includes_share_the_write_quotas() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "include-quota");
    let limits = Limits {
        write_bytes: 4,
        write_files: 2,
        ..Limits::default()
    };
    let wat = Wat::default()
        .write("a", "12")
        .include("b", "123")
        .include("c", "1")
        .include("d", "1");
    let out = run(sandbox(fs, &root, &[], &[]).with_limits(limits), wat).unwrap();
    warn(&out, 0, "write quota");
    warn(&out, 1, "quota of 2 files");
    assert_eq!(out.files.len(), 1);
    assert_eq!(out.includes.len(), 1);
}

#[test]
fn include_needs_abi_1_1() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "include-abi");
    let mut wat = Wat::default().include("a.json", "1");
    wat.include = Some(Abi::new(1, 0));
    let error = run(sandbox(fs, &root, &[], &[]), wat).unwrap_err();
    assert_eq!(
        error.to_string(),
        "module test: imports `trug::include`, added in module ABI 1.1, but declares ABI 1.0; \
         declare abi = \"1.1\" or newer"
    );
}

#[test]
fn writing_a_path_twice_fails_the_run() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "twice");
    let wat = Wat::default().write("a.txt", "1").write("a.txt", "2");
    let error = run(sandbox(fs, &root, &[], &[]), wat).unwrap_err();
    assert!(
        matches!(&error, Error::Trap { message, .. } if message.contains("twice")),
        "{error}"
    );
}

#[test]
fn quotas() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "quota");
    file(fs, &root, "big.txt", "0123456789");
    file(fs, &root, "small.txt", "01234");
    let limits = Limits {
        read_bytes: 12,
        write_bytes: 4,
        write_files: 2,
        ..Limits::default()
    };
    let wat = Wat::default()
        .call("read", "big.txt")
        .call("read", "small.txt")
        .write("a", "12")
        .write("b", "123")
        .write("c", "1")
        .write("d", "1");
    let out = run(sandbox(fs, &root, &["*.txt"], &[]).with_limits(limits), wat).unwrap();
    assert_eq!(out.logs[0], (Level::Info, "0123456789".into()));
    warn(&out, 1, "read quota");
    warn(&out, 2, "write quota");
    warn(&out, 3, "quota of 2 files");
    assert_eq!(answers(&out)[1], Answer::Error(QUOTA));
    assert_eq!(out.files.len(), 2);
}

#[test]
fn runs_out_of_fuel() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "fuel");
    let limits = Limits {
        fuel: 10_000,
        ..Limits::default()
    };
    let wat = Wat::default().raw("(loop $l (br $l))");
    let error = run(sandbox(fs, &root, &[], &[]).with_limits(limits), wat).unwrap_err();
    assert!(error.to_string().contains("out of fuel"), "{error}");
}

#[test]
fn memory_is_limited() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "memory");
    let limits = Limits {
        memory: 4 * 65536,
        ..Limits::default()
    };
    let wat = Wat::default().raw("(drop (memory.grow (i32.const 16)))");
    let error = run(sandbox(fs, &root, &[], &[]).with_limits(limits), wat).unwrap_err();
    assert!(matches!(error, Error::Trap { .. }), "{error}");
}

/// Runs a module with `tables` whose `trug_run` has `body`.
fn run_tables(tables: &str, body: &str) -> Result<Outcome, Error> {
    let fs = &crate::testing::memory();
    let wat = format!(
        r#"(module
  (memory (export "memory") 1)
  {tables}
  (func (export "trug_abi") (result i32) (i32.const 0x10000))
  (func (export "trug_alloc") (param i32) (result i32) (i32.const 0))
  (func (export "trug_run") (param i32 i32) (result i32) {body} (i32.const 0)))"#
    );
    let runtime = Runtime::new(None).unwrap();
    let loaded = runtime.load("test", &wat::parse_str(&wat).unwrap())?;
    let root = temp(fs, "tables");
    runtime.run(&loaded, &Arc::new(sandbox(fs, &root, &[], &[])), b"{}")
}

#[test]
fn tables_are_limited() {
    let grow = |by: usize| format!("(drop (table.grow $t (ref.null func) (i32.const {by})))");
    let table = "(table $t 1 funcref)";
    run_tables(table, &grow(TABLE_ELEMENTS - 1)).unwrap();
    let error = run_tables(table, &grow(TABLE_ELEMENTS)).unwrap_err();
    assert!(
        matches!(&error, Error::Trap { message, .. } if message.contains("growing table")),
        "{error}"
    );
    let error = run_tables("(table 100001 funcref)", "").unwrap_err();
    assert!(matches!(error, Error::Trap { .. }), "{error}");

    run_tables(&"(table 1 funcref)".repeat(4), "").unwrap();
    let error = run_tables(&"(table 1 funcref)".repeat(5), "").unwrap_err();
    assert_eq!(
        error.to_string(),
        "module test: defines 5 tables; a module may have at most 4"
    );
}

#[test]
fn a_second_memory_is_refused() {
    let error = run_tables("(memory 1)", "").unwrap_err();
    assert_eq!(
        error.to_string(),
        "module test: defines 2 memories; a module may have one"
    );
}

/// Runs `body` 1000 times with 1280 bytes of text quota, then `after`.
fn run_text(body: &str, after: &str) -> Result<Outcome, Error> {
    let fs = &crate::testing::memory();
    let limits = Limits {
        text_bytes: 1280,
        ..Limits::default()
    };
    let wat = Wat::default().raw(&format!(
        "(local.set 0 (i32.const 0))
         (loop $l {body}
           (local.set 0 (i32.add (local.get 0) (i32.const 1)))
           (br_if $l (i32.lt_u (local.get 0) (i32.const 1000))))
         {after}"
    ));
    run(
        sandbox(fs, &temp(fs, "text"), &[], &[]).with_limits(limits),
        wat,
    )
}

#[test]
fn messages_and_paths_share_a_quota() {
    const EXCEEDED: &str = "exceed the quota of 1280 bytes";

    for body in [
        "(call $log (i32.const 0) (i32.const 0) (i32.const 1))",
        "(call $log (i32.const 0) (i32.const 0) (i32.const 0))",
        "(call $fail (i32.const 0) (i32.const 1))",
        // The paths use it up, and the message has nothing left.
        "(drop (call $read (i32.const 0) (i32.const 64)))
         (call $log (i32.const 0) (i32.const 0) (i32.const 0))",
    ] {
        let error = run_text(body, "").unwrap_err();
        assert!(
            matches!(&error, Error::Trap { message, .. } if message.contains(EXCEEDED)),
            "{body}: {error}"
        );
    }

    // Each call counts 64 bytes besides its path.
    for call in ["read", "list", "stat", "env"] {
        for (len, calls) in [(64, 10), (0, 20)] {
            let body = format!("(drop (call ${call} (i32.const 0) (i32.const {len})))");
            let after = format!(
                "(if (i64.ne (call ${call} (i32.const 0) (i32.const {len})) (i64.const {QUOTA}))
                   (then unreachable))"
            );
            let out = run_text(&body, &after).unwrap();
            assert_eq!(out.trace.len(), calls, "{call} {len}");
            assert!(out.denied.len() <= calls, "{call} {len}");
        }
    }

    let write = "(call $write (i32.const 0) (i32.const 64) (i32.const 0) (i32.const 0))";
    let after = format!("(if (i32.ne {write} (i32.const {QUOTA})) (then unreachable))");
    run_text(&format!("(drop {write})"), &after).unwrap();
}

#[test]
fn reports_failure_message() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "fail");
    let mut wat = Wat::default();
    let (p, l) = wat.str("no config");
    let wat = wat.raw(&format!(
        "(call $fail (i32.const {p}) (i32.const {l})) (return (i32.const 1))"
    ));
    let error = run(sandbox(fs, &root, &[], &[]), wat).unwrap_err();
    assert_eq!(error.to_string(), "module test failed: no config");
}

fn load(wat: &str) -> Result<Loaded, Error> {
    Runtime::new(None)
        .unwrap()
        .load("m", &wat::parse_str(wat).unwrap())
}

const EXPORTS_OK: &str = r#"(memory (export "memory") 1)
  (func (export "trug_abi") (result i32) (i32.const 0x10000))
  (func (export "trug_alloc") (param i32) (result i32) (i32.const 0))
  (func (export "trug_run") (param i32 i32) (result i32) (i32.const 0))"#;

#[test]
fn rejects_unknown_imports() {
    let error = load(&format!(
        r#"(module (import "trug" "spawn" (func (param i32))) {EXPORTS_OK})"#
    ))
    .err()
    .unwrap();
    assert_eq!(
        error.to_string(),
        "module m: imports unknown function `trug::spawn`"
    );
    let error = load(&format!(
        r#"(module (import "wasi_snapshot_preview1" "fd_write" (func)) {EXPORTS_OK})"#
    ))
    .err()
    .unwrap();
    assert!(
        error
            .to_string()
            .contains("wasi_snapshot_preview1::fd_write")
    );
    let error = load(&format!(
        r#"(module (import "trug" "read" (func (param i32) (result i64))) {EXPORTS_OK})"#
    ))
    .err()
    .unwrap();
    assert!(error.to_string().contains("wrong type"), "{error}");
}

#[test]
fn checks_exports_and_abi() {
    assert!(load(&format!("(module {EXPORTS_OK})")).is_ok());
    let error = load(r#"(module (memory (export "memory") 1))"#)
        .err()
        .unwrap();
    assert!(error.to_string().contains("does not export `trug_abi`"));
    let error = Runtime::new(None)
        .unwrap()
        .load("m", b"\0asm\x0d\0\x01\0")
        .err()
        .unwrap();
    assert!(error.to_string().contains("component"));
    let error = Runtime::new(None)
        .unwrap()
        .load("m", b"nope")
        .err()
        .unwrap();
    assert!(error.to_string().contains("not a wasm module"));
}

/// Runs a module whose `trug_abi` returns `abi`, declared as `declared`.
fn run_abi(abi: Abi, declared: Option<Abi>) -> Result<Outcome, Error> {
    let fs = &crate::testing::memory();
    let runtime = Runtime::new(None).unwrap();
    let wasm = wat::parse_str(format!(
        "(module {})",
        EXPORTS_OK.replace(
            "(i32.const 0x10000))",
            &format!("(i32.const {}))", abi.encode())
        )
    ))
    .unwrap();
    let mut loaded = runtime.load("m", &wasm).unwrap();
    if let Some(declared) = declared {
        loaded = loaded.declared(declared);
    }
    let sandbox = Arc::new(sandbox(fs, &temp(fs, "abi"), &[], &[]));
    runtime.run(&loaded, &sandbox, b"{}")
}

#[test]
fn abi_versions() {
    assert_eq!(Abi::new(2, 1).encode(), 0x20001);
    assert_eq!(Abi::decode(0x20001), Abi::new(2, 1));
    assert_eq!(
        Abi::decode(Abi::new(65535, 65535).encode()),
        Abi::new(65535, 65535)
    );
    assert_eq!(Abi::parse("2.0"), Some(Abi::new(2, 0)));
    assert_eq!(Abi::parse("10.12"), Some(Abi::new(10, 12)));
    for bad in [
        "2", "2.", ".1", "2.0.1", "2.x", "+2.0", "2.-1", "70000.0", "",
    ] {
        assert_eq!(Abi::parse(bad), None, "{bad}");
    }
    assert_eq!(Abi::new(2, 3).to_string(), "2.3");

    let host = Abi::new(2, 1);
    assert!(Abi::new(2, 0).check(host).is_ok());
    assert!(Abi::new(2, 1).check(host).is_ok());
    assert_eq!(
        Abi::new(2, 2).check(host).unwrap_err(),
        "built for module ABI 2.2, but this trug speaks ABI 2.1; the module is newer, upgrade trug"
    );
    assert_eq!(
        Abi::new(3, 0).check(host).unwrap_err(),
        "built for module ABI 3.0, but this trug speaks ABI 2.1; the module is newer, upgrade trug"
    );
    assert_eq!(
        Abi::new(1, 9).check(host).unwrap_err(),
        "built for module ABI 1.9, but this trug speaks ABI 2.1; \
         the module is older, rebuild it against the current trug-module"
    );
}

#[test]
fn checks_the_exported_abi() {
    run_abi(ABI, None).unwrap();
    run_abi(ABI, Some(ABI)).unwrap();
    if let Some(minor) = ABI.minor.checked_sub(1) {
        let older = Abi::new(ABI.major, minor);
        run_abi(older, Some(older)).unwrap();
    }

    let newer = Abi::new(ABI.major, ABI.minor + 1);
    let error = run_abi(newer, Some(newer)).unwrap_err().to_string();
    assert!(
        error.starts_with(&format!("module m: built for module ABI {newer},")),
        "{error}"
    );
    assert!(
        error.ends_with("the module is newer, upgrade trug"),
        "{error}"
    );

    let error = run_abi(Abi::new(ABI.major + 1, 0), None)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("the module is newer, upgrade trug"),
        "{error}"
    );
    let error = run_abi(Abi::new(ABI.major - 1, 0), None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("the module is older, rebuild it"), "{error}");
    // An integer `2`, as the pre-`major.minor` ABI exported, reads as 0.2.
    let error = run_abi(Abi::decode(2), None).unwrap_err().to_string();
    assert!(error.contains("built for module ABI 0.2"), "{error}");

    let error = run_abi(ABI, Some(Abi::new(ABI.major, ABI.minor + 1)))
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        format!(
            "module m: exports module ABI {ABI} from `trug_abi`, but its metadata declares ABI {}.{}",
            ABI.major,
            ABI.minor + 1
        )
    );
}

#[test]
fn caches_compiled_code() {
    let fs = &crate::testing::memory();
    let cache = temp(fs, "cache");
    let wasm = wat::parse_str(format!("(module {EXPORTS_OK})")).unwrap();
    let runtime = Runtime::new(Some((fs.clone(), cache.clone()))).unwrap();
    let first = runtime.load("m", &wasm).unwrap();
    let cached = cache.join(format!("{}.cwasm", first.sha256()));
    assert!(fs.is_file(&cached));
    let runtime = Runtime::new(Some((fs.clone(), cache.clone()))).unwrap();
    let second = runtime.load("m", &wasm).unwrap();
    let sandbox = Arc::new(sandbox(fs, &temp(fs, "cache-run"), &[], &[]));
    runtime.run(&second, &sandbox, b"{}").unwrap();
}

#[test]
fn input_is_json_with_toml_config() {
    let config: toml::Table = toml::from_str(
        r#"
        s = "x\"y"
        n = -3
        f = 1.5
        nan = nan
        b = true
        d = 1979-05-27T07:32:00Z
        list = [1, "two", [3]]
        t = { k = "v" }
        "#,
    )
    .unwrap();
    let package = Package {
        name: "app".into(),
        version: "0.1.0".into(),
        repository: None,
    };
    let input = Input {
        config: ModuleConfig(&config),
        package: Some(&package),
        release: true,
        dir: ".",
        packages: &BTreeMap::new(),
    };
    assert_eq!(
        String::from_utf8(input.to_vec()).unwrap(),
        concat!(
            r#"{"config":{"b":true,"d":"1979-05-27T07:32:00Z","f":1.5,"list":[1,"two",[3]],"#,
            r#""n":-3,"nan":null,"s":"x\"y","t":{"k":"v"}},"#,
            r#""package":{"name":"app","version":"0.1.0","repository":null},"release":true,"dir":".","packages":{}}"#
        )
    );
    let empty = toml::Table::new();
    let packages = BTreeMap::from([(
        "kit".to_owned(),
        Dependency {
            version: "0.2.0".into(),
            metadata: JsonValue(serde_json::json!({"icons": "icons", "n": 1, "x": [true, null]})),
        },
    )]);
    let input = Input {
        config: ModuleConfig(&empty),
        package: None,
        release: false,
        dir: "static/x",
        packages: &packages,
    };
    assert_eq!(
        String::from_utf8(input.to_vec()).unwrap(),
        concat!(
            r#"{"config":{},"package":null,"release":false,"dir":"static/x","#,
            r#""packages":{"kit":{"version":"0.2.0","metadata":{"icons":"icons","n":1,"x":[true,null]}}}}"#
        )
    );
}

#[test]
fn style_sets_the_section_once() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "style");
    let wat = Wat::default()
        .style("pub(crate) enum Icon {}", 0)
        .style("pub(crate) enum Other {}", -3)
        .raw("(call $code (i32.const 1))");
    let out = run(sandbox(fs, &root, &[], &[]), wat).unwrap();
    assert_eq!(out.style.as_deref(), Some("pub(crate) enum Icon {}"));
    warn(&out, 0, "one style section per run");
}

#[test]
fn style_rejects_non_utf8() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "style-utf8");
    let mut wat = Wat::default();
    wat.data.extend_from_slice(&[0xff, 0xfe]);
    wat.style = Some(STYLE_ABI);
    let wat = wat
        .raw("(if (i32.ne (call $style (i32.const 0) (i32.const 2)) (i32.const -3)) (then unreachable))\n");
    let out = run(sandbox(fs, &root, &[], &[]), wat).unwrap();
    assert_eq!(out.style, None);
}

#[test]
fn style_shares_the_write_quota() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "style-quota");
    let limits = Limits {
        write_bytes: 4,
        ..Limits::default()
    };
    let wat = Wat::default()
        .write("a", "12")
        .style("abc", -4)
        .style("ab", 0);
    let out = run(sandbox(fs, &root, &[], &[]).with_limits(limits), wat).unwrap();
    assert_eq!(out.style.as_deref(), Some("ab"));
}

#[test]
fn style_needs_abi_1_2() {
    let fs = &crate::testing::memory();
    let root = temp(fs, "style-abi");
    let mut wat = Wat::default().style("x", 0);
    wat.style = Some(Abi::new(1, 1));
    let error = run(sandbox(fs, &root, &[], &[]), wat).unwrap_err();
    assert_eq!(
        error.to_string(),
        "module test: imports `trug::style`, added in module ABI 1.2, but declares ABI 1.1; \
         declare abi = \"1.2\" or newer"
    );
}
