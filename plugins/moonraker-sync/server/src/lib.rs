//! moonraker-sync-plugin: syncs finished 3D prints from Moonraker (Klipper)
//! servers into an hnotes database. Built on the `hnotes-plugin` helper
//! library (host interface v1).
//!
//! It runs every 60 s (`server.schedule`), and when the "Moonraker: sync
//! printers now" palette command calls `poll`. Each call:
//!
//!   1. reads this workspace's settings: `db_path`, the `printers` list
//!      (each printer's secret `api_key` filled in by hnotes) and
//!      `first_run_limit`;
//!   2. creates the database at `db_path` on the first run;
//!   3. loads its state (printer id → last Moonraker job seen) from its own
//!      data, `state/<db_path>.json`;
//!   4. for each printer, fetches `/server/history/list` and adds a row per
//!      newly finished job;
//!   5. saves the state and answers with a short summary (shown as the
//!      command's message).
//!
//! Without saved state (first run, or after the move from the 1.x/2.0 state
//! file) and an existing database, jobs already in the database are skipped
//! (matched on file, printer, start and end), so nothing is added twice.

use hnotes_plugin::{data, db, http, json, settings, Request, Response, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

hnotes_plugin::entry!(handle);

// ── Settings & printer model ─────────────────────────────────────────────

#[derive(Deserialize, Debug, Clone)]
struct Printer {
    id: String,
    name: String,
    url: String,
    #[serde(default)]
    api_key: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
struct MoonrakerJob {
    job_id: String,
    #[serde(default)]
    filename: String,
    #[serde(default)]
    status: String,
    // Moonraker emits `null` for these fields on in-progress jobs (start_time
    // may be set, end_time and totals are not). `Option<f64>` accepts both
    // `null` and missing without a custom deserializer.
    #[serde(default)]
    start_time: Option<f64>,
    #[serde(default)]
    end_time: Option<f64>,
    #[serde(default)]
    total_duration: Option<f64>,
    #[serde(default)]
    filament_used: Option<f64>,
}

#[derive(Deserialize, Debug)]
struct MoonrakerHistoryResp {
    result: MoonrakerHistoryResult,
}

#[derive(Deserialize, Debug)]
struct MoonrakerHistoryResult {
    #[serde(default)]
    jobs: Vec<MoonrakerJob>,
}

// ── Status mapping ───────────────────────────────────────────────────────

const FINISHED_STATES: &[&str] = &[
    "completed",
    "cancelled",
    "error",
    "klippy_shutdown",
    "interrupted",
];

fn map_status(raw: &str) -> (&'static str, &str) {
    match raw {
        "completed" => ("Success", ""),
        s if FINISHED_STATES.contains(&s) => ("Failed", s),
        _ => ("Failed", raw),
    }
}

// ── Database schema ──────────────────────────────────────────────────────

/// Build the schema JSON for `hnotes_database_create`. Printer-name options
/// come from the current printer list — see §40C in the goal file for the
/// "static schema" trade-off.
fn build_schema_json(printers: &[Printer]) -> Value {
    let printer_options: Vec<String> = printers.iter().map(|p| p.name.clone()).collect();
    serde_json::json!({
        "name": "Print History",
        "columns": [
            { "id": "col_file", "name": "File", "type": "text" },
            { "id": "col_printer", "name": "Printer", "type": "select",
              "options": printer_options },
            { "id": "col_status", "name": "Status", "type": "select",
              "options": ["Success", "Failed"] },
            { "id": "col_status_detail", "name": "Status detail", "type": "text" },
            { "id": "col_start", "name": "Start", "type": "date" },
            { "id": "col_end", "name": "End", "type": "date" },
            { "id": "col_duration_min", "name": "Duration (min)", "type": "number" },
            { "id": "col_filament_m", "name": "Filament (m)", "type": "number" },
        ],
    })
}

/// Project a Moonraker job into the row-JSON shape `hnotes_database_create_row`
/// expects. Cells absent from the JSON keep their default (empty) values.
fn build_row_json(job: &MoonrakerJob, printer: &Printer) -> String {
    let display_name = job
        .filename
        .rsplit('/')
        .next()
        .unwrap_or(&job.filename)
        .trim_end_matches(".gcode")
        .trim_end_matches(".GCODE")
        .to_string();
    let (status, detail) = map_status(&job.status);

    let mut row = serde_json::Map::new();
    row.insert(
        "col_file".into(),
        serde_json::Value::String(display_name),
    );
    row.insert(
        "col_printer".into(),
        serde_json::Value::String(printer.name.clone()),
    );
    row.insert(
        "col_status".into(),
        serde_json::Value::String(status.to_string()),
    );
    if !detail.is_empty() {
        row.insert(
            "col_status_detail".into(),
            serde_json::Value::String(detail.to_string()),
        );
    }
    if let Some(t) = job.start_time {
        if t > 0.0 {
            row.insert(
                "col_start".into(),
                serde_json::Value::String(unix_to_iso_date(t)),
            );
        }
    }
    if let Some(t) = job.end_time {
        if t > 0.0 {
            row.insert(
                "col_end".into(),
                serde_json::Value::String(unix_to_iso_date(t)),
            );
        }
    }
    if let Some(d) = job.total_duration {
        if d > 0.0 {
            row.insert(
                "col_duration_min".into(),
                serde_json::json!(round1(d / 60.0)),
            );
        }
    }
    if let Some(f) = job.filament_used {
        if f > 0.0 {
            row.insert(
                "col_filament_m".into(),
                serde_json::json!(round2(f / 1000.0)),
            );
        }
    }
    serde_json::Value::Object(row).to_string()
}

fn round1(n: f64) -> f64 {
    (n * 10.0).round() / 10.0
}

fn round2(n: f64) -> f64 {
    (n * 100.0).round() / 100.0
}

/// Format a Unix epoch second as `YYYY-MM-DD` (matches hnotes' date column
/// rendering, which strips time of day). Implemented without `chrono` to
/// keep the WASM binary small. Algorithm: convert seconds → days since
/// 1970-01-01, then walk a Gregorian-calendar tabulation.
fn unix_to_iso_date(epoch_seconds: f64) -> String {
    let secs = epoch_seconds as i64;
    let days = (secs / 86_400) as i32;
    let (y, m, d) = days_to_ymd(days);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn days_to_ymd(mut days: i32) -> (i32, u32, u32) {
    let mut y = 1970i32;
    loop {
        let year_days = if is_leap(y) { 366 } else { 365 };
        if days < year_days {
            break;
        }
        days -= year_days;
        y += 1;
    }
    let mut m = 1u32;
    loop {
        let mdays = days_in_month(y, m) as i32;
        if days < mdays {
            break;
        }
        days -= mdays;
        m += 1;
    }
    (y, m, (days + 1) as u32)
}


// ── State ────────────────────────────────────────────────────────────────

/// Printer id → the newest Moonraker job id already handled.
type State = BTreeMap<String, String>;

fn state_path(db_path: &str) -> String {
    format!("state/{}.json", db_path.trim_end_matches(".hnotesdb"))
}

#[derive(serde::Serialize, Deserialize, Default)]
struct StateFile {
    #[serde(default)]
    printers: BTreeMap<String, String>,
}

/// The rows already in the database, as [`job_key`]s.
fn existing_keys(db_path: &str) -> Result<BTreeSet<JobKey>> {
    let q = db::query(
        db_path,
        "SELECT col_file, col_printer, col_start, col_end FROM data ORDER BY _position DESC LIMIT 500",
    )?;
    let mut keys = BTreeSet::new();
    for row in q["rows"].as_array().into_iter().flatten() {
        let Some(cells) = row.as_array() else { continue };
        // An editable query carries the row id first: take the last four.
        let c = &cells[cells.len().saturating_sub(4)..];
        let s = |i: usize| c.get(i).and_then(Value::as_str).unwrap_or("").to_string();
        keys.insert((s(0), s(1), s(2), s(3)));
    }
    Ok(keys)
}

/// (file, printer, start date, end date): what tells two print rows apart
/// when there's no saved job id.
type JobKey = (String, String, String, String);

fn job_key(row: &Value) -> JobKey {
    let s = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    (s("col_file"), s("col_printer"), s("col_start"), s("col_end"))
}

// ── Moonraker ────────────────────────────────────────────────────────────

fn fetch_history(printer: &Printer, limit: usize) -> std::result::Result<Vec<MoonrakerJob>, String> {
    let url = format!("{}/server/history/list?limit={}", printer.url.trim_end_matches('/'), limit);
    let mut req = http::Request::get(url);
    if let Some(k) = printer.api_key.as_deref().filter(|k| !k.is_empty()) {
        req = req.header("Authorization", format!("Token {k}"));
    }
    let resp = req.send().map_err(|e| e.to_string())?;
    if !resp.is_success() {
        return Err(format!("HTTP {}", resp.status));
    }
    resp.json::<MoonrakerHistoryResp>().map(|r| r.result.jobs).map_err(|e| {
        let head: String = resp.text().chars().take(120).collect();
        format!("unexpected reply ({e}): {head:?}")
    })
}

/// Pick the new finished jobs from the Moonraker response. Returns them in
/// **chronological** order (oldest first) so the database rows insert in the
/// order they completed.
fn pick_new_jobs<'a>(jobs: &'a [MoonrakerJob], last_seen: Option<&str>) -> Vec<&'a MoonrakerJob> {
    let mut out: Vec<&MoonrakerJob> = Vec::new();
    for job in jobs {
        if Some(job.job_id.as_str()) == last_seen {
            break;
        }
        if FINISHED_STATES.contains(&job.status.as_str()) {
            out.push(job);
        }
    }
    out.reverse();
    out
}

// ── Entry point ──────────────────────────────────────────────────────────

fn handle(_req: Request) -> Result<Response> {
    let all = settings::all()?;
    let db_path = settings::get("db_path").ok_or("Set the database path in the plugin's settings")?;
    let printers = parse_printers(all.get("printers").map(String::as_str), all.get("printers_json").map(String::as_str), &all)?;
    if printers.is_empty() {
        return Ok(json!({ "message": "Moonraker: no printers set up yet" }).into());
    }
    let first_run_limit: usize = settings::number("first_run_limit").map_or(0, |n| n.max(0.0) as usize);

    let created = !db::exists(&db_path)?;
    if created {
        db::create(&db_path, &build_schema_json(&printers))?;
    }
    let saved = data::read_json::<StateFile>(&state_path(&db_path))?;
    // No state at all for a database that already exists (the state was
    // deleted, or kept in the workspace by versions before 3.0): catch up on
    // recent prints, skipping the ones the database already has.
    let catch_up = saved.is_none() && !created;
    let mut state: State = saved.unwrap_or_default().printers;
    let mut known: Option<BTreeSet<JobKey>> = None;

    let mut inserted = 0u32;
    let mut problems: Vec<String> = Vec::new();
    for printer in &printers {
        let last_seen = state.get(&printer.id).cloned();
        let backfill = last_seen.is_none() && first_run_limit > 0;
        let jobs = match fetch_history(printer, if backfill { first_run_limit } else { 50 }) {
            Ok(j) => j,
            Err(e) => {
                problems.push(format!("{}: {e}", printer.name));
                continue;
            }
        };
        let new: Vec<&MoonrakerJob> = match &last_seen {
            Some(id) => pick_new_jobs(&jobs, Some(id)),
            // First run for this printer: backfill, catch up, or only
            // bookmark the newest job.
            None if backfill || catch_up => pick_new_jobs(&jobs, None),
            None => Vec::new(),
        };
        if last_seen.is_none() && !created && known.is_none() {
            known = Some(existing_keys(&db_path)?);
        }
        for job in new {
            let row = build_row_json(job, printer);
            let row: Value = serde_json::from_str(&row)?;
            if known.as_ref().is_some_and(|k| k.contains(&job_key(&row))) {
                continue;
            }
            db::insert(&db_path, &row)?;
            inserted += 1;
        }
        if let Some(newest) = jobs.first() {
            state.insert(printer.id.clone(), newest.job_id.clone());
        }
    }
    data::write_json(&state_path(&db_path), &StateFile { printers: state })?;

    let mut message = match inserted {
        0 => "Moonraker: no new prints".to_string(),
        1 => "Moonraker: 1 new print".to_string(),
        n => format!("Moonraker: {n} new prints"),
    };
    if !problems.is_empty() {
        message.push_str(&format!(" ({} printer(s) unreachable)", problems.len()));
        for p in &problems {
            hnotes_plugin::log::warn(p);
        }
    }
    Ok(json!({ "message": message, "inserted": inserted, "problems": problems }).into())
}

/// The printers to poll. hnotes 0.53+ (§81) gives the `printers` list setting
/// with each item's secret `api_key` already filled in. Older configs kept a
/// `printers_json` string and `printer_key:<id>` secrets; those are still read
/// when `printers` is empty.
fn parse_printers(
    printers: Option<&str>,
    printers_json: Option<&str>,
    settings: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<Printer>, String> {
    let list: Vec<Printer> = match printers.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => serde_json::from_str(raw).map_err(|_| "error: printers setting invalid".to_string())?,
        None => Vec::new(),
    };
    let list = if list.is_empty() {
        let raw = printers_json.unwrap_or("[]");
        serde_json::from_str(raw).map_err(|_| "error: printers_json invalid".to_string())?
    } else {
        list
    };
    Ok(with_secret_keys(list, settings))
}

/// Fill each printer's API key from the secret setting
/// `printer_key:<printer id>`, keeping a key from `printers_json` (older
/// configs) when there's no secret. Blank keys become `None`.
fn with_secret_keys(
    printers: Vec<Printer>,
    settings: &std::collections::BTreeMap<String, String>,
) -> Vec<Printer> {
    printers
        .into_iter()
        .map(|mut p| {
            if let Some(k) = settings.get(&format!("printer_key:{}", p.id)) {
                p.api_key = Some(k.clone());
            }
            if p.api_key.as_deref().is_some_and(|k| k.trim().is_empty()) {
                p.api_key = None;
            }
            p
        })
        .collect()
}

// ── Tests (run on host, not wasm32) ──────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_status_mapping() {
        assert_eq!(map_status("completed"), ("Success", ""));
        assert_eq!(map_status("cancelled"), ("Failed", "cancelled"));
        assert_eq!(map_status("error"), ("Failed", "error"));
        assert_eq!(map_status("klippy_shutdown"), ("Failed", "klippy_shutdown"));
        assert_eq!(map_status("interrupted"), ("Failed", "interrupted"));
        // Anything we don't recognise → Failed with the raw status.
        assert_eq!(map_status("unicorn"), ("Failed", "unicorn"));
    }

    #[test]
    fn test_unix_to_iso_date_known_values() {
        // 1970-01-01 → epoch 0
        assert_eq!(unix_to_iso_date(0.0), "1970-01-01");
        // 2000-01-01 00:00:00 UTC → 946684800
        assert_eq!(unix_to_iso_date(946_684_800.0), "2000-01-01");
        // 2024-02-29 (leap day) 12:00:00 UTC → 1709208000
        assert_eq!(unix_to_iso_date(1_709_208_000.0), "2024-02-29");
        // 2026-05-31 00:00 UTC = day 20604 since epoch → 20604 * 86400.
        assert_eq!(unix_to_iso_date(1_780_185_600.0), "2026-05-31");
    }

    #[test]
    fn test_pick_new_jobs_first_run_returns_all_finished_oldest_first() {
        let jobs = vec![
            j("3", "completed"),
            j("2", "error"),
            j("1", "completed"),
        ];
        // last_seen = None should mean "bookmark only", but pick_new_jobs is
        // the diff helper — for first-run handling the caller does the
        // bookmark check separately. With last_seen=None, all finished jobs
        // come back oldest-first.
        let picked = pick_new_jobs(&jobs, None);
        let ids: Vec<&str> = picked.iter().map(|j| j.job_id.as_str()).collect();
        assert_eq!(ids, vec!["1", "2", "3"]);
    }

    #[test]
    fn test_pick_new_jobs_stops_at_cursor() {
        let jobs = vec![
            j("5", "completed"),
            j("4", "error"),
            j("3", "completed"),
            j("2", "completed"),
        ];
        let picked = pick_new_jobs(&jobs, Some("3"));
        let ids: Vec<&str> = picked.iter().map(|j| j.job_id.as_str()).collect();
        assert_eq!(ids, vec!["4", "5"]);
    }

    #[test]
    fn test_pick_new_jobs_skips_unfinished() {
        let jobs = vec![
            j("3", "in_progress"),
            j("2", "completed"),
            j("1", "completed"),
        ];
        let picked = pick_new_jobs(&jobs, Some("1"));
        let ids: Vec<&str> = picked.iter().map(|j| j.job_id.as_str()).collect();
        // "3" is in_progress (not in FINISHED_STATES) so it must be skipped
        assert_eq!(ids, vec!["2"]);
    }

    #[test]
    fn test_build_row_json_includes_typed_cells() {
        let printer = Printer {
            id: "voron".into(),
            name: "Voron 2.4".into(),
            url: "http://x".into(),
            api_key: None,
        };
        let job = MoonrakerJob {
            job_id: "1".into(),
            filename: "subfolder/benchy.gcode".into(),
            status: "completed".into(),
            start_time: Some(946_684_800.0),
            end_time: Some(946_684_800.0 + 3600.0),
            total_duration: Some(3000.0),
            filament_used: Some(12500.0),
        };
        let row = build_row_json(&job, &printer);
        let v: serde_json::Value = serde_json::from_str(&row).unwrap();
        assert_eq!(v["col_file"], "benchy");
        assert_eq!(v["col_printer"], "Voron 2.4");
        assert_eq!(v["col_status"], "Success");
        assert!(v.get("col_status_detail").is_none(), "no detail on success");
        assert_eq!(v["col_duration_min"], 50.0);
        assert_eq!(v["col_filament_m"], 12.5);
        assert_eq!(v["col_start"], "2000-01-01");
    }

    #[test]
    fn test_build_row_json_failed_carries_detail() {
        let printer = Printer {
            id: "p".into(),
            name: "P".into(),
            url: "http://x".into(),
            api_key: None,
        };
        let job = MoonrakerJob {
            job_id: "1".into(),
            filename: "x.gcode".into(),
            status: "klippy_shutdown".into(),
            start_time: None,
            end_time: None,
            total_duration: None,
            filament_used: None,
        };
        let row = build_row_json(&job, &printer);
        let v: serde_json::Value = serde_json::from_str(&row).unwrap();
        assert_eq!(v["col_status"], "Failed");
        assert_eq!(v["col_status_detail"], "klippy_shutdown");
    }

    #[test]
    fn test_build_schema_json_includes_printer_options() {
        let printers = vec![
            Printer { id: "a".into(), name: "Alpha".into(), url: "http://".into(), api_key: None },
            Printer { id: "b".into(), name: "Beta".into(), url: "http://".into(), api_key: None },
        ];
        let v = build_schema_json(&printers);
        let printer_col = v["columns"].as_array().unwrap().iter()
            .find(|c| c["id"] == "col_printer")
            .unwrap();
        assert_eq!(printer_col["options"][0], "Alpha");
        assert_eq!(printer_col["options"][1], "Beta");
    }

    fn j(id: &str, status: &str) -> MoonrakerJob {
        MoonrakerJob {
            job_id: id.into(),
            filename: format!("{}.gcode", id),
            status: status.into(),
            start_time: None,
            end_time: None,
            total_duration: None,
            filament_used: None,
        }
    }

    #[test]
    fn printer_keys_come_from_secret_settings() {
        let printers = vec![
            Printer { id: "a".into(), name: "A".into(), url: "http://a".into(), api_key: Some("old".into()) },
            Printer { id: "b".into(), name: "B".into(), url: "http://b".into(), api_key: None },
            Printer { id: "c".into(), name: "C".into(), url: "http://c".into(), api_key: Some(" ".into()) },
        ];
        let settings = std::collections::BTreeMap::from([("printer_key:b".to_string(), "kb".to_string())]);
        let out = with_secret_keys(printers, &settings);
        assert_eq!(out[0].api_key.as_deref(), Some("old"));
        assert_eq!(out[1].api_key.as_deref(), Some("kb"));
        assert_eq!(out[2].api_key, None);
    }

    #[test]
    fn rows_match_on_file_printer_and_dates() {
        let printer = Printer { id: "p".into(), name: "Voron".into(), url: "http://x".into(), api_key: None };
        let mut job = j("7", "completed");
        job.start_time = Some(946_684_800.0);
        let row: Value = serde_json::from_str(&build_row_json(&job, &printer)).unwrap();
        assert_eq!(job_key(&row), ("7".into(), "Voron".into(), "2000-01-01".into(), String::new()));
        assert_eq!(state_path("Logs/prints"), "state/Logs/prints.json");
        assert_eq!(state_path("prints.hnotesdb"), "state/prints.json");
    }

    #[test]
    fn printers_list_setting_wins_over_the_older_json() {
        let settings = std::collections::BTreeMap::new();
        let list = r#"[{"id":"p1","name":"Voron","url":"http://v","api_key":"k1"}]"#;
        let old = r#"[{"id":"x","name":"Old","url":"http://o"}]"#;
        let out = parse_printers(Some(list), Some(old), &settings).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].api_key.as_deref(), Some("k1"));
        let out = parse_printers(Some("[]"), Some(old), &settings).unwrap();
        assert_eq!(out[0].name, "Old");
        assert!(parse_printers(Some("{"), None, &settings).is_err());
        assert!(parse_printers(None, None, &settings).unwrap().is_empty());
    }
}
