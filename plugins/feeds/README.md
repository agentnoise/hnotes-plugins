# Feeds → Sources

An hnotes plugin (id `feeds`) that reads RSS and Atom feeds every 30 minutes and adds each new item to your **Sources** database as something to read.

For every new item it adds one row:

| Column | Value |
|---|---|
| Title | the item's title (its link if it has none) |
| Status | To read |
| Type | the feed's type, else the default type (Article) |
| Author | the item's author, else the feed's name |
| Link | the item's link |

Note, Started, Finished and Rating are left empty. Columns are found by name (any case). If Type or Author is missing from the database that field is skipped. If Title, Status or Link is missing, nothing is added and the check reports an error.

The plugin never creates the database. If there is none at the configured path, the check says so: create it from the Today page (the "Sources" section), or point the plugin at your database in its settings.

## Using it

- It checks every 1800 seconds (30 minutes) in each workspace where it is enabled. The first scheduled check runs 30 minutes after hnotes starts or the plugin is installed.
- To check straight away, run **Feeds: check now** from the command palette. It answers with something like `Feeds: 3 new items; failed: My blog (HTTP 404)`.
- Items are added oldest first. The plugin reads RSS 2.0, RSS 1.0 (RDF) and Atom, including CDATA, HTML entities, and Latin-1/Windows-1252 feeds.
- **No duplicates.** Each feed's item ids are remembered (the last 500, or the whole feed if it is longer) in the plugin's own data. Items whose link is already in the database's Link column are skipped as well, so clearing the plugin's data won't add anything twice.
- If one feed fails (a bad URL, an HTTP error, something that isn't a feed), the others are still checked. The failure goes to hnotes' server log and appears in the command's answer.
- It sends `If-None-Match`/`If-Modified-Since`, so a feed that hasn't changed costs almost nothing.

## Settings

| Key | Type | Default | Meaning |
|---|---|---|---|
| `feeds` | list: `name` (required), `url` (required), `type` (optional select) | none | The feeds to read. Leave `type` empty to use the default type. |
| `db_path` | string | `Learning/sources.hnotesdb` | Path of the Sources database in the workspace. |
| `default_type` | select: Book, Article, Video, Course, Paper, Podcast | `Article` | Type for feeds that don't set their own. |
| `first_run_items` | number | `5` | On a feed's first check, add at most this many of its newest items. `0` adds none and only remembers what's already in the feed. |

## Permissions

- `http_fetch`: download the feeds (public addresses only).
- `read_databases`: look up the Sources columns and the links already in the database.
- `write_databases`: add the rows.
- `plugin_storage`: remember which items each feed has already given.

## Building

Run these from the repository's top folder. You need Python 3.11+ and Rust (rustup installs the pinned toolchain on first use).

```sh
(cd plugins/feeds/server && cargo test)   # unit tests: parsing, dedupe, row mapping
python3 tools/registry.py build plugins/feeds --out dist
```

Install the zip from `dist/` in Settings → Plugins → Install plugin, enable it, and add your feeds in its settings.

To run a check from a script:

```sh
curl -X POST "http://localhost:8080/api/v1/plugins/feeds/check?root=/path/to/workspace" \
  -H "Authorization: Bearer hn_…"
```

It answers with `{ "message", "added", "feeds": [{ "name", "url", "added", "error" }] }`.

## Limits

One check can make at most 64 web requests (redirects may count too), and feeds are checked in list order. Feeds past that point are reported as "not checked" on every pass, so keep the list under about 60 feeds.
