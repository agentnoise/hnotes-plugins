//! # hnotes-plugin
//!
//! Write [hnotes](https://github.com/agentnoise/hNotes) plugins in Rust.
//! This crate wraps hnotes' host interface v1: no pointers, no buffers, no
//! guessing sizes. Read the plugin author guide (`documentation/plugin_guide.md`
//! in the hnotes repo) first; this page is the reference.
//!
//! ```ignore
//! use hnotes_plugin::{json, Request, Response, Result};
//!
//! fn handle(req: Request) -> Result<Response> {
//!     let name = hnotes_plugin::settings::get("greeting").unwrap_or_default();
//!     Ok(json!({ "message": format!("{name}, {}", req.path) }).into())
//! }
//!
//! hnotes_plugin::entry!(handle);
//! ```
//!
//! Build with `cargo build --release --target wasm32-unknown-unknown`
//! (crate type `cdylib`) and set `"server": { "interface": 1, … }` in the
//! manifest.
//!
//! Every function that talks to hnotes returns [`Result`]. Off WASM (in
//! `cargo test`), they all return [`Error::Failed`] ("not running inside
//! hnotes"), so keep the logic you want to unit-test in plain functions.

mod abi;
pub mod ai;
pub mod data;
pub mod db;
mod error;
pub mod files;
pub mod http;
pub mod log;
mod request;
mod response;
pub mod settings;
pub mod ui;

/// Standard base64 (with `=` padding), for sending binary data as JSON:
/// to a view, in an HTTP body, or in your data files.
pub mod base64 {
    /// Encode bytes as base64.
    pub fn encode(bytes: &[u8]) -> String {
        crate::http::b64_encode(bytes)
    }

    /// Decode base64 (whitespace ignored); `None` if it isn't base64.
    pub fn decode(text: &str) -> Option<Vec<u8>> {
        crate::http::b64_decode(text)
    }
}

pub use error::{Error, Result};
pub use request::{Event, Request, Trigger};
pub use response::Response;
pub use serde_json::{self, json, Value};

/// Run a unified query (the `query` permission): `from` is a note
/// source such as `"notes"`, `"tasks"` or a database path, `sql` a `SELECT`
/// over it — the same as a ```` ```query ```` block. Returns the query JSON
/// (`columns`, `rows`).
pub fn query(from: &str, sql: &str) -> Result<Value> {
    let req = json!({ "from": from, "sql": sql }).to_string();
    let out = abi::call(|| unsafe { abi::query(req.as_ptr(), req.len() as i32) })?;
    Ok(serde_json::from_slice(&out)?)
}

/// Declare the function hnotes calls for each request:
/// `fn(Request) -> Result<Response>`. Use it once, at the top level of your
/// crate. It defines the two exports hnotes needs (`hnotes_alloc` and
/// `hnotes_handle`); on other targets it does nothing.
#[macro_export]
macro_rules! entry {
    ($handler:path) => {
        #[cfg(target_arch = "wasm32")]
        #[no_mangle]
        pub extern "C" fn hnotes_alloc(len: i32) -> i32 {
            $crate::__rt::alloc(len)
        }

        #[cfg(target_arch = "wasm32")]
        #[no_mangle]
        pub extern "C" fn hnotes_handle(ptr: i32, len: i32) -> i64 {
            $crate::__rt::handle(ptr, len, $handler)
        }

        // Off WASM (`cargo test`, `cargo check`): checks the handler's type
        // and keeps it, and what it calls, from being reported as unused.
        #[cfg(not(target_arch = "wasm32"))]
        const _: fn($crate::Request) -> $crate::Result<$crate::Response> = $handler;
    };
}

#[doc(hidden)]
pub mod __rt {
    use crate::{Request, Response, Result};

    /// `hnotes_alloc`: memory hnotes fills with a request or a result. Freed
    /// when the bytes are taken back ([`crate::abi::take`]); a call's instance
    /// is thrown away afterwards anyway.
    pub fn alloc(len: i32) -> i32 {
        if len <= 0 {
            return 0;
        }
        let Ok(layout) = std::alloc::Layout::array::<u8>(len as usize) else { return 0 };
        // SAFETY: non-zero size; the matching `Vec::from_raw_parts` in
        // `abi::take` uses the same layout (capacity = len, align 1).
        unsafe { std::alloc::alloc(layout) as usize as i32 }
    }

    /// `hnotes_handle`: parse the request, run the handler, hand back the
    /// response (its status set with `set_status`).
    pub fn handle(ptr: i32, len: i32, handler: fn(Request) -> Result<Response>) -> i64 {
        std::panic::set_hook(Box::new(|info| crate::log::error(format!("panic: {info}"))));
        let input = crate::abi::take(crate::abi::pack(ptr, len as usize)).unwrap_or_default();
        let response = match serde_json::from_slice::<Request>(&input) {
            Ok(req) => handler(req).unwrap_or_else(Response::from_error),
            Err(e) => Response::from_error(crate::Error::Invalid(format!("bad request envelope: {e}"))),
        };
        if response.status_code() != 200 {
            // SAFETY: host call with plain integers.
            unsafe { crate::abi::set_status(response.status_code() as i32) };
        }
        crate::abi::give(response.into_body())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_fail_cleanly_off_wasm() {
        let err = files::read("a.md").unwrap_err();
        assert!(matches!(err, Error::Failed(_)), "{err:?}");
        assert!(err.to_string().contains("not running inside hnotes"));
    }

    #[test]
    fn requests_parse() {
        let req: Request = serde_json::from_str(
            r#"{"interface":1,"plugin":"p","trigger":"http","method":"POST","path":"command",
                "body":"{\"kind\":\"slash\",\"command\":\"stamp\",\"note_path\":null,\"selection\":\"hi\"}"}"#,
        )
        .unwrap();
        assert_eq!(req.trigger, Trigger::Http);
        match req.ui().unwrap().unwrap() {
            ui::UiRequest::Slash(c) => {
                assert_eq!(c.command, "stamp");
                assert_eq!(c.selection, "hi");
                assert!(c.note_path.is_none());
            }
            other => panic!("{other:?}"),
        }
        let view: Request = serde_json::from_str(
            r#"{"interface":1,"plugin":"p","trigger":"http","method":"POST","path":"file",
                "body":"{\"kind\":\"view\",\"view\":\"v.html\",\"file_path\":\"p/a.stl\",\"data\":{\"offset\":0}}"}"#,
        )
        .unwrap();
        match view.ui().unwrap().unwrap() {
            ui::UiRequest::View(v) => {
                assert_eq!(v.file_path.as_deref(), Some("p/a.stl"));
                assert!(v.note_path.is_none());
            }
            other => panic!("{other:?}"),
        }
        let ev: Request = serde_json::from_str(
            r#"{"interface":1,"plugin":"p","trigger":"event","method":"EVENT","path":"event",
                "body":"{\"type\":\"note.saved\",\"path\":\"a.md\",\"content\":\"x\"}"}"#,
        )
        .unwrap();
        let e = ev.event().unwrap().unwrap();
        assert_eq!((e.kind.as_str(), e.path.as_str()), ("note.saved", "a.md"));
    }

    #[test]
    fn errors_become_json_responses() {
        let r = Response::from_error(Error::new("db_path setting missing"));
        assert_eq!(r.status_code(), 400);
        assert_eq!(String::from_utf8(r.into_body()).unwrap(), r#"{"error":"db_path setting missing"}"#);
        let r = Response::from_error(Error::NotFound("not found".into()));
        assert_eq!(r.status_code(), 404);
    }

    #[test]
    fn base64_round_trips() {
        for s in ["", "f", "fo", "foo", "foob", "fooba", "foobar", "\u{0}\u{ff}binary"] {
            assert_eq!(http::b64_decode(&http::b64_encode(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(http::b64_encode(b"foobar"), "Zm9vYmFy");
    }
}
