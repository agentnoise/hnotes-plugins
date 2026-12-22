//! Web requests (the `http_fetch` permission). Addresses on the local
//! network (and hnotes itself) also need `local_http_fetch`; every redirect
//! is checked the same way. At most 64 requests per call.
//!
//! ```ignore
//! let resp = hnotes_plugin::http::Request::get("https://example.com/feed.json")
//!     .header("Accept", "application/json")
//!     .send()?;
//! if !resp.is_success() { return Err(format!("feed answered {}", resp.status).into()); }
//! let feed: serde_json::Value = resp.json()?;
//! ```

use crate::{abi, Error, Result};
use serde::Serialize;
use std::collections::BTreeMap;

/// A request to send.
#[derive(Debug, Clone, Serialize)]
pub struct Request {
    url: String,
    method: String,
    headers: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body_base64: Option<String>,
}

impl Request {
    pub fn new(method: &str, url: impl Into<String>) -> Self {
        Request { url: url.into(), method: method.to_string(), headers: BTreeMap::new(), body: None, body_base64: None }
    }

    pub fn get(url: impl Into<String>) -> Self {
        Self::new("GET", url)
    }

    pub fn post(url: impl Into<String>) -> Self {
        Self::new("POST", url)
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.insert(name.to_string(), value.into());
        self
    }

    /// A text body.
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self.body_base64 = None;
        self
    }

    /// A binary body.
    pub fn bytes(mut self, body: &[u8]) -> Self {
        self.body_base64 = Some(b64_encode(body));
        self.body = None;
        self
    }

    /// A JSON body (and `Content-Type: application/json`).
    pub fn json(self, value: &impl Serialize) -> Result<Self> {
        Ok(self.header("Content-Type", "application/json").body(serde_json::to_string(value)?))
    }

    /// Send it. Any HTTP status is `Ok`; check [`Response::is_success`].
    pub fn send(&self) -> Result<Response> {
        let req = serde_json::to_string(self)?;
        // SAFETY: pointers to live, correctly sized buffers.
        let out = abi::call(|| unsafe { abi::http_fetch(req.as_ptr(), req.len() as i32) })?;
        #[derive(serde::Deserialize)]
        struct Raw {
            status: u16,
            #[serde(default)]
            headers: BTreeMap<String, String>,
            #[serde(default)]
            body: Option<String>,
            #[serde(default)]
            body_base64: Option<String>,
        }
        let raw: Raw = serde_json::from_slice(&out)?;
        let body = match (raw.body, raw.body_base64) {
            (Some(text), _) => text.into_bytes(),
            (None, Some(b64)) => b64_decode(&b64).ok_or_else(|| Error::Failed("bad base64 from hnotes".into()))?,
            _ => Vec::new(),
        };
        Ok(Response { status: raw.status, headers: raw.headers, body })
    }
}

/// `GET url`.
pub fn get(url: &str) -> Result<Response> {
    Request::get(url).send()
}

/// A response.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    /// Header names in lower case.
    pub headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl Response {
    /// 200–299.
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.body
    }

    /// The body as text (invalid UTF-8 replaced).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        Ok(serde_json::from_slice(&self.body)?)
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

#[doc(hidden)]
pub fn b64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[doc(hidden)]
pub fn b64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace()) {
        if c == b'=' {
            break;
        }
        let v = B64.iter().position(|&b| b == c)? as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}
