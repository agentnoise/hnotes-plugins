# Writing hnotes plugins

This guide is everything you need to write a plugin for hnotes, whether you are a person or an AI agent. It covers host interface **v1**. The Rust helper library is the crate `hnotes-plugin`, in the `sdk/` folder of the plugin store's repository, https://github.com/agentnoise/hnotes-plugins. Its API reference is in its doc comments: run `cargo doc --open` in `sdk/`.

This guide and the SDK's doc comments are meant to be enough on their own. For more, there are working examples in the `plugins/` folder of the same repository:
- `cutlist/`: a code block drawn as HTML with inline SVG, with settings and line-numbered errors.
- `model-viewer/`: a code block shown as a view (WebGL), reading binary workspace files in chunks.
- `feeds/`: a scheduled job that reads RSS/Atom feeds into a database, with list settings, its own state and a palette command.
- `calendar/`: a code block drawn as HTML from calendar links (secret list fields, caching downloads, time zones).
- `moonraker-sync/`: a scheduled job with HTTP on the local network, a database, its own state and list settings.

## What a plugin is

A plugin is a `.zip` holding:

- `manifest.json`: what the plugin is, what it may do, and what it adds to the app.
- A WASM module, the **server part**, which runs inside hnotes in a sandbox. Every request to the plugin, every scheduled tick and every workspace event is a call to it. It can reach notes, files, databases, the web or AI only through hnotes' host functions, and each of those checks the permissions the manifest asks for.
- Optionally, **views**: single self-contained HTML files that hnotes shows in a locked-down frame (a rich code block, or a settings page).

A plugin never runs JavaScript in the hnotes page. Its slash commands, palette commands and code-block languages are declared in the manifest; hnotes runs them by calling the plugin's server part.

A plugin is installed once per hnotes server, then enabled and configured separately in each workspace. Every call runs in one workspace, with that workspace's settings.

## Quick start (Rust)

You need Rust with the WASM target:

```sh
rustup target add wasm32-unknown-unknown
```

Lay out the plugin folder like this:

```
word-tools/
  manifest.json
  server/
    Cargo.toml
    src/lib.rs
```

`server/Cargo.toml`:

```toml
[workspace]          # keeps the plugin out of any surrounding Cargo workspace

[package]
name = "word-tools"
version = "1.0.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[dependencies]
hnotes-plugin = { path = "/path/to/hnotes-plugins/sdk" }   # the sdk/ folder of the hnotes-plugins repo; not on crates.io
serde = { version = "1", features = ["derive"] }
serde_json = "1"

[profile.release]
opt-level = "z"
lto = true
panic = "abort"
strip = true
```

The SDK path can be absolute or relative to `server/`. Other crates work if they build for `wasm32-unknown-unknown` without WASI or JavaScript bindings: turn off default features that pull in `wasm-bindgen` or `getrandom` (for example `chrono = { version = "0.4", default-features = false }`). `chrono-tz` embeds the whole time-zone database, about 1 MB of WASM.

`server/src/lib.rs`: a slash command that counts the words in the selection, and a `words` code block:

```rust
use hnotes_plugin::ui::{CommandReply, FenceReply, UiRequest};
use hnotes_plugin::{Request, Response, Result};

hnotes_plugin::entry!(handle);

fn handle(req: Request) -> Result<Response> {
    match req.ui() {
        Some(Ok(UiRequest::Slash(cmd))) | Some(Ok(UiRequest::Command(cmd))) => {
            let n = count(&cmd.selection);
            Ok(CommandReply::new().message(format!("{n} words")).into())
        }
        Some(Ok(UiRequest::Fence(f))) => {
            let svg = format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='160' height='32'>\
                 <text x='8' y='21' font-size='14'>{} words</text></svg>",
                count(&f.source)
            );
            Ok(FenceReply::Svg(svg).into())
        }
        Some(Err(e)) => Err(e),
        _ => Err("unknown request".into()),
    }
}

fn count(text: &str) -> usize {
    text.split_whitespace().count()
}

#[cfg(test)]
mod tests {
    #[test]
    fn counts() {
        assert_eq!(super::count(" two  words\n"), 2);
    }
}
```

`manifest.json`:

```json
{
  "id": "word-tools",
  "name": "Word tools",
  "version": "1.0.0",
  "description": "Counts words.",
  "permissions": [],
  "server": { "wasm": "server/index.wasm", "interface": 1, "endpoints": ["count", "render"] },
  "client": {
    "slash_commands": [
      { "id": "count", "label": "Count words", "description": "Count the words in the selection", "endpoint": "count" }
    ],
    "fences": [{ "language": "words", "endpoint": "render" }]
  }
}
```

Build and package it:

```sh
cd word-tools/server
cargo test                                            # your logic, natively
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/word_tools.wasm index.wasm
cd ..
zip word-tools.zip manifest.json server/index.wasm    # add views/… if you have any
```

Cargo names the `.wasm` after the crate with `-` turned into `_` (`word-tools` → `word_tools.wasm`). Paths in the zip must match the manifest exactly: `manifest.json` at the top, the WASM at the path the manifest's `server.wasm` field names (e.g. `server/index.wasm`). Without the `zip` tool:

```sh
python3 -c "import zipfile; z = zipfile.ZipFile('word-tools.zip', 'w', zipfile.ZIP_DEFLATED); [z.write(f) for f in ['manifest.json', 'server/index.wasm']]"
```

Then install and use it:
1. In Settings → Plugins → Install plugin, pick the zip. If anything is wrong (a manifest mistake, a WASM that isn't a v1 plugin), the install is refused with a message saying why.
2. Click **Enable**: it turns the plugin on for the workspace you're in.
3. To update it, install a new zip with the same `id`. Its settings and secrets are kept.

You can call an endpoint directly to test it, sending the same body the app would:

```sh
URL="http://localhost:8080/api/v1/plugins/word-tools"
ROOT="root=/path/to/workspace"
# a slash command
curl -X POST "$URL/count?$ROOT" -H "Authorization: Bearer hn_…" \
  -d '{"kind":"slash","command":"count","note_path":null,"selection":"one two"}'
# a code block
curl -X POST "$URL/render?$ROOT" -H "Authorization: Bearer hn_…" \
  -d '{"kind":"fence","language":"words","source":"one two three","note_path":null}'
```

## The manifest

| Field | Required | Meaning |
|---|---|---|
| `id` | yes | 1–64 characters: ASCII letters, digits, `-`, `_`. Not `api`, `www`, `admin`, `plugin` or `internal`. Never change it: it's how updates and settings find the plugin. |
| `name`, `version` | yes | Shown in Settings. |
| `description` | no | Shown in Settings. |
| `permissions` | no | What the plugin may do (see below). Shown before install. |
| `server.wasm` | with a server | Path of the WASM in the zip. |
| `server.interface` | with a server | `1`. Install refuses anything else. |
| `server.endpoints` | no | The endpoints the plugin answers; anything else is a 404. Can't be `settings`, `client`, `enable` or `disable`. Every endpoint reaches the same `handle`; `req.path` says which was called. One endpoint can serve several commands and fences (the request's `kind` tells them apart). |
| `server.schedule` | no | `{ "every_seconds": 60, "endpoint": "poll" }`: calls `endpoint` on that interval (30 seconds minimum) in each workspace that has the plugin enabled. The endpoint must be listed in `endpoints`. |
| `client.slash_commands` | no | `[{ "id", "label", "description", "icon"?, "endpoint" }]`: `/` commands in the editor. `id` is passed back to you as `command`; `icon` is an emoji or short text shown beside the label. |
| `client.commands` | no | `[{ "id", "title", "endpoint" }]`: commands in the ⌘/ palette. A palette command may share its `id` with a slash command. |
| `client.fences` | no | `[{ "language", "endpoint" }]` or `[{ "language", "view" }]`: code-block languages the plugin draws. A language can't be `query` or `mermaid` and must be unique. |
| `client.settings_view` | no | Path of an HTML view shown under the settings form. |
| `client.viewers` | no | `[{ "extensions": ["stl", "3mf"], "view": "views/model.html", "label": "3D model" }]`: file types the plugin opens. While it's enabled in a workspace, those files appear in the file tree, and clicking one opens the view as the page (URL `/files/<path>`). Extensions are 1–16 letters or digits (any case, a leading `.` is dropped), each declared once; hnotes' own types (`md`, `hnotesdb`, `whiteboard`, `wnote`, `pdf`, `jsonl`) can't be taken. If two enabled plugins open the same extension, the first one loaded keeps it. |
| `settings` | no | The settings form (see Settings). |

Every `endpoint` named in `client` must also be listed in `server.endpoints`, and every view must be in the zip.

## Permissions

Ask only for what you need: people see the list before they install.

| Permission | Allows |
|---|---|
| `read_notes` | Reading and listing notes (`.md`) in the workspace. |
| `write_notes` | Creating and replacing notes. |
| `read_files` | Reading and listing any workspace file (images, PDFs…), notes included. |
| `write_files` | Writing any workspace file (not databases). |
| `read_databases` | `db::query`, `db::schema`. |
| `write_databases` | `db::create`, `db::insert`, `db::update` (and `db::schema`). |
| `query` | `hnotes_plugin::query`: unified queries over notes, tasks and databases. |
| `http_fetch` | Web requests to public addresses. |
| `local_http_fetch` | Adds addresses on the local network and the hnotes server itself (needs `http_fetch` too). |
| `plugin_storage` | The plugin's own data folder (`data::*`). |
| `use_ai` | `ai::complete` with the person's AI provider (endpoint calls only, not schedules or events). |
| `subscribe_events` | Being called when notes or database rows change in the workspace. |

Some things no permission allows:
- Hidden folders (`.hnotes`, `.git`, `.trash`…) can't be named in the workspace.
- Database files can be changed only through the `db` functions.
- Nothing in the workspace can be deleted, moved or renamed.

## How a call reaches your plugin

`entry!(handle)` makes hnotes call `handle(req: Request) -> Result<Response>` once per call. Each call runs in a fresh instance, so nothing in memory survives between calls: keep state in `data::` files.

Calls can run at the same time (two people, a command during a scheduled run), each in its own instance. Two calls that `data::read`, change and `data::write` the same file can lose one update. Change shared state with `data::update` or `data::update_json` instead (hnotes 0.57+): they write only if the file is still what they read, and otherwise read it again and redo your change. When duplicates matter (adding rows for new items), check the destination too: look the item up in the database before inserting it, rather than trusting only your own state.

`Request` has these fields:
- `trigger`:
  - `Trigger::Http`: a request to one of your endpoints, from hnotes' UI, a browser extension, a script…
  - `Trigger::Schedule`: your `server.schedule`.
  - `Trigger::Event`: a workspace change.
- `method`: `POST`, `GET`… (`EVENT` for events).
- `path`: the endpoint called; the schedule's endpoint for ticks; `event` for events.
- `body`: the request body, a string. It's empty for scheduled calls and the event JSON for events. Use `req.json::<T>()` to parse it.
- `plugin`: your id.
- `now_ms`: the time of the call, in milliseconds since 1970-01-01 UTC. A WASM plugin has no clock of its own (`std::time::SystemTime::now()` panics on `wasm32-unknown-unknown`), so use this for "today", timestamps and cache ages.

`req.ui()` sorts out calls from hnotes' UI (commands, code blocks, views) by the body's `kind`. It's `None` for anything else: scheduled calls, events, and HTTP calls whose body has no `kind` (a script, `curl`).

What `handle` returns becomes the HTTP answer:
- `Response::json(&v)`, or `json!({…}).into()`.
- `Response::text(s)`.
- `Response::empty()`.
- `.with_status(201)` on any of them to change the status from 200.

hnotes sends every answer as `application/json`, whatever it holds.

An `Err(e)` is answered with `{"error": "<message>"}` and a status that fits the error:

| Error | Status |
|---|---|
| Your own: `Error::new("…")`, `"…".into()` or `format!(…).into()` | 400 (`Error::with_status(code, …)` picks another) |
| A missing file or row | 404 |
| A missing permission | 403 |
| Over the call's limits | 429 |
| Bad input | 400 |
| Too large (over 32 MiB) | 413 |
| A failed host call | 500 |

A panic stops the call (HTTP 500), and its message goes to hnotes' server log.

## Settings

The manifest's `settings` array becomes the settings form, which is saved per workspace.

```json
"settings": [
  { "key": "db_path", "label": "Database", "type": "string", "required": true, "default": "prints" },
  { "key": "interval", "label": "Minutes", "type": "number", "default": 5 },
  { "key": "notify", "label": "Tell me", "type": "boolean", "default": true },
  { "key": "mode", "label": "Mode", "type": "select", "options": ["fast", "careful"], "default": "fast" },
  { "key": "token", "label": "API token", "type": "string", "secret": true },
  { "key": "printers", "label": "Printers", "type": "list", "fields": [
      { "key": "name", "label": "Name", "type": "string", "required": true },
      { "key": "url", "label": "URL", "type": "string", "required": true },
      { "key": "api_key", "label": "API key", "type": "string", "secret": true }
  ] }
]
```

- **Values.** Defaults apply until the person saves something. Every value arrives as a string, defaults included (`"default": 200` arrives as `"200"`). `number` is any number, integer or not; there's no min or max, so check the value yourself (`settings::number` returns `None` for a missing or non-numeric value).
- **Keys** can't contain `.` or `:`.
- **Labels** are all the form shows: there's no help text or placeholder, so put a short hint in the label if it needs one. A value that isn't a plain number (`1/8 in`) needs a `string` setting.
- **Secret settings** (`"secret": true`) are kept encrypted on the server, never in the workspace or git, and never sent back to the browser. Your plugin sees them like any other setting.
- **Required.** `"required": true` is checked by the settings form (list fields too) before it saves. Values can still reach you empty (an old save, a script), so check them.
- **A `select` that isn't required** offers a blank choice, which arrives as `""`.
- **A `list` setting** is a list of items, each with an `id` hnotes gives it and your `fields`. Fields can be `string`, `number`, `boolean` or `select`, and take `required`, `default` (for new items) and `options` like any setting. The list arrives as a JSON array string, which `settings::list` parses. A list itself can't be secret, but its fields can; your plugin gets each item with its secret fields filled in. (A script saving settings sends a secret list field under `secrets` as `<list>.<field>:<item id>`, e.g. `calendars.url:c1`.)

Read settings with:
- `settings::get(key) -> Option<String>`
- `settings::bool(key)`, `settings::number(key)`
- `settings::list::<T>(key)`: deserialize the items into your own `#[derive(Deserialize)]` struct.
- `settings::all()`

Every value arrives as a string. No permission is needed.

## Talking to hnotes

Functions that call hnotes return `Result<…>` (the `settings::get`/`bool`/`number` shortcuts return `Option`). Paths are workspace-relative and `/`-separated, like `Projects/Log.md`.

**Workspace files** (`files`):
- `files::read(path)` / `files::read_string(path)`
- `files::read_range(path, offset, len)`: up to `len` bytes from byte `offset`, fewer at the end of the file, none past it. Works on files of any size; one call returns at most 32 MiB. hnotes 0.58+.
- `files::stat(path) -> Stat { size, modified_ms, is_dir }`: a file's size and last change (milliseconds since 1970) without reading it. hnotes 0.58+.
- `files::write(path, bytes_or_str)`: creates folders as needed.
- `files::list(folder)`: every file under `folder`, recursively (not folders), as sorted workspace-relative paths; `""` lists the whole workspace. At most 5,000 entries; a missing folder gives an empty list. With only `read_notes`, it lists notes only.

`files::read` returns the whole file and refuses one over 32 MiB. For big files, or to serve a file in pieces (a view can only take so much per call), use `files::stat` and `files::read_range`; the 3D model viewer does this. `data::read_range` and `data::stat` do the same for your own data.

Writing a note tells other plugins (a `note.created` or `note.saved` event).

**Your own data** (`data`, needs `plugin_storage`; see the note on overlapping calls above):
- `data::read`, `data::write`, `data::list`, `data::delete`
- `data::read_json::<T>(path) -> Result<Option<T>>` (`Ok(None)` when the file doesn't exist yet: `data::read_json::<Totals>("totals.json")?.unwrap_or_default()`) and `data::write_json`
- `data::update(path, |old: Option<&[u8]>| -> Result<Vec<u8>>)` and `data::update_json(path, |old: Option<T>| -> Result<T>)`: change a file safely while other calls may change it too. Your closure can run more than once (each time on the newest contents), so do the work there and nothing with side effects. Gives up with an error after 32 tries. Both return what was saved. Need hnotes 0.57 or later.
- `data::swap(path, expected: Option<&[u8]>, new) -> Result<bool>`: the step under `update`. It writes `new` only if the file still holds `expected` (`None`: only if it doesn't exist yet), and returns `Ok(false)` otherwise.

Your data is kept per workspace in `.hnotes/plugins/<id>/`. It isn't in git, and the person doesn't see it. Keep cursors, caches and state here. Paths are relative and `/`-separated, with no empty, `.` or `..` segment; subfolders (`cache/abc.json`) are created as needed.

A setting and some state together (manifest: `"permissions": ["plugin_storage"]`, a `wpm` number setting):

```rust
use hnotes_plugin::{data, settings, ui::CommandReply, Result};
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct Totals { words: u64 }

fn count_and_record(selection: &str) -> Result<CommandReply> {
    let wpm = settings::number("wpm").filter(|n| *n > 0.0).unwrap_or(200.0);
    let n = selection.split_whitespace().count() as u64;
    // update_json, not read + write: a second count at the same moment isn't lost.
    let totals = data::update_json("totals.json", |old: Option<Totals>| {
        let mut t = old.unwrap_or_default();
        t.words += n;
        Ok(t)
    })?;
    let minutes = (n as f64 / wpm).ceil();
    Ok(CommandReply::new().message(format!("{n} words, {minutes} min ({} counted so far)", totals.words)))
}
```

**Databases** (`db`):
A database `path` may be given with or without `.hnotesdb`.

- `db::exists(path)`
- `db::schema(path)`: `None` when there's no database at `path`. Otherwise `{ "name", "columns": [{ "id", "name", "type", "options"? }] }`, where `options` (select columns only) is an array of strings. Column ids are random in databases people made, so find columns by `name` and use their `id`s.
- `db::create(path, &json!({ "name": "Print History", "columns": [{ "id": "col_file", "name": "File", "type": "text" }] }))`: creates the database at exactly `path` (`.hnotesdb` is added). Column types are `text`, `number`, `select` (with `"options": [...]`), `multi_select`, `date` (`YYYY-MM-DD`), `checkbox`, `url` and `note_link`. Choose stable column ids.
- `db::insert(path, &json!({ "col_file": "benchy" }))`: returns the row (`{ "id", "fields" }`). Cells are keyed by column id; columns you leave out stay empty. Cell values: text, `url`, `date` (`"2026-12-19"`) and `note_link` (a note path) are strings; `number` is a JSON number; `checkbox` is `true`/`false`; `select` is a string and `multi_select` an array of strings. A select value isn't checked against the options, so use the option's exact spelling, or it shows as an unknown value.
- `db::update(path, row_id, &json!({ "col_file": "boat" }))`
- `db::query(path, "SELECT [File] FROM data WHERE [Status] = 'Failed'")`: one SQLite `SELECT`. The table is `data`, and columns are written as `[Name]` or by their id. Strings are in single quotes (double a `'` inside one); `IN (…)`, `LIKE`, `ORDER BY`, `LIMIT … OFFSET …` and SQLite's functions work. Returns `{ "columns": [{ "name", "col_id", "type", "options" }], "rows": [[…]], "injected_row_id" }`, at most 500 rows: page with `LIMIT`/`OFFSET`, or better, ask only for what you need (`WHERE [Link] IN ('…', '…')`). When `injected_row_id` is true, hnotes added the row id as the first cell of each row (a plain `SELECT` of one table's columns).

**Queries across notes** (`query`, needs the `query` permission): `hnotes_plugin::query("notes", "SELECT name FROM notes WHERE …")`. It works the same as a ```` ```query ```` block.

**The web** (`http`):

```rust
let resp = http::Request::get("https://example.com/api")
    .header("Accept", "application/json")
    .send()?;
if !resp.is_success() {
    return Err(format!("HTTP {}", resp.status).into());
}
let v: serde_json::Value = resp.json()?;
```

- Use `http::Request::post(url).json(&body)?` for JSON, `.body(text)` for text and `.bytes(&[u8])` for binary.
- Any method works (`http::Request::new("HEAD", url)`). Any HTTP status is `Ok`, including a `304` for your own `If-None-Match`/`If-Modified-Since`. Network errors are `Err` with the reason.
- `resp.headers` has the response headers, names in lower case, one value per name.
- `resp.bytes()` is the body exactly as sent; `resp.text()` decodes it as UTF-8 (lossily), so decode other charsets from the bytes yourself.
- hnotes follows up to 5 redirects, checking each against your permissions. A fetch with its redirects counts as one of your 64 requests.
- Each request times out after 15 seconds. The `User-Agent` is `hnotes-plugin/<version>` unless you set one.

**AI** (`use_ai`): `ai::complete(prompt) -> String`, using the person's provider. Your plugin never sees a key.

**The log**: `log::info("…")` (also `debug`, `warn` and `error`) writes to hnotes' server log, tagged with your plugin id.

## Adding to the app

### Commands

hnotes calls a command's endpoint when it's run from the `/` menu or the palette. Match on `req.ui()`:

```rust
Some(Ok(UiRequest::Slash(cmd))) | Some(Ok(UiRequest::Command(cmd))) => { … }
```

`cmd` has three fields:
- `command`: the id from your manifest.
- `note_path`: the open note, if any.
- `selection`: the selected text, as plain text (no Markdown symbols), possibly empty.

Answer with a `CommandReply`, which can do any of three things:
- `.insert(markdown)`: inserts Markdown after the selection. It never replaces the selection. At most 100,000 characters. Start a code block with a blank line (`"\n```model\n…"`) so it doesn't run into the paragraph.
- `.message(text)`: shows a short message (longer than 500 characters is cut short).
- `.open(path)`: opens a note.

A plain-text answer is shown as the message. An `Err` is shown as a message too: "<command label>: <error>".

### Code blocks

A fence with an `endpoint` gets `UiRequest::Fence(f)` (`language`, `source`, `note_path`) when the block is shown, and again shortly after each edit to it. hnotes reuses an answer for the same text in the same note for 5 minutes, so the drawing may depend on the text, the note, settings and outside data (a calendar, a feed), and is redrawn when those may have changed. Drawing can be called often: keep it quick and safe to repeat, and cache downloads in `data::` rather than fetching on every call. Answer with `FenceReply::Svg`, `FenceReply::Html` or `FenceReply::Error`. `Html` may hold inline `<svg>`s alongside tables and text. An error (or an `Err` from `handle`) is shown under the block as plain text, "<language> error: …", with its line breaks kept; errors aren't cached. `source` is the text inside the block, so its first line is line 1. Saving the plugin's settings redraws its blocks. Keep answers to a few MB: they're placed in the note.

The markup is placed inline in the note, so `fill="currentColor"` and the app's CSS variables follow the light or dark theme: `--color-text-primary`, `--color-text-secondary`, `--color-border-primary`, `--color-danger`, `--color-warning`, `--color-success`, `--font-sans` and `--font-mono`. Give each a fallback (`var(--color-text-secondary, currentColor)`). In SVG, put `var()` in a `style` attribute (`style="fill:var(--color-success)"`): presentation attributes like `fill="var(…)"` don't take variables. For a tint, use one of these colours with `fill-opacity`. Give an SVG a `width`/`height` or a `viewBox`; wide content scrolls sideways. Put any text from the note through `ui::escape` before adding it to markup.

hnotes cleans the markup before showing it. Ordinary HTML (headings, tables, lists, `<details>`) and SVG (shapes, paths, text, `transform`, `<g>`, `<defs>`, gradients and patterns used as `fill="url(#id)"`, `<title>`), with `id`, `class`, `role` and `aria-*`, are kept (`<use>` isn't). Ids are shared by the whole page, so make yours unique per drawing (add a hash of the source). Scripts, event handlers, `<style>` elements, frames, forms and outside images are removed. Inline `style="…"` attributes stay, unless they could load something (`url(…)`, `@import`, a backslash escape). `data:` images stay, and `http(s)` links open in a new tab. For anything interactive, use a view.

### Views

A view is one self-contained `.html` file in your zip. It can be a code block (`{ "language": "cutlist", "view": "views/cutlist.html" }`), a file viewer (`client.viewers`) or `client.settings_view`. One view can serve several of these: it tells them apart by `context.kind`.

A file viewer's frame fills the page below a bar with the file name, so `resize` does nothing there. It gets the file's workspace path as `context.path`; read the file through your server part (`read_files`, with `file_read_range` for big files).

hnotes shows a view in `<iframe sandbox="allow-scripts">`, with the policy `default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:`. Inside the frame:
- There are no cookies, no storage and no access to the page around it.
- Nothing can be loaded or fetched: inline your CSS and JS, and use `data:` URLs for images and fonts.
- No workers (the policy has no `worker-src`). WebGL, canvas, `DecompressionStream` and other in-page APIs work.
- The view talks to hnotes only with `postMessage`.
- The frame is made when the block scrolls into view and thrown away when the note closes or the block is redrawn, so don't count on it living long. A view has no storage, so it fetches its data again each time: keep that to a few calls.
- A view that takes the wheel (`preventDefault`, to zoom say) stops the note scrolling while the pointer is over it. Consider taking it only after a click, so people can scroll past the block.

Requests that carry an `id` get a reply:

```js
let next = 1;
const pending = new Map();
function ask(msg) {
  return new Promise((resolve, reject) => {
    const id = next++;
    pending.set(id, { resolve, reject });
    parent.postMessage({ hnotes: 1, id, ...msg }, '*');
  });
}
window.addEventListener('message', (e) => {
  const m = e.data;
  if (!m || m.hnotes !== 1) return;
  if (m.type === 'init') start(m.context);              // first message
  else if (m.type === 'update') redraw(m.source);       // code block edited
  else if (m.type === 'reply' && pending.has(m.id)) {
    const p = pending.get(m.id); pending.delete(m.id);
    m.ok ? p.resolve(m.result) : p.reject(new Error(m.error));
  }
});
parent.postMessage({ hnotes: 1, type: 'ready' }, '*'); // ask for init
```

| Message | Fields | What it does |
|---|---|---|
| `ready` | | hnotes answers `init` with `context`: `kind` (`fence`, `file` or `settings`), `plugin` and `theme`. A code-block view also gets `language`, `source` and `note_path`; a file view gets `path`. `theme` is an object of CSS custom properties (`{"--color-text-primary": "#1f2328", …}`): `--color-text-primary`/`-secondary`/`-tertiary`, `--color-text-link`, `--color-surface-primary` (the note background) and `-secondary`, `--color-surface-hover`, `--color-border-primary`/`-secondary`, `--color-primary`, `--color-primary-light`, `--color-danger`, `--color-success`, `--color-warning`, `--color-code-background`, `--color-code-text`, `--font-sans`, `--font-mono`, plus `color-scheme` (`light` or `dark`). Set the properties on `:root` and set `color-scheme` too (Chromium paints a frame whose scheme differs from the page's with an opaque backdrop). The theme is sent only with `init`. |
| `resize` | `height` | Sets the frame's height, 40–2000 px. Send `document.documentElement.getBoundingClientRect().height` after drawing (it includes margins and lets the frame shrink). |
| `call` | `endpoint`, `data` | Calls one of your endpoints (it must be in `server.endpoints`). Your plugin gets `UiRequest::View(v)` (`view`, `data`, `language` and `note_path` in a code block, `file_path` in a file view; those come from hnotes, not the view). Whatever it answers comes back as `result`, parsed if it's JSON; an `Err` comes back as `ok: false` with your error message. `data` may be at most 256 KiB of JSON; the answer can be up to the 32 MiB response limit (send binary as base64, `hnotes_plugin::base64`). At most 4 calls at once. |
| `getSettings` | | Settings view only. Returns `{ settings, secrets_set }`: the saved values or the defaults, and the names of saved secrets, never their values. |
| `saveSettings` | `settings`, `secrets` | Settings view only. Values must be strings. In `secrets`, a string sets a secret and `null` clears it. |
| `openNote` | `path` | Opens a workspace note. |
| `notify` | `message` | Shows a short toast. |

`update` carries only the new `source`; the rest of the context stays as `init` gave it.

If a view navigates its frame away, hnotes closes it.

## Schedules and events

**Schedules.** With `server.schedule`, your handler runs every `every_seconds` seconds (30 minimum) with `Trigger::Schedule`. It runs once per workspace that has the plugin enabled, with that workspace's settings. The first run comes one interval after hnotes starts or the plugin is installed. Ticks never overlap: if a run takes longer than the interval, the missed ticks are skipped (a command or other call can still run during a tick). Nobody sees a tick's answer, so an `Err` (or any status of 400 or more) is written to hnotes' server log as a warning.

**Events.** With `subscribe_events`, your handler runs with `Trigger::Event` when something changes in a workspace that has the plugin enabled. `req.event()` returns:

| `type` (`event.kind` in Rust) | Other fields |
|---|---|
| `note.created`, `note.saved` | `path`, `content` |
| `note.deleted` | `path` |
| `note.renamed` | `path`, `old_path` |
| `database.row_created`, `database.row_updated` | `path` (the `.hnotesdb`), `row_id`, `row` |
| `database.row_deleted` | `path`, `row_id` |
| `workspace.changed` | none: many files changed at once (a git pull or restore), so rescan |

The event JSON (the request `body`) is an object with `type`, the fields above and `source`. `source` says who made the change when it wasn't the person in the app: `mcp`, `ai`, `git` or `plugin:<id>`.

Delivery rules:
- Events arrive after the change and can't stop it; your answer is ignored.
- You don't get events for your own writes.
- Writes you make while handling an event raise no events.
- Event calls have no web or AI access. (Code-block, command and view calls do.)

## Limits

Each call (endpoint, tick or event) gets:
- 1,000,000,000 units of WASM fuel (roughly one unit per instruction: parsing a few megabytes of XML or ICS fits easily, re-parsing it in a loop may not);
- 256 MiB of memory;
- 10,000 host calls, 64 HTTP requests (15 seconds each) and 120 seconds.

Past those, host calls fail with `Error::Limit`, and running out of fuel stops the call. Files, HTTP bodies and responses are limited to 32 MiB each.

## Testing and debugging

- **Unit tests.** Keep your logic in plain functions and test them with `cargo test`. Off WASM, every `hnotes_plugin` function returns `Error::Failed("not running inside hnotes")`.
- **Endpoints.** Call your endpoints with `curl` (see Quick start). A failed call answers with `{"error": …}`.
- **Logs.** `log::*` messages and panics show up in hnotes' server log, tagged with your plugin id.
- **Failed host calls.** When a host call fails, the error message says why, for example `needs the 'read_files' permission` or `'…' names a hidden or empty path segment`.

## Publishing in the store

The store's source is a separate repository, `agentnoise/hnotes-plugins`. To list a plugin, open a pull request there that adds `plugins/<id>/` with your manifest, the `server/` crate (with its `Cargo.lock`, depending on the SDK as `path = "../../../sdk"`), your views, a `README.md` and a `store.json` (author, category, minimum hnotes version). CI builds the zip from your source, runs `hnotes-backend check-plugin` on it, and a maintainer reviews the code before it's published in the signed index. The repository's README has the details and the commands to run the same checks yourself.

`check-plugin` is worth running on any plugin: it installs the zip the way hnotes does and warns about permissions you ask for but never use, and host functions you call without the permission they need.

## Without Rust: the raw interface

Any language that compiles to plain WASM (no WASI needed) can implement v1 directly.

**The plugin exports:**
- `memory` (other exports, like Rust's `__data_end`/`__heap_base`, are ignored)
- `hnotes_alloc(len: i32) -> i32`: returns the address of `len` free bytes, or 0. hnotes calls it to hand you data. A bump allocator is fine, because each call gets a fresh instance.
- `hnotes_handle(ptr: i32, len: i32) -> i64`: the request envelope is at `ptr`, as UTF-8 JSON: `{ "interface": 1, "plugin", "trigger": "http" | "schedule" | "event", "method", "path", "body", "now_ms" }` (`now_ms`: the time, milliseconds since 1970 UTC; missing from hosts before 0.56). Return `(ptr << 32) | len` of your response body, `0` for an empty one, or a negative number to fail the call (HTTP 500).

**Host functions** are imported from the module `hnotes_v1`. Every one returns an `i64`, one of:
- `(ptr << 32) | len` of bytes hnotes allocated with your `hnotes_alloc`;
- `0`: success with no bytes;
- a negative error code.

| Code | Meaning |
|---|---|
| -1 | failed |
| -2 | not found |
| -3 | permission denied |
| -4 | over the call's limits |
| -5 | invalid input |
| -6 | too large |
| -7 | conflict: `file_swap`'s file changed since it was read |

After an error, `last_error()` returns the message.

| Function | Parameters (`i32` unless noted) | Returns |
|---|---|---|
| `last_error()` | | message |
| `log(level, msg)` | level 0 debug, 1 info, 2 warn, 3 error | 0 |
| `settings()` | | JSON object of strings |
| `set_status(code)` | HTTP status for this answer | 0 |
| `file_read(space, path)` | space 0 = workspace, 1 = your data | bytes |
| `file_write(space, path, data)` | | 0 |
| `file_list(space, folder)` | | JSON array of paths |
| `file_delete(space, path)` | space 1 only | 0 |
| `file_read_range(space, path, offset: i64, len)` | hnotes 0.58+ | bytes |
| `file_stat(space, path)` | hnotes 0.58+ | JSON `{size, modified_ms, is_dir}` |
| `file_swap(space, path, expected, new)` | space 1 only; `expected` length -1 = the file must not exist yet. hnotes 0.57+ | 0, or -7 |
| `db_schema(path)` | | schema JSON |
| `db_query(path, sql)` | | query JSON |
| `db_create(path, schema_json)` | | 0 |
| `db_insert(path, fields_json)` | | row JSON |
| `db_update(path, row_id, fields_json)` | | row JSON |
| `query(request_json)` | `{ "from", "sql" }` | query JSON |
| `http_fetch(request_json)` | `{ "url", "method"?, "headers"?: {…}, "body"? \| "body_base64"? }` | `{ "status", "headers", "body" \| "body_base64" }` |
| `ai_complete(prompt)` | | text |

In the table, every string or byte parameter is passed as two `i32`s, a pointer and a length: `file_write(space, path, data)` is `file_write(space, path_ptr, path_len, data_ptr, data_len)`.

v1 is frozen: functions are never removed or changed, though new ones may be added. A plugin that imports a function its hnotes doesn't have is refused at install, with a message naming the function.

A complete v1 plugin in WebAssembly text format. Whatever is called, it answers `{"message":"hello"}`, which a command shows as a message:

```wat
(module
  (memory (export "memory") 1)
  (data (i32.const 16) "{\"message\":\"hello\"}")   ;; 19 bytes at address 16
  (global $next (mut i32) (i32.const 1024))

  ;; Bump allocator: hand out the next bytes, growing the memory when needed.
  (func (export "hnotes_alloc") (param $len i32) (result i32)
    (local $ptr i32)
    (local.set $ptr (global.get $next))
    (global.set $next (i32.add (global.get $next) (local.get $len)))
    (block $done
      (loop $grow
        (br_if $done
          (i32.le_u (global.get $next) (i32.mul (memory.size) (i32.const 65536))))
        (if (i32.eq (memory.grow (i32.const 1)) (i32.const -1))
          (then (return (i32.const 0))))
        (br $grow)))
    (local.get $ptr))

  ;; The request envelope is at $ptr; this plugin doesn't read it.
  (func (export "hnotes_handle") (param $ptr i32) (param $len i32) (result i64)
    (i64.or
      (i64.shl (i64.const 16) (i64.const 32))   ;; address of the answer
      (i64.const 19))))                         ;; its length
```

Turn it into WASM with `wat2wasm index.wat -o index.wasm` (from WABT) or `wasm-tools parse index.wat -o index.wasm`.

## Checklist

- `server.interface` is `1`, and the crate type is `cdylib`.
- Every endpoint named in `client` and in `schedule` is listed in `server.endpoints`.
- You ask only for the permissions you use. Notes need `read_notes`/`write_notes`; other files need `read_files`/`write_files`; your own state needs `plugin_storage`.
- State lives in `data::`, not in memory or in workspace files.
- Database cells are keyed by column id.
- Views are single files with no outside URLs.
- The zip contains `manifest.json` at the root, the WASM at the path in `server.wasm`, and every view.
- `hnotes-backend check-plugin <zip>` passes without warnings.
