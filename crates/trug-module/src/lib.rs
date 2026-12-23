//! [<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
//! [<img alt="crates.io" src="https://img.shields.io/crates/v/trug-module.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug-module)
//! [<img alt="site" src="https://img.shields.io/badge/site-trug--module-e78ac3?style=for-the-badge" height="20">](https://udoprog.github.io/trug/)
//! [<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug--module-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug-module)
//!
//! Write [trug](https://crates.io/crates/trug) build modules.
//!
//! A module is a `cdylib` built for `wasm32-unknown-unknown` that trug runs in
//! a sandbox during a build. It sees the project only through a [`Context`],
//! which checks every call against the grants in `Trug.toml`, adds files to
//! `dist` with [`Context::write`], and hands files to the app's own build with
//! [`Context::include`].
//!
//! ```no_run
//! use trug_module::musli::Decode;
//!
//! #[derive(Decode)]
//! #[musli(crate = trug_module::musli)]
//! struct Config {
//!     #[musli(default)]
//!     out: Option<String>,
//! }
//!
//! fn run(input: trug_module::Input, ctx: &mut trug_module::Context) -> Result<(), String> {
//!     let config: Config = input.config()?;
//!     let readme = ctx.read_to_string("README.md")?;
//!     ctx.write(config.out.as_deref().unwrap_or("readme.txt"), readme)?;
//!     Ok(())
//! }
//!
//! trug_module::export!(run);
//! ```
//!
//! Structured data crosses the ABI as JSON, encoded and decoded with
//! [`musli::json`]. A module's own types derive [`musli::Decode`]; the
//! re-exported [`musli`] needs `#[musli(crate = trug_module::musli)]`, or the
//! module can depend on `musli` itself. Fields are matched by name, and an
//! optional field needs `#[musli(default)]`. A config key the struct has no
//! field for fails [`Input::config`], so a misspelt key is not ignored;
//! [`Input::config_lenient`] skips it instead.
//!
//! The module crate opts in with `crate-type = ["cdylib", "rlib"]` and:
//!
//! ```toml
//! [package.metadata.trug.module]
//! abi = "1.2"
//! ```
//!
//! The `abi` is the module ABI version, `major.minor`, and must equal what the
//! module's `trug_abi` export returns. [`export!`] exports [`ABI`], the newest
//! version this crate speaks; a module that needs no newer minor than an older
//! trug speaks may declare that one instead, with `export!(run, abi = (1, 0))`,
//! so that trug loads it too. A trug speaking `H.h` loads a module built for
//! `M.m` when `M == H` and `m <= h`.
//!
//! | ABI | adds |
//! |---|---|
//! | `1.0` | `read`, `list`, `stat`, `env`, `write`, `info`, `warn` |
//! | `1.1` | [`Context::include`]; a module that calls it declares `abi = "1.1"` |
//! | `1.2` | [`Context::style_section`], [`Input::dir`], and `pkg:<crate>/<path>` reads with [`Input::packages`]; a module that calls `style_section` declares `abi = "1.2"` |

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;

use musli::alloc::Global;
use musli::mode::Text;
use musli::value::Value;
use musli::{Decode, DecodeOwned};

pub use musli;

/// The newest module ABI version this crate implements.
pub const ABI: Abi = Abi::new(1, 2);

/// A module ABI version, `major.minor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Abi {
    pub major: u16,
    pub minor: u16,
}

impl Abi {
    pub const fn new(major: u16, minor: u16) -> Self {
        Self { major, minor }
    }

    /// The `trug_abi` export's value: `(major << 16) | minor`.
    pub const fn encode(self) -> i32 {
        ((self.major as u32) << 16 | self.minor as u32) as i32
    }

    /// Whether this crate can build a module for `self`: the same major as
    /// [`ABI`] and no newer minor.
    pub const fn is_supported(self) -> bool {
        // Same major, so comparing the encodings compares the minors.
        self.major == ABI.major && self.encode() <= ABI.encode()
    }
}

impl fmt::Display for Abi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

const DENIED: i64 = -1;
const NOT_FOUND: i64 = -2;
const INVALID_PATH: i64 = -3;
const QUOTA: i64 = -4;

/// What trug passes to a module's run function.
#[derive(Debug, Clone, Decode)]
pub struct Input {
    /// The `config` table of the module's `[[module]]` entry, kept undecoded
    /// until [`Input::config`] gives it a type.
    #[musli(default)]
    config: Value,
    /// The app's root package, or `None` for a build without a Rust app.
    #[musli(default)]
    pub package: Option<Package>,
    /// Whether this is a `--release` build.
    #[musli(default)]
    pub release: bool,
    /// The `[[module]]` entry's `dir` inside `dist`, `/`-separated: `.` for
    /// the root. What [`Context::write`] paths are relative to, so a module
    /// that hands out URLs of its files prefixes them with it. Sent from ABI
    /// 1.2; an older trug leaves it `.`.
    #[musli(default = default_dir)]
    pub dir: String,
    /// The crates of the app's dependency graph that the entry's `pkg:` read
    /// grants name or that have a `[package.metadata.trug]` table, by crate
    /// name with `_` written `-`. A crate the graph lacks, such as an optional
    /// dependency turned off, is absent, and the `pkg:` paths of a granted one
    /// read as [`Error::NotFound`]. Reading a crate's files still needs a
    /// grant. Sent from ABI 1.2.
    #[musli(default)]
    pub packages: BTreeMap<String, Dependency>,
}

/// A crate of the app's dependency graph. Its files, once a
/// `pkg:<crate>/...` read grant covers them, are read with [`Context::read`] and the like at
/// `pkg:<crate>/<path>`, relative to the directory of its `Cargo.toml`.
#[derive(Debug, Clone, Decode)]
pub struct Dependency {
    pub version: String,
    /// Its `[package.metadata.trug]` table, kept undecoded until
    /// [`Dependency::metadata`] gives it a type.
    #[musli(default)]
    metadata: Value,
}

impl Dependency {
    /// Decodes the crate's `[package.metadata.trug]` table as `T`, skipping
    /// keys `T` has no field for (the table is shared by trug and every
    /// module). A crate without one decodes as an empty table.
    pub fn metadata<'de, T>(&'de self) -> Result<T, Error>
    where
        T: Decode<'de, Text, Global>,
    {
        let fields = Fields::default();
        let decoded = if self.metadata.as_map().is_none() {
            musli::json::Encoding::new().from_slice_with(&fields, b"{}")
        } else {
            musli::value::decode_text_with(&fields, &self.metadata)
        };
        decoded.map_err(|e| Error::Other(format!("bad [package.metadata.trug]: {e}")))
    }
}

fn default_dir() -> String {
    ".".to_owned()
}

impl Input {
    /// Decodes the `config` table of the module's `[[module]]` entry as `T`.
    ///
    /// An entry without `config` decodes as an empty table. When `T` is a
    /// struct, a key it has no field for fails with an error naming it, so a
    /// misspelt key is not silently ignored; [`Input::config_lenient`] skips
    /// such keys instead.
    pub fn config<'de, T>(&'de self) -> Result<T, Error>
    where
        T: Decode<'de, Text, Global>,
    {
        let fields = Fields::default();
        let value = self.decode(&fields)?;

        if fields.entered.get() {
            let seen = fields.seen.borrow();
            let unknown = self
                .config
                .as_map()
                .unwrap_or_default()
                .iter()
                .filter_map(|(key, _)| key.as_str())
                .filter(|key| !seen.iter().any(|seen| seen == key))
                .map(|key| format!("`{key}`"))
                .collect::<Vec<_>>();

            if !unknown.is_empty() {
                let s = if unknown.len() == 1 { "" } else { "s" };
                return Err(Error::Other(format!(
                    "bad config: unknown key{s} {}",
                    unknown.join(", ")
                )));
            }
        }

        Ok(value)
    }

    /// Decodes the `config` table like [`Input::config`], skipping keys `T`
    /// has no field for.
    pub fn config_lenient<'de, T>(&'de self) -> Result<T, Error>
    where
        T: Decode<'de, Text, Global>,
    {
        self.decode(&Fields::default())
    }

    fn decode<'de, T>(&'de self, fields: &Fields) -> Result<T, Error>
    where
        T: Decode<'de, Text, Global>,
    {
        let decoded = if self.config.is_empty() {
            musli::json::Encoding::new().from_slice_with(fields, b"{}")
        } else {
            musli::value::decode_text_with(fields, &self.config)
        };
        decoded.map_err(|e| Error::Other(format!("bad config: {e}")))
    }
}

/// A decoding context that records the fields decoded into the outermost
/// struct, which is what [`Input::config`] checks the config's keys against.
#[derive(Default)]
struct Fields {
    /// Structs entered and not yet left.
    depth: Cell<usize>,
    /// Maps, sequences and the like entered and not yet left.
    nesting: Cell<usize>,
    /// Whether an outermost struct was entered.
    entered: Cell<bool>,
    seen: RefCell<Vec<String>>,
}

/// As deep as [`musli`]'s default context lets input nest.
const NESTING_LIMIT: usize = 128;

impl musli::Context for &Fields {
    type Error = String;
    type Mark = ();
    type Allocator = Global;

    fn clear(self) {}

    fn advance(self, _: usize) {}

    fn mark(self) -> Self::Mark {}

    fn restore(self, _: &Self::Mark) {}

    fn alloc(self) -> Self::Allocator {
        Global::new()
    }

    fn custom<E>(self, error: E) -> Self::Error
    where
        E: 'static + Send + Sync + std::error::Error,
    {
        error.to_string()
    }

    fn message<M>(self, message: M) -> Self::Error
    where
        M: fmt::Display,
    {
        message.to_string()
    }

    fn enter_nesting(self) -> Result<(), Self::Error> {
        let nesting = self.nesting.get();

        if nesting >= NESTING_LIMIT {
            return Err(format!("nested deeper than {NESTING_LIMIT} levels"));
        }

        self.nesting.set(nesting.saturating_add(1));
        Ok(())
    }

    fn leave_nesting(self) {
        self.nesting.set(self.nesting.get().saturating_sub(1));
    }

    fn enter_struct(self, _: &'static str) {
        let depth = self.depth.get();

        if depth == 0 {
            self.entered.set(true);
        }

        self.depth.set(depth.saturating_add(1));
    }

    fn leave_struct(self) {
        self.depth.set(self.depth.get().saturating_sub(1));
    }

    fn enter_named_field<F>(self, _: &'static str, field: F)
    where
        F: fmt::Display,
    {
        if self.depth.get() == 1 {
            self.seen.borrow_mut().push(field.to_string());
        }
    }
}

#[derive(Debug, Clone, Decode)]
pub struct Package {
    pub name: String,
    pub version: String,
    #[musli(default)]
    pub repository: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode)]
#[musli(name_all = "snake_case")]
pub enum Kind {
    File,
    Dir,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Decode)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode)]
pub struct Stat {
    pub kind: Kind,
    pub len: u64,
}

/// A failed context call, with the host's message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No grant in `Trug.toml` covers the path or variable.
    Denied(String),
    NotFound(String),
    InvalidPath(String),
    /// A quota is used up: bytes read or written, files written, or the bytes of messages and
    /// paths.
    Quota(String),
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Denied(m)
            | Error::NotFound(m)
            | Error::InvalidPath(m)
            | Error::Quota(m)
            | Error::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

impl From<Error> for String {
    fn from(error: Error) -> Self {
        error.to_string()
    }
}

/// The module's view of the project, valid for one run.
pub struct Context {
    _private: (),
}

impl Context {
    /// The bytes of a file, relative to the module's root: the directory of
    /// `Trug.toml`, or the `[[module]]` entry's `root`. `pkg:<crate>/<path>` is
    /// a file of a crate in the app's graph.
    pub fn read(&mut self, path: &str) -> Result<Vec<u8>, Error> {
        // SAFETY: the host only reads the string, during the call.
        take(unsafe { sys::read(path.as_ptr(), path.len()) })
    }

    pub fn read_to_string(&mut self, path: &str) -> Result<String, Error> {
        String::from_utf8(self.read(path)?)
            .map_err(|_| Error::Other(format!("{path}: not valid UTF-8")))
    }

    /// The entries of a directory that the grants cover, sorted by name; `""` is the root.
    pub fn list(&mut self, path: &str) -> Result<Vec<Entry>, Error> {
        // SAFETY: the host only reads the string, during the call.
        reply(take(unsafe { sys::list(path.as_ptr(), path.len()) })?)
    }

    /// `Ok(None)` when nothing is at `path`.
    pub fn stat(&mut self, path: &str) -> Result<Option<Stat>, Error> {
        // SAFETY: the host only reads the string, during the call.
        match take(unsafe { sys::stat(path.as_ptr(), path.len()) }) {
            Ok(bytes) => reply(bytes).map(Some),
            Err(Error::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// A granted environment variable, `Ok(None)` when it is unset.
    pub fn env(&mut self, name: &str) -> Result<Option<String>, Error> {
        // SAFETY: the host only reads the string, during the call.
        match take(unsafe { sys::env(name.as_ptr(), name.len()) }) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| Error::Other(format!("${name}: not valid UTF-8"))),
            Err(Error::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Adds a file to the module's output, relative to its `dir` in `dist`.
    pub fn write(&mut self, path: &str, data: impl AsRef<[u8]>) -> Result<(), Error> {
        let data = data.as_ref();
        // SAFETY: the host copies both buffers during the call and keeps neither.
        let code = unsafe { sys::write(path.as_ptr(), path.len(), data.as_ptr(), data.len()) };
        match code {
            0 => Ok(()),
            code => Err(error(i64::from(code))),
        }
    }

    /// Adds a file to the include set: files the app's own build compiles in,
    /// rather than files in `dist`. trug writes the set to the directory it
    /// passes to cargo as `TRUG_INCLUDE_DIR`, and the app's `build.rs` copies a
    /// file from there (see the `trug-include` crate). The path is relative to
    /// that directory; the module's `dir` does not apply. Includes count
    /// against the same quotas as [`Context::write`].
    ///
    /// Added in ABI 1.1: a module that calls it must declare `abi = "1.1"` or
    /// newer, and needs a trug that speaks 1.1.
    pub fn include(&mut self, path: &str, data: impl AsRef<[u8]>) -> Result<(), Error> {
        let data = data.as_ref();
        // SAFETY: the host copies both buffers during the call and keeps neither.
        let code = unsafe { sys::include(path.as_ptr(), path.len(), data.as_ptr(), data.len()) };
        match code {
            0 => Ok(()),
            code => Err(error(i64::from(code))),
        }
    }

    /// Sets the module's section of the app's generated style module, the
    /// `[style] classes` file (`src/style.rs` by default): Rust items, such
    /// as `pub(crate) enum Icon { .. }`, that trug writes under a line naming
    /// the module, after the class constants and before the app's build reads
    /// it. Inner attributes and inner doc comments (`//!`) do not belong in
    /// it. One section per run: a second call fails with
    /// [`Error::InvalidPath`]. It counts against the write quota.
    ///
    /// Added in ABI 1.2: a module that calls it must declare `abi = "1.2"` or
    /// newer, and needs a trug that speaks 1.2.
    pub fn style_section(&mut self, source: &str) -> Result<(), Error> {
        // SAFETY: the host copies the string during the call.
        let code = unsafe { sys::style(source.as_ptr(), source.len()) };
        match code {
            0 => Ok(()),
            code => Err(error(i64::from(code))),
        }
    }

    pub fn info(&mut self, message: &str) {
        // SAFETY: the host copies the string during the call.
        unsafe { sys::log(0, message.as_ptr(), message.len()) }
    }

    pub fn warn(&mut self, message: &str) {
        // SAFETY: the host copies the string during the call.
        unsafe { sys::log(1, message.as_ptr(), message.len()) }
    }
}

fn reply<T: DecodeOwned<Text, Global>>(bytes: Vec<u8>) -> Result<T, Error> {
    musli::json::from_slice(&bytes).map_err(|e| Error::Other(format!("bad host reply: {e}")))
}

fn take(value: i64) -> Result<Vec<u8>, Error> {
    if value < 0 {
        return Err(error(value));
    }
    let ptr = (value >> 32) as usize as *mut u8;
    let len = (value & 0xffff_ffff) as usize;
    if len == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: `value` is a host reply, so this is a buffer the host got from
    // `trug_alloc(len)` for it, filled, and handed over.
    Ok(unsafe { reclaim(ptr, len) }.into_vec())
}

fn error(code: i64) -> Error {
    // SAFETY: `last_error` takes no pointers.
    let message = match take(unsafe { sys::last_error() }) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => format!("error code {code}"),
    };
    match code {
        DENIED => Error::Denied(message),
        NOT_FOUND => Error::NotFound(message),
        INVALID_PATH => Error::InvalidPath(message),
        QUOTA => Error::Quota(message),
        _ => Error::Other(message),
    }
}

/// Takes back a buffer [`__private::alloc`] gave to the host.
///
/// # Safety
///
/// `ptr` is what `alloc` returned for `len`, which is not 0, and nothing else uses or frees
/// the buffer.
unsafe fn reclaim(ptr: *mut u8, len: usize) -> Box<[u8]> {
    // SAFETY: `alloc` leaked it as a `Box<[u8]>` of `len` bytes, and the caller owns it.
    unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)) }
}

#[doc(hidden)]
pub mod __private {
    use super::{Context, Input, reclaim, sys};

    pub fn alloc(len: i32) -> i32 {
        let len = usize::try_from(len).unwrap_or(0);
        let buf = vec![0u8; len].into_boxed_slice();
        Box::into_raw(buf) as *mut u8 as usize as i32
    }

    /// Runs `f` on the input JSON at `ptr`.
    ///
    /// # Safety
    ///
    /// `ptr` and `len` are a buffer from `alloc(len)` that nothing else uses or frees, or
    /// `len` is 0.
    ///
    /// ```compile_fail,E0133
    /// fn run(_: trug_module::Input, _: &mut trug_module::Context) -> Result<(), String> {
    ///     Ok(())
    /// }
    ///
    /// trug_module::__private::run(8, 100, run);
    /// ```
    pub unsafe fn run<E>(ptr: i32, len: i32, f: fn(Input, &mut Context) -> Result<(), E>) -> i32
    where
        E: Into<String>,
    {
        let bytes = match usize::try_from(len) {
            Ok(0) | Err(_) => Vec::new(),
            // SAFETY: the caller passes a buffer from `alloc(len)` and gives it up.
            Ok(len) => unsafe { reclaim(ptr as usize as *mut u8, len) }.into_vec(),
        };
        let result = match musli::json::from_slice::<Input>(&bytes) {
            Ok(input) => f(input, &mut Context { _private: () }).map_err(Into::into),
            Err(e) => Err(format!("bad module input: {e}")),
        };
        match result {
            Ok(()) => 0,
            Err(message) => {
                // SAFETY: the host copies the string during the call.
                unsafe { sys::fail(message.as_ptr(), message.len()) };
                1
            }
        }
    }
}

/// Defines the exports trug calls, running `$run` as
/// `fn(Input, &mut Context) -> Result<(), E>` where `E: Into<String>`.
///
/// `trug_abi` returns [`ABI`], or with `abi = (major, minor)` that version,
/// which must have [`ABI`]'s major and no newer minor. Either way it must equal
/// the `abi` in the crate's metadata.
#[macro_export]
macro_rules! export {
    ($run:path) => {
        $crate::export!($run, abi = ($crate::ABI.major, $crate::ABI.minor));
    };
    ($run:path, abi = ($major:expr, $minor:expr $(,)?)) => {
        const _: () = assert!(
            $crate::Abi::new($major, $minor).is_supported(),
            "trug_module::export!: the abi must have trug_module::ABI's major and no newer minor"
        );

        #[unsafe(no_mangle)]
        pub extern "C" fn trug_abi() -> i32 {
            $crate::Abi::new($major, $minor).encode()
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn trug_alloc(len: i32) -> i32 {
            $crate::__private::alloc(len)
        }

        /// Runs the module on the input JSON at `ptr`.
        ///
        /// # Safety
        ///
        /// `ptr` and `len` are a buffer from `trug_alloc(len)` that nothing else uses or
        /// frees, or `len` is 0.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn trug_run(ptr: i32, len: i32) -> i32 {
            // SAFETY: as this function's own contract.
            unsafe { $crate::__private::run(ptr, len, $run) }
        }
    };
}

#[cfg(target_arch = "wasm32")]
mod sys {
    #[link(wasm_import_module = "trug")]
    unsafe extern "C" {
        pub fn read(ptr: *const u8, len: usize) -> i64;
        pub fn list(ptr: *const u8, len: usize) -> i64;
        pub fn stat(ptr: *const u8, len: usize) -> i64;
        pub fn env(ptr: *const u8, len: usize) -> i64;
        pub fn write(ptr: *const u8, len: usize, data: *const u8, data_len: usize) -> i32;
        pub fn include(ptr: *const u8, len: usize, data: *const u8, data_len: usize) -> i32;
        pub fn style(ptr: *const u8, len: usize) -> i32;
        pub fn log(level: i32, ptr: *const u8, len: usize);
        pub fn fail(ptr: *const u8, len: usize);
        pub fn last_error() -> i64;
    }
}

/// Off wasm32 there is no host: every call is denied.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::missing_safety_doc)]
mod sys {
    pub unsafe fn read(_: *const u8, _: usize) -> i64 {
        super::DENIED
    }
    pub unsafe fn list(_: *const u8, _: usize) -> i64 {
        super::DENIED
    }
    pub unsafe fn stat(_: *const u8, _: usize) -> i64 {
        super::DENIED
    }
    pub unsafe fn env(_: *const u8, _: usize) -> i64 {
        super::DENIED
    }
    pub unsafe fn write(_: *const u8, _: usize, _: *const u8, _: usize) -> i32 {
        -1
    }
    pub unsafe fn include(_: *const u8, _: usize, _: *const u8, _: usize) -> i32 {
        -1
    }
    pub unsafe fn style(_: *const u8, _: usize) -> i32 {
        -1
    }
    pub unsafe fn log(_: i32, _: *const u8, _: usize) {}
    pub unsafe fn fail(_: *const u8, _: usize) {}
    pub unsafe fn last_error() -> i64 {
        super::NOT_FOUND
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Decode)]
    struct Config<'a> {
        greeting: &'a str,
        #[musli(default)]
        count: Option<u32>,
    }

    #[test]
    fn decodes_input_and_typed_config() -> Result<(), Box<dyn std::error::Error>> {
        let input: Input = musli::json::from_slice(
            br#"{"config":{"greeting":"hi","extra":[1]},"package":{"name":"a","version":"1","repository":null},"release":true}"#,
        )?;
        assert_eq!(
            input.config_lenient::<Config<'_>>()?,
            Config {
                greeting: "hi",
                count: None
            }
        );
        assert!(input.release);
        assert_eq!(input.dir, ".");
        assert_eq!(input.package.map(|p| p.name).as_deref(), Some("a"));

        let input: Input = musli::json::from_slice(br#"{"config":{},"dir":"static/x"}"#)?;
        assert_eq!(input.dir, "static/x");
        assert!(input.packages.is_empty());

        let input: Input = musli::json::from_slice(
            br#"{"packages":{"kit":{"version":"0.2.0","metadata":{"icons":"svg","dir":"style","n":[1]}},"bare":{"version":"1.0.0","metadata":null}}}"#,
        )?;
        #[derive(Debug, PartialEq, Decode)]
        struct Icons {
            #[musli(default)]
            icons: Option<String>,
        }
        let kit = input.packages.get("kit").ok_or("no kit")?;
        assert_eq!(kit.version, "0.2.0");
        assert_eq!(
            kit.metadata::<Icons>()?,
            Icons {
                icons: Some("svg".into())
            }
        );
        let bare = input.packages.get("bare").ok_or("no bare")?;
        assert_eq!(bare.metadata::<Icons>()?, Icons { icons: None });

        let input: Input = musli::json::from_slice(br#"{"package":null}"#)?;
        assert!(input.package.is_none());
        assert!(input.config::<Config<'_>>().is_err());
        #[derive(Decode)]
        struct Nothing {}
        assert!(input.config::<Nothing>().is_ok());
        Ok(())
    }

    #[test]
    fn config_rejects_unknown_keys() -> Result<(), Box<dyn std::error::Error>> {
        #[derive(Debug, PartialEq, Decode)]
        struct Inner {
            #[musli(default)]
            x: Option<u32>,
        }

        #[derive(Debug, PartialEq, Decode)]
        struct Outer {
            #[musli(default)]
            source: Option<String>,
            #[musli(default)]
            inner: Option<Inner>,
        }

        let input: Input = musli::json::from_slice(
            br#"{"config":{"source":"m","inner":{"x":1},"items":[{"a":1}]}}"#,
        )?;
        let Err(error) = input.config::<Outer>() else {
            panic!("an unknown key decoded");
        };
        assert_eq!(error.to_string(), "bad config: unknown key `items`");

        let input: Input =
            musli::json::from_slice(br#"{"config":{"sorce":"m","inner":{"x":1},"y":2}}"#)?;
        let Err(error) = input.config::<Outer>() else {
            panic!("unknown keys decoded");
        };
        assert_eq!(error.to_string(), "bad config: unknown keys `sorce`, `y`");

        let input: Input = musli::json::from_slice(br#"{"config":{"source":"m","inner":{}}}"#)?;
        assert_eq!(
            input.config::<Outer>()?,
            Outer {
                source: Some("m".into()),
                inner: Some(Inner { x: None }),
            }
        );

        let input: Input = musli::json::from_slice(br#"{"config":{"a":1,"b":2}}"#)?;
        let map = input.config::<std::collections::BTreeMap<String, u32>>()?;
        assert_eq!(map.len(), 2);
        Ok(())
    }

    #[test]
    fn decodes_replies() -> Result<(), Error> {
        let entries: Vec<Entry> = reply(br#"[{"name":"a","kind":"dir"}]"#.to_vec())?;
        assert_eq!(
            entries,
            [Entry {
                name: "a".into(),
                kind: Kind::Dir
            }]
        );
        let stat: Stat = reply(br#"{"kind":"file","len":3}"#.to_vec())?;
        assert_eq!(
            stat,
            Stat {
                kind: Kind::File,
                len: 3
            }
        );
        Ok(())
    }
}
