//! Feeds → Sources: reads RSS and Atom feeds on a schedule and adds new items
//! to the Sources database as things to read.
//!
//! All host calls live in this file; the parsing and the decisions are plain
//! functions in `parse` and `logic`, tested natively.

mod logic;
mod parse;

use hnotes_plugin::ui::{CommandReply, UiRequest};
use hnotes_plugin::{data, db, http, json, log, settings, Error, Request, Response, Result, Trigger, Value};
use logic::{Columns, FeedSetting, FeedState};
use std::collections::HashSet;

hnotes_plugin::entry!(handle);

const DEFAULT_DB: &str = "Learning/sources.hnotesdb";
const USER_AGENT: &str = "hnotes-feeds/1.0";
const ACCEPT: &str =
    "application/rss+xml, application/atom+xml, application/rdf+xml;q=0.9, application/xml;q=0.8, text/xml;q=0.8, */*;q=0.5";
/// Links looked up in the database per query.
const LINK_CHUNK: usize = 50;

fn handle(req: Request) -> Result<Response> {
    match req.ui() {
        // "Feeds: check now" (or the same endpoint from the / menu).
        Some(Ok(UiRequest::Command(_) | UiRequest::Slash(_))) => {
            let message = match run_check() {
                Ok(out) => out.message,
                Err(e) => format!("Feeds: {}", e.message()),
            };
            Ok(CommandReply::new().message(message).into())
        }
        Some(Ok(_)) => Err("Feeds has no code blocks or views".into()),
        Some(Err(e)) => Err(e),
        None => match req.trigger {
            Trigger::Schedule => match run_check() {
                Ok(out) => {
                    if out.added > 0 || !out.failed.is_empty() {
                        log::info(&out.message);
                    }
                    Ok(out.to_json().into())
                }
                Err(e) => {
                    log::warn(format!("check skipped: {}", e.message()));
                    Err(e)
                }
            },
            // A script or curl calling `check` directly.
            Trigger::Http => run_check().map(|out| out.to_json().into()),
            Trigger::Event => Ok(Response::empty()),
        },
    }
}

/// What one check did.
struct Outcome {
    added: usize,
    failed: Vec<(String, String)>,
    feeds: Vec<Value>,
    message: String,
}

impl Outcome {
    fn to_json(&self) -> Value {
        json!({ "message": self.message, "added": self.added, "feeds": self.feeds })
    }
}

fn run_check() -> Result<Outcome> {
    let feeds: Vec<FeedSetting> = settings::list("feeds")?;
    if feeds.is_empty() {
        return Ok(Outcome {
            added: 0,
            failed: Vec::new(),
            feeds: Vec::new(),
            message: "Feeds: no feeds set up yet (add them in the plugin's settings)".into(),
        });
    }

    let db_path = settings::get("db_path").map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    let db_path = db_path.unwrap_or_else(|| DEFAULT_DB.to_string());
    let Some(schema) = db::schema(&db_path)? else {
        return Err(Error::new(format!(
            "there is no Sources database at '{db_path}'. Create it from the Today page (the \"Sources\" section), \
             or set the database path in the plugin's settings."
        )));
    };
    let cols = logic::find_columns(&schema).map_err(|e| Error::new(format!("{e} ('{db_path}')")))?;
    let default_type = settings::get("default_type");
    let first_run = settings::number("first_run_items").map(|n| n.clamp(0.0, 500.0) as usize).unwrap_or(5);

    let mut out = Outcome { added: 0, failed: Vec::new(), feeds: Vec::new(), message: String::new() };
    let mut out_of_limits = false;
    for feed in &feeds {
        let name = if feed.name.trim().is_empty() { feed.url.trim() } else { feed.name.trim() }.to_string();
        let (added, error) = if out_of_limits {
            (0, Some("not checked: this check ran out of its limits".to_string()))
        } else {
            let kind = logic::feed_type(feed.kind.as_deref(), default_type.as_deref());
            let (added, err) = check_feed(feed, &name, &db_path, &cols, kind, first_run);
            if let Some(e) = &err {
                log::warn(format!("feed '{name}' ({}): {}", feed.url.trim(), e.message()));
                out_of_limits = matches!(e, Error::Limit(_));
            }
            (added, err.map(|e| e.message().to_string()))
        };
        out.added += added;
        out.feeds.push(json!({ "name": name, "url": feed.url.trim(), "added": added, "error": error }));
        if let Some(e) = error {
            out.failed.push((name, e));
        }
    }
    out.message = logic::summary(out.added, &out.failed);
    Ok(out)
}

/// Check one feed: how many rows it added, and what went wrong (if anything;
/// rows added before the error stay added).
fn check_feed(
    feed: &FeedSetting,
    name: &str,
    db_path: &str,
    cols: &Columns,
    kind: &str,
    first_run: usize,
) -> (usize, Option<Error>) {
    let mut added = 0;
    let err = check_feed_inner(feed, name, db_path, cols, kind, first_run, &mut added).err();
    (added, err)
}

fn check_feed_inner(
    feed: &FeedSetting,
    name: &str,
    db_path: &str,
    cols: &Columns,
    kind: &str,
    first_run: usize,
    added: &mut usize,
) -> Result<()> {
    let url = feed.url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(Error::new("the URL must start with http:// or https://"));
    }
    let state_path = logic::state_file(url);
    let state: Option<FeedState> = data::read_json(&state_path)?;

    let mut req = http::Request::get(url).header("User-Agent", USER_AGENT).header("Accept", ACCEPT);
    if let Some(st) = &state {
        if let Some(etag) = &st.etag {
            req = req.header("If-None-Match", etag.clone());
        }
        if let Some(lm) = &st.last_modified {
            req = req.header("If-Modified-Since", lm.clone());
        }
    }
    let resp = req.send()?;
    if resp.status == 304 {
        return Ok(());
    }
    if !resp.is_success() {
        return Err(Error::new(format!("HTTP {}", resp.status)));
    }
    let items = logic::oldest_first(parse::parse_feed(&parse::decode(resp.bytes())).map_err(Error::new)?);
    let fresh = logic::new_items(&items, state.as_ref(), first_run);

    // Items not yet added; whatever is left here when we stop is tried again
    // next time.
    let mut pending: HashSet<String> = fresh.iter().map(|i| i.key().to_string()).collect();
    let result = (|| -> Result<()> {
        if fresh.is_empty() {
            return Ok(());
        }
        let links: Vec<&str> = fresh.iter().map(|i| i.link.trim()).filter(|l| !l.is_empty()).collect();
        let mut in_db = existing_links(db_path, &cols.link.name, &links)?;
        for item in &fresh {
            let link = item.link.trim();
            if link.is_empty() || !in_db.contains(link) {
                db::insert(db_path, &logic::row_for(item, cols, kind, name))?;
                *added += 1;
                if !link.is_empty() {
                    in_db.insert(link.to_string());
                }
            }
            pending.remove(item.key());
        }
        Ok(())
    })();

    let old = state.map(|s| s.seen).unwrap_or_default();
    let done = result.is_ok();
    let header = |h: &str| if done { resp.headers.get(h).cloned() } else { None };
    let new_state = FeedState {
        url: url.to_string(),
        seen: logic::remember(&items, &old, &pending),
        // Only trust the cache headers when everything was added; otherwise
        // the next check must fetch the feed again to retry the rest.
        etag: header("etag"),
        last_modified: header("last-modified"),
    };
    let saved = data::write_json(&state_path, &new_state);
    result?;
    saved
}

/// Which of `links` are already in the database's Link column.
fn existing_links(db_path: &str, link_col: &str, links: &[&str]) -> Result<HashSet<String>> {
    let mut found = HashSet::new();
    for chunk in links.chunks(LINK_CHUNK) {
        match db::query(db_path, &logic::links_query(link_col, chunk)) {
            Ok(v) => found.extend(logic::strings_in(&v)),
            Err(e @ Error::Limit(_)) => return Err(e),
            Err(e) => {
                // Fall back to reading the column (the host returns at most
                // 500 rows) if the lookup itself was refused.
                log::warn(format!("link lookup failed ({}); reading the whole Link column", e.message()));
                let all = db::query(db_path, &format!("SELECT [{}] FROM data", link_col.replace(']', "")))?;
                let all = logic::strings_in(&all);
                return Ok(links.iter().filter(|l| all.contains(**l)).map(|l| l.to_string()).collect());
            }
        }
    }
    Ok(found)
}
