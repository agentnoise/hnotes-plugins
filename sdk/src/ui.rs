//! Requests from hnotes' UI and the replies it understands. hnotes calls the
//! endpoint your manifest's `client` block names for each command and code
//! block; match on [`crate::Request::ui`] to handle them.

use crate::{json, Response, Value};
use serde::Deserialize;

/// A request from hnotes' UI.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum UiRequest {
    /// A `/` command (`client.slash_commands`).
    Slash(Command),
    /// A ⌘/ palette command (`client.commands`).
    Command(Command),
    /// A code block to draw (`client.fences` with an `endpoint`).
    Fence(Fence),
    /// A `call` from one of your views (`client.fences` with a `view`,
    /// `client.viewers`, or `client.settings_view`).
    View(View),
}

/// A slash or palette command. Answer with a [`CommandReply`].
#[derive(Debug, Clone, Deserialize)]
pub struct Command {
    /// The command's `id` from your manifest.
    pub command: String,
    /// The open note, workspace-relative (none if no note is open).
    #[serde(default)]
    pub note_path: Option<String>,
    /// The selected text as plain text (no Markdown symbols; lines joined
    /// with `\n`; may be empty).
    #[serde(default)]
    pub selection: String,
}

/// A code block of one of your languages. Answer with a [`FenceReply`].
#[derive(Debug, Clone, Deserialize)]
pub struct Fence {
    pub language: String,
    /// The text inside the block.
    pub source: String,
    #[serde(default)]
    pub note_path: Option<String>,
}

/// A `call` from one of your views. Answer with any JSON; the view gets it
/// back (parsed) as the call's result.
#[derive(Debug, Clone, Deserialize)]
pub struct View {
    /// The view's path from your manifest.
    pub view: String,
    /// For a code-block view: its language and note.
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub note_path: Option<String>,
    /// For a file view (`client.viewers`): the file it shows,
    /// workspace-relative.
    #[serde(default)]
    pub file_path: Option<String>,
    /// What the view sent.
    #[serde(default)]
    pub data: Value,
}

/// A command's answer: any of insert Markdown after the selection (never
/// replacing the selection), show a short message, open a note.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandReply {
    pub insert: Option<String>,
    pub message: Option<String>,
    pub open: Option<String>,
}

impl CommandReply {
    pub fn new() -> Self {
        Self::default()
    }

    /// Markdown to insert after the selection (at most 100,000 characters).
    pub fn insert(mut self, markdown: impl Into<String>) -> Self {
        self.insert = Some(markdown.into());
        self
    }

    /// A short message shown as a toast (at most 500 characters).
    pub fn message(mut self, text: impl Into<String>) -> Self {
        self.message = Some(text.into());
        self
    }

    /// A workspace-relative note to open.
    pub fn open(mut self, path: impl Into<String>) -> Self {
        self.open = Some(path.into());
        self
    }
}

impl From<CommandReply> for Response {
    fn from(r: CommandReply) -> Self {
        let mut v = serde_json::Map::new();
        for (k, val) in [("insert", r.insert), ("message", r.message), ("open", r.open)] {
            if let Some(val) = val {
                v.insert(k.to_string(), Value::String(val));
            }
        }
        Response::json(&Value::Object(v))
    }
}

/// A code block's answer. The markup is placed inline in the note (so
/// `currentColor` and the app's CSS variables such as
/// `var(--color-text-primary)` follow the theme), after hnotes cleans it: no
/// scripts, event handlers, `<style>`, frames, forms, or outside images
/// (`data:` images are fine). Put any text from the note through [`escape`].
/// For anything interactive, use a view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceReply {
    Html(String),
    Svg(String),
    /// Shown under the block as "<language> error: …" (an `Err` from the
    /// handler is shown the same way).
    Error(String),
}

impl From<FenceReply> for Response {
    fn from(r: FenceReply) -> Self {
        match r {
            FenceReply::Html(s) => json!({ "html": s }).into(),
            FenceReply::Svg(s) => json!({ "svg": s }).into(),
            FenceReply::Error(s) => json!({ "error": s }).into(),
        }
    }
}

/// Escape text for HTML or SVG markup: `&`, `<`, `>`, `"` and `'`.
///
/// ```
/// assert_eq!(hnotes_plugin::ui::escape("a < b & \"c\""), "a &lt; b &amp; &quot;c&quot;");
/// ```
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}
