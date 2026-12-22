use crate::{json, Error, Value};

/// What your handler answers: a body (usually JSON) and an HTTP status
/// (default 200).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    status: u16,
    body: Vec<u8>,
}

impl Response {
    /// `value` as JSON.
    pub fn json(value: &impl serde::Serialize) -> Self {
        Response { status: 200, body: serde_json::to_vec(value).unwrap_or_default() }
    }

    /// Plain text. (hnotes shows a command's non-JSON reply as its message.)
    pub fn text(text: impl Into<String>) -> Self {
        Response { status: 200, body: text.into().into_bytes() }
    }

    /// No body.
    pub fn empty() -> Self {
        Response { status: 200, body: Vec::new() }
    }

    /// Answer with `status` instead of 200.
    pub fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    /// `{"error": "<message>"}` with the error's status.
    pub fn from_error(e: Error) -> Self {
        Response::json(&json!({ "error": e.message() })).with_status(e.status())
    }

    pub fn status_code(&self) -> u16 {
        self.status
    }

    pub fn into_body(self) -> Vec<u8> {
        self.body
    }
}

impl From<Value> for Response {
    fn from(v: Value) -> Self {
        Response::json(&v)
    }
}

impl From<String> for Response {
    fn from(s: String) -> Self {
        Response::text(s)
    }
}

impl From<&str> for Response {
    fn from(s: &str) -> Self {
        Response::text(s)
    }
}
