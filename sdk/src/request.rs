use crate::{ui, Result, Value};
use serde::Deserialize;

/// What started this call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trigger {
    /// A request to one of your endpoints: from hnotes' UI (commands, code
    /// blocks, your views), a browser extension, a script…
    Http,
    /// Your manifest's `server.schedule`.
    Schedule,
    /// A change in the workspace (`subscribe_events`): see [`Request::event`].
    Event,
}

/// One call to your plugin.
#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    /// Your plugin's id.
    pub plugin: String,
    pub trigger: Trigger,
    /// `POST`, `GET`… (`EVENT` for events).
    pub method: String,
    /// The endpoint called, as declared in `server.endpoints` (the schedule's
    /// endpoint for scheduled calls, `event` for events).
    pub path: String,
    /// The request body (empty for scheduled calls; the event JSON for
    /// events).
    pub body: String,
    /// The time of the call, in milliseconds since 1970-01-01 UTC. A WASM
    /// plugin has no clock of its own (`SystemTime::now()` panics on
    /// `wasm32-unknown-unknown`), so use this. 0 from a host older than
    /// hnotes 0.56.
    #[serde(default)]
    pub now_ms: i64,
}

impl Request {
    /// Parse the body as JSON.
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        Ok(serde_json::from_str(&self.body)?)
    }

    /// A request from hnotes' UI: a slash or palette command, a code block
    /// to draw, or a call from one of your views. `None` for anything else
    /// (scheduled calls, events, other callers).
    pub fn ui(&self) -> Option<Result<ui::UiRequest>> {
        if self.trigger != Trigger::Http {
            return None;
        }
        let v: Value = serde_json::from_str(&self.body).ok()?;
        v.get("kind")?.as_str()?;
        Some(serde_json::from_value(v).map_err(Into::into))
    }

    /// The workspace change, for a call with [`Trigger::Event`].
    pub fn event(&self) -> Option<Result<Event>> {
        (self.trigger == Trigger::Event).then(|| self.json())
    }
}

/// A change in a workspace your plugin is enabled in (`subscribe_events`).
#[derive(Debug, Clone, Deserialize)]
pub struct Event {
    /// `note.created`, `note.saved`, `note.deleted`, `note.renamed`,
    /// `database.row_created`, `database.row_updated`,
    /// `database.row_deleted` or `workspace.changed` (many files at once,
    /// e.g. a git pull: rescan what you track).
    #[serde(rename = "type")]
    pub kind: String,
    /// The note or database (`.hnotesdb`), workspace-relative; empty for
    /// `workspace.changed`.
    #[serde(default)]
    pub path: String,
    /// `note.renamed`: the old path.
    #[serde(default)]
    pub old_path: Option<String>,
    /// `note.created` / `note.saved`: the note's text.
    #[serde(default)]
    pub content: Option<String>,
    /// Database events: the row id.
    #[serde(default)]
    pub row_id: Option<String>,
    /// `row_created` / `row_updated`: the row (`id`, `fields`).
    #[serde(default)]
    pub row: Option<Value>,
    /// Who made the change when it wasn't the person in the app: `mcp`, `ai`,
    /// `git` or `plugin:<id>`.
    #[serde(default)]
    pub source: Option<String>,
}
