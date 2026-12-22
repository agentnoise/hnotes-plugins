# Moonraker Print Sync (hnotes plugin)

Polls one or more Moonraker (Klipper) print servers and syncs every
finished print into a hnotes `.hnotesdb` database so you can track
success / failure rates, durations, filament use, and per-printer
history.

Replaces the standalone `klipper_siyuan_sync.py` script with a real
hnotes plugin running inside the same backend container.

## Permissions

| Permission | Why |
|---|---|
| `http_fetch` | Talks to Moonraker over HTTP. |
| `local_http_fetch` | Moonraker lives on the LAN (`192.168.x.x:7125`), which the default SSRF guard blocks. This permission whitelists the carve-out for the plugin. |
| `read_databases` + `write_databases` | Creates the print-history database on first run, inserts a row per finished print, and reads it back to avoid duplicates. |
| `plugin_storage` | Keeps the per-printer "last seen job" cursor in the plugin's own data (not in your notes). |

## Configuration

Install the plugin once (Settings → Plugins → Install plugin → pick
the plugin's zip). It is then enabled and set up **per workspace**:
open the workspace the prints should go to, click **Enable**, then the
⚙️ gear on the plugin card to open its settings. hnotes draws the form
from the manifest (the plugin ships no app code, §81). Settings are saved
in that workspace (`.hnotes/config/plugins.json`).

1. **Database path** — relative to the workspace, no extension. Default
   `print-history` → produces `<workspace>/print-history.hnotesdb`.
2. **Printers** — click *+ Add* and fill in:
   - **Name** — e.g. `Voron 2.4`.
   - **Moonraker URL** — `http://192.168.1.50:7125`.
   - **API key** — optional, only needed if Moonraker's
     `[authorization]` module is enabled. Kept on the hnotes server
     (encrypted), never in the workspace or git; the field shows
     "Saved" once one is set. Removing a printer drops its key.
3. Click **Save**.

The scheduler polls every 60 seconds, for each workspace that has the
plugin enabled. To poll right away, run **Moonraker: sync printers now**
from the command palette (⌘/).

Upgrading from 1.x: the printer list moved from the `printers_json`
setting (edited by the old Configure panel) to the `printers` list
setting. The plugin still reads `printers_json` and the old
`printer_key:<id>` keys while `printers` is empty, so syncing keeps
working; re-enter the printers in the form to move them over.

## What gets synced

For each finished print Moonraker reports, the plugin appends a row
with these typed cells:

| Column | Type | Source |
|---|---|---|
| File | text | `filename` with path stripped and `.gcode` removed |
| Printer | select | printer name (options match the configured list at DB creation time) |
| Status | select | `Success` for `completed`, `Failed` for `cancelled` / `error` / `klippy_shutdown` / `interrupted` |
| Status detail | text | raw Moonraker status when the print failed |
| Start | date | `start_time` |
| End | date | `end_time` |
| Duration (min) | number | `total_duration / 60` |
| Filament (m) | number | `filament_used / 1000` |

## State file

The plugin keeps a cursor per printer in its own data, at
`<workspace>/.hnotes/plugins/moonraker-sync/state/<db_path>.json`. If it's
missing while the database exists, the next poll re-reads each printer's
last 50 jobs and adds the finished ones the database doesn't have yet (same
file, printer and dates count as the same print). A printer added later
starts from its newest job, like a first run.

Versions before 3.0 kept it at `<workspace>/<db_path>-state.json`. That file
isn't used any more and can be deleted; 3.0 rebuilds its cursor from the
database without adding duplicates.

## Known limitations (v1)

- **Material type column is not included** — Moonraker's history
  payload doesn't carry it. You can add a Material column to the DB
  by hand later.
- **Database schema is fixed at creation time.** If you add a new
  printer later, its rows insert correctly but the `Printer` column's
  select-pill options won't include the new name. Edit the column
  options in the hnotes UI to fix.
- **Single workspace** — all printers' rows land in the same DB. If
  you need printers in different workspaces, that's a future
  extension.
- **First run is a bookmark.** Existing print history is not
  back-filled; only prints finished *after* enabling the plugin sync.

## Build

Run these from the repository's top folder. You need Python 3.11+ and Rust (rustup installs the pinned toolchain on first use).

```sh
(cd plugins/moonraker-sync/server && cargo test)   # unit tests
python3 tools/registry.py build plugins/moonraker-sync --out dist
```
