//! The raw host interface v1 (`hnotes_v1` imports) and the plumbing that turns
//! its packed results into Rust values.
//!
//! Every host function returns an `i64`: `(ptr << 32) | len` of bytes hnotes
//! put in memory it got from `hnotes_alloc` (0 = no bytes), or a negative
//! error code; `last_error()` then says why.

use crate::{Error, Result};

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "hnotes_v1")]
extern "C" {
    pub fn last_error() -> i64;
    pub fn log(level: i32, p: *const u8, l: i32) -> i64;
    pub fn settings() -> i64;
    pub fn set_status(code: i32) -> i64;
    pub fn file_read(space: i32, p: *const u8, l: i32) -> i64;
    pub fn file_write(space: i32, p: *const u8, l: i32, dp: *const u8, dl: i32) -> i64;
    pub fn file_list(space: i32, p: *const u8, l: i32) -> i64;
    pub fn file_delete(space: i32, p: *const u8, l: i32) -> i64;
    pub fn file_swap(space: i32, p: *const u8, l: i32, op: *const u8, ol: i32, np: *const u8, nl: i32) -> i64;
    pub fn file_read_range(space: i32, p: *const u8, l: i32, offset: i64, len: i32) -> i64;
    pub fn file_stat(space: i32, p: *const u8, l: i32) -> i64;
    pub fn db_schema(p: *const u8, l: i32) -> i64;
    pub fn db_query(p: *const u8, l: i32, sp: *const u8, sl: i32) -> i64;
    pub fn db_create(p: *const u8, l: i32, sp: *const u8, sl: i32) -> i64;
    pub fn db_insert(p: *const u8, l: i32, rp: *const u8, rl: i32) -> i64;
    pub fn db_update(p: *const u8, l: i32, ip: *const u8, il: i32, fp: *const u8, fl: i32) -> i64;
    pub fn query(p: *const u8, l: i32) -> i64;
    pub fn http_fetch(p: *const u8, l: i32) -> i64;
    pub fn ai_complete(p: *const u8, l: i32) -> i64;
}

/// Off WASM there is no hnotes: every call fails with [`NOT_IN_HNOTES`].
#[cfg(not(target_arch = "wasm32"))]
mod native {
    #![allow(clippy::missing_safety_doc)]
    pub unsafe fn last_error() -> i64 {
        0
    }
    pub unsafe fn log(_: i32, _: *const u8, _: i32) -> i64 {
        0
    }
    pub unsafe fn settings() -> i64 {
        -1
    }
    pub unsafe fn set_status(_: i32) -> i64 {
        0
    }
    pub unsafe fn file_read(_: i32, _: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn file_write(_: i32, _: *const u8, _: i32, _: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn file_list(_: i32, _: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn file_delete(_: i32, _: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn file_swap(_: i32, _: *const u8, _: i32, _: *const u8, _: i32, _: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn file_read_range(_: i32, _: *const u8, _: i32, _: i64, _: i32) -> i64 {
        -1
    }
    pub unsafe fn file_stat(_: i32, _: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn db_schema(_: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn db_query(_: *const u8, _: i32, _: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn db_create(_: *const u8, _: i32, _: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn db_insert(_: *const u8, _: i32, _: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn db_update(_: *const u8, _: i32, _: *const u8, _: i32, _: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn query(_: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn http_fetch(_: *const u8, _: i32) -> i64 {
        -1
    }
    pub unsafe fn ai_complete(_: *const u8, _: i32) -> i64 {
        -1
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub use native::*;

/// The message calls fail with outside hnotes (e.g. in `cargo test`).
pub const NOT_IN_HNOTES: &str = "not running inside hnotes";

/// `space` for the workspace's files.
pub const SPACE_WORKSPACE: i32 = 0;
/// `space` for the plugin's own data.
pub const SPACE_DATA: i32 = 1;

pub fn pack(ptr: i32, len: usize) -> i64 {
    ((ptr as u32 as i64) << 32) | (len as u32 as i64)
}

/// Take ownership of the bytes a host call returned, or turn its error code
/// into an [`Error`] with `last_error()`'s message.
pub fn take(v: i64) -> Result<Vec<u8>> {
    if v < 0 {
        return Err(Error::from_code(v, last_message()));
    }
    let (ptr, len) = (((v as u64) >> 32) as usize, (v as u64 & 0xffff_ffff) as usize);
    if len == 0 || ptr == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: hnotes wrote `len` bytes at `ptr`, memory it got from
    // `hnotes_alloc(len)` (layout `[u8; len]`), and hands it over once.
    Ok(unsafe { Vec::from_raw_parts(ptr as *mut u8, len, len) })
}

/// Run a host call and take its bytes.
pub fn call(f: impl FnOnce() -> i64) -> Result<Vec<u8>> {
    take(f())
}

/// Leak `bytes` for hnotes to read as the response (the instance is
/// discarded after the call).
pub fn give(bytes: Vec<u8>) -> i64 {
    if bytes.is_empty() {
        return 0;
    }
    let len = bytes.len();
    let ptr = Box::leak(bytes.into_boxed_slice()).as_ptr() as usize as i32;
    pack(ptr, len)
}

fn last_message() -> String {
    // SAFETY: host call without arguments.
    let v = unsafe { last_error() };
    if cfg!(not(target_arch = "wasm32")) {
        return NOT_IN_HNOTES.to_string();
    }
    if v <= 0 {
        return String::new();
    }
    take(v).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}
