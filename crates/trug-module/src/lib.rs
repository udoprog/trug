//! Write [trug](https://crates.io/crates/trug) build modules.
//!
//! A module is a `cdylib` built for `wasm32-unknown-unknown` that trug runs in
//! a sandbox during a build. It sees the project only through a [`Context`],
//! which checks every call against the grants in `Trug.toml`, and adds files
//! to `dist` with [`Context::write`].
//!
//! ```no_run
//! fn run(input: trug_module::Input, ctx: &mut trug_module::Context) -> Result<(), String> {
//!     let readme = ctx.read_to_string("README.md")?;
//!     ctx.write("readme.txt", readme)?;
//!     Ok(())
//! }
//!
//! trug_module::export!(run);
//! ```
//!
//! The module crate opts in with `crate-type = ["cdylib", "rlib"]` and:
//!
//! ```toml
//! [package.metadata.trug.module]
//! abi = 1
//! ```

use std::fmt;

use serde::Deserialize;

/// The host ABI version this crate implements.
pub const ABI: i32 = 1;

const DENIED: i64 = -1;
const NOT_FOUND: i64 = -2;
const INVALID_PATH: i64 = -3;
const QUOTA: i64 = -4;

/// What trug passes to a module's run function.
#[derive(Debug, Clone, Deserialize)]
pub struct Input {
    /// The `config` table of the module's `[[module]]` entry.
    #[serde(default)]
    pub config: serde_json::Value,
    /// The app's root package, or `None` for a build without a Rust app.
    #[serde(default)]
    pub package: Option<Package>,
    /// Whether this is a `--release` build.
    #[serde(default)]
    pub release: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub repository: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    File,
    Dir,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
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
    /// A read, write or file count quota is used up.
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
    /// The bytes of a file, relative to the directory of `Trug.toml`.
    pub fn read(&mut self, path: &str) -> Result<Vec<u8>, Error> {
        take(unsafe { sys::read(path.as_ptr(), path.len()) })
    }

    pub fn read_to_string(&mut self, path: &str) -> Result<String, Error> {
        String::from_utf8(self.read(path)?)
            .map_err(|_| Error::Other(format!("{path}: not valid UTF-8")))
    }

    /// The entries of a directory that the grants cover, sorted by name; `""` is the root.
    pub fn list(&mut self, path: &str) -> Result<Vec<Entry>, Error> {
        json(take(unsafe { sys::list(path.as_ptr(), path.len()) })?)
    }

    /// `Ok(None)` when nothing is at `path`.
    pub fn stat(&mut self, path: &str) -> Result<Option<Stat>, Error> {
        match take(unsafe { sys::stat(path.as_ptr(), path.len()) }) {
            Ok(bytes) => json(bytes).map(Some),
            Err(Error::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// A granted environment variable, `Ok(None)` when it is unset.
    pub fn env(&mut self, name: &str) -> Result<Option<String>, Error> {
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
        let code = unsafe { sys::write(path.as_ptr(), path.len(), data.as_ptr(), data.len()) };
        match code {
            0 => Ok(()),
            code => Err(error(i64::from(code))),
        }
    }

    pub fn info(&mut self, message: &str) {
        unsafe { sys::log(0, message.as_ptr(), message.len()) }
    }

    pub fn warn(&mut self, message: &str) {
        unsafe { sys::log(1, message.as_ptr(), message.len()) }
    }
}

fn json<T: for<'de> Deserialize<'de>>(bytes: Vec<u8>) -> Result<T, Error> {
    serde_json::from_slice(&bytes).map_err(|e| Error::Other(format!("bad host reply: {e}")))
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
    // SAFETY: the host only returns buffers it got from `trug_alloc`, filled to `len`.
    Ok(unsafe { reclaim(ptr, len) }.into_vec())
}

fn error(code: i64) -> Error {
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

unsafe fn reclaim(ptr: *mut u8, len: usize) -> Box<[u8]> {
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

    pub fn run<E>(ptr: i32, len: i32, f: fn(Input, &mut Context) -> Result<(), E>) -> i32
    where
        E: Into<String>,
    {
        let bytes = match usize::try_from(len) {
            Ok(0) | Err(_) => Vec::new(),
            // SAFETY: the host passes the buffer it got from `trug_alloc(len)`.
            Ok(len) => unsafe { reclaim(ptr as usize as *mut u8, len) }.into_vec(),
        };
        let result = match serde_json::from_slice::<Input>(&bytes) {
            Ok(input) => f(input, &mut Context { _private: () }).map_err(Into::into),
            Err(e) => Err(format!("bad module input: {e}")),
        };
        match result {
            Ok(()) => 0,
            Err(message) => {
                unsafe { sys::fail(message.as_ptr(), message.len()) };
                1
            }
        }
    }
}

/// Defines the exports trug calls, running `$run` as
/// `fn(Input, &mut Context) -> Result<(), E>` where `E: Into<String>`.
#[macro_export]
macro_rules! export {
    ($run:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn trug_abi() -> i32 {
            $crate::ABI
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn trug_alloc(len: i32) -> i32 {
            $crate::__private::alloc(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn trug_run(ptr: i32, len: i32) -> i32 {
            $crate::__private::run(ptr, len, $run)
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
    pub unsafe fn log(_: i32, _: *const u8, _: usize) {}
    pub unsafe fn fail(_: *const u8, _: usize) {}
    pub unsafe fn last_error() -> i64 {
        super::NOT_FOUND
    }
}
