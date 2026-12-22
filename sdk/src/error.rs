use std::fmt;

/// Everything that can go wrong in a plugin, and how it is answered: when a
/// handler returns an `Err`, the caller gets the HTTP status of
/// [`Error::status`] and `{"error": "<message>"}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A host call failed (e.g. a network error); the message says why.
    Failed(String),
    /// The file, database or row doesn't exist.
    NotFound(String),
    /// The manifest doesn't ask for the permission this needs.
    PermissionDenied(String),
    /// This call used up its limits (host calls, HTTP requests or time).
    Limit(String),
    /// Bad input: a path that isn't allowed, bad JSON, not UTF-8…
    Invalid(String),
    /// More than 32 MiB.
    TooLarge(String),
    /// Your plugin's own error, answered with `status`.
    Plugin { status: u16, message: String },
}

/// `Result<T, hnotes_plugin::Error>`.
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// Your own error, answered with status 400.
    pub fn new(message: impl Into<String>) -> Self {
        Error::Plugin { status: 400, message: message.into() }
    }

    /// Your own error, answered with `status`.
    pub fn with_status(status: u16, message: impl Into<String>) -> Self {
        Error::Plugin { status, message: message.into() }
    }

    pub(crate) fn from_code(code: i64, message: String) -> Self {
        match code {
            -2 => Error::NotFound(message),
            -3 => Error::PermissionDenied(message),
            -4 => Error::Limit(message),
            -5 => Error::Invalid(message),
            -6 => Error::TooLarge(message),
            _ => Error::Failed(message),
        }
    }

    /// The HTTP status a handler's `Err(self)` is answered with.
    pub fn status(&self) -> u16 {
        match self {
            Error::Failed(_) => 500,
            Error::NotFound(_) => 404,
            Error::PermissionDenied(_) => 403,
            Error::Limit(_) => 429,
            Error::Invalid(_) => 400,
            Error::TooLarge(_) => 413,
            Error::Plugin { status, .. } => *status,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Error::Failed(m)
            | Error::NotFound(m)
            | Error::PermissionDenied(m)
            | Error::Limit(m)
            | Error::Invalid(m)
            | Error::TooLarge(m)
            | Error::Plugin { message: m, .. } => m,
        }
    }

    pub fn is_not_found(&self) -> bool {
        matches!(self, Error::NotFound(_))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for Error {}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Invalid(e.to_string())
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Error::new(message)
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Error::new(message)
    }
}
