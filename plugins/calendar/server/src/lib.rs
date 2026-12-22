//! Calendar: a day's events from ICS subscription links, as a `calendar`
//! code block and as a slash/palette command that inserts a Markdown list.

pub mod calendar;
pub mod ics;
pub mod render;
pub mod rrule;

use calendar::{find_tz, Calendar};
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use hnotes_plugin::ui::{CommandReply, FenceReply, UiRequest};
use hnotes_plugin::{data, http, log, settings, Request, Response, Result};
use render::{CalendarDay, DaySpec, TimeFormat};
use serde::{Deserialize, Serialize};

hnotes_plugin::entry!(handle);

fn handle(req: Request) -> Result<Response> {
    match req.ui() {
        Some(Ok(UiRequest::Fence(f))) => Ok(fence(&f.source, f.note_path.as_deref(), req.now_ms).into()),
        Some(Ok(UiRequest::Slash(cmd))) | Some(Ok(UiRequest::Command(cmd))) => command(cmd.note_path.as_deref(), req.now_ms).map(Into::into),
        Some(Err(e)) => Err(e),
        _ => Err("calendar: unknown request".into()),
    }
}

#[derive(Debug, Clone, Deserialize)]
struct CalendarSetting {
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    color: Option<String>,
}

/// One calendar's downloaded text, kept in the plugin's data.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Cached {
    /// When it was downloaded (Unix seconds, from the server's `Date`).
    fetched_at: i64,
    #[serde(default)]
    etag: Option<String>,
    #[serde(default)]
    last_modified: Option<String>,
    /// The unfolded ICS text.
    ics: String,
}

/// A calendar's text and an optional warning, or why it failed.
type Loaded1 = std::result::Result<(Cached, Option<String>), String>;

struct Config {
    tz: Tz,
    tz_note: Option<String>,
    fmt: TimeFormat,
    refresh_secs: i64,
    calendars: Vec<CalendarSetting>,
}

fn config() -> Result<Config> {
    let tz_name = settings::get("timezone").unwrap_or_else(|| "UTC".into());
    let (tz, tz_note) = match find_tz(&tz_name) {
        Some(tz) => (tz, None),
        None => (Tz::UTC, Some(format!("Unknown time zone '{tz_name}': showing UTC. Use an IANA name like America/Chicago."))),
    };
    let minutes = settings::number("refresh_minutes").filter(|n| n.is_finite() && *n >= 0.0).unwrap_or(15.0);
    let calendars = settings::list::<CalendarSetting>("calendars")?
        .into_iter()
        .filter(|c| !c.url.trim().is_empty())
        .collect();
    Ok(Config {
        tz,
        tz_note,
        fmt: TimeFormat::from_setting(settings::get("time_format").as_deref()),
        refresh_secs: (minutes * 60.0) as i64,
        calendars,
    })
}

/// What one render or command needs: the day and each calendar's events.
struct Loaded {
    day: NaiveDate,
    days: Vec<CalendarDay>,
    notes: Vec<String>,
    cfg: Config,
}

fn load(source: &str, note_path: Option<&str>, now_ms: i64) -> Result<Loaded> {
    let spec = render::day_spec(source, note_path).map_err(hnotes_plugin::Error::new)?;
    let cfg = config()?;
    let mut notes: Vec<String> = cfg.tz_note.iter().cloned().collect();

    // hnotes sends the time of the call (`now_ms`). An older host doesn't:
    // then "now" comes from the `Date` header of an HTTP answer, and
    // calendars we have to download anyway go first.
    let mut clock = Clock { now: (now_ms > 0).then_some(now_ms / 1000), probed: false };
    let caches: Vec<Option<Cached>> = cfg.calendars.iter().map(|c| data::read_json::<Cached>(&cache_path(&c.url)).ok().flatten()).collect();
    let order = (0..caches.len()).filter(|i| caches[*i].is_none()).chain((0..caches.len()).filter(|i| caches[*i].is_some()));
    let mut results: Vec<Loaded1> = vec![Err("not loaded".into()); caches.len()];
    for i in order {
        let url = &cfg.calendars[i].url;
        results[i] = match &caches[i] {
            None => fetch(url, None, &mut clock).map(|c| (c, None)),
            Some(cached) => {
                if clock.now.is_none() {
                    clock.probe(url);
                }
                match clock.now {
                    Some(now) if is_fresh(cached.fetched_at, now, cfg.refresh_secs) => Ok((cached.clone(), None)),
                    _ => match fetch(url, Some(cached), &mut clock) {
                        Ok(c) => Ok((c, None)),
                        Err(e) => Ok((cached.clone(), Some(format!("{e}; showing the copy from {}, which may be out of date", stamp(cached.fetched_at))))),
                    },
                }
            }
        };
    }
    let texts = results;

    let today = match clock.now {
        Some(now) => Utc.timestamp_opt(now, 0).single().map(|t| t.with_timezone(&cfg.tz).date_naive()),
        None => None,
    };
    let day = match (spec, today) {
        (DaySpec::Date(d), _) => d,
        (s, Some(t)) => s.resolve(t),
        (s, None) => {
            // Offline: the newest download is the best guess we have.
            let newest = texts.iter().filter_map(|r| r.as_ref().ok()).map(|(c, _)| c.fetched_at).max();
            match newest.and_then(|n| Utc.timestamp_opt(n, 0).single()) {
                Some(t) => {
                    notes.push("Couldn't reach any calendar to learn today's date; using the date of the last download.".into());
                    s.resolve(t.with_timezone(&cfg.tz).date_naive())
                }
                None => return Err(hnotes_plugin::Error::new("can't tell today's date: no calendar could be reached. Write a date in the block (YYYY-MM-DD).")),
            }
        }
    };

    let days = cfg
        .calendars
        .iter()
        .zip(texts)
        .enumerate()
        .map(|(i, (c, r))| {
            let name = if c.name.trim().is_empty() { format!("Calendar {}", i + 1) } else { c.name.trim().to_string() };
            let color = render::safe_color(c.color.as_deref(), i);
            match r {
                Ok((cached, problem)) => {
                    let cal = Calendar::parse(cached.ics.as_bytes());
                    let problem = problem.or_else(|| {
                        (cal.event_count() == 0 && !cached.ics.contains("BEGIN:VCALENDAR")).then(|| "the link didn't return a calendar (is it the iCal/ICS address?)".to_string())
                    });
                    CalendarDay { name, color, items: cal.items_on(day, cfg.tz), problem, failed: false }
                }
                Err(e) => CalendarDay { name, color, items: Vec::new(), problem: Some(e), failed: true },
            }
        })
        .collect();
    Ok(Loaded { day, days, notes, cfg })
}

fn fence(source: &str, note_path: Option<&str>, now_ms: i64) -> FenceReply {
    match load(source, note_path, now_ms) {
        Ok(l) => FenceReply::Html(render::html(l.day, l.cfg.tz, l.cfg.fmt, &l.days, &l.notes)),
        Err(e) => FenceReply::Error(e.to_string()),
    }
}

fn command(note_path: Option<&str>, now_ms: i64) -> Result<CommandReply> {
    let l = load("", note_path, now_ms)?;
    if l.cfg.calendars.is_empty() {
        return Ok(CommandReply::new().message("No calendars yet: add one in Settings → Plugins → Calendar."));
    }
    let mut reply = CommandReply::new().insert(render::markdown(l.day, l.cfg.tz, l.cfg.fmt, &l.days));
    let problems: Vec<String> = l.days.iter().filter_map(|d| d.problem.as_ref().map(|p| format!("{}: {p}", d.name))).chain(l.notes).collect();
    if !problems.is_empty() {
        reply = reply.message(problems.join(" · "));
    }
    Ok(reply)
}

/// The current time, learnt from HTTP answers.
#[derive(Default)]
struct Clock {
    now: Option<i64>,
    probed: bool,
}

impl Clock {
    fn learn(&mut self, resp: &http::Response) {
        if let Some(t) = resp.headers.get("date").and_then(|d| parse_http_date(d)) {
            self.now = Some(self.now.map_or(t, |n| n.max(t)));
        }
    }

    /// A HEAD request just to read the server's `Date` (once per call).
    fn probe(&mut self, url: &str) {
        if self.probed {
            return;
        }
        self.probed = true;
        if let Ok(resp) = http::Request::new("HEAD", normalize_url(url)).send() {
            self.learn(&resp);
        }
    }
}

/// Download a calendar (conditionally, if we have a copy), store it, and
/// return it. The error says why it failed, without the secret URL.
fn fetch(url: &str, cached: Option<&Cached>, clock: &mut Clock) -> std::result::Result<Cached, String> {
    let mut req = http::Request::get(normalize_url(url)).header("Accept", "text/calendar, */*;q=0.5");
    if let Some(c) = cached {
        if let Some(e) = &c.etag {
            req = req.header("If-None-Match", e.clone());
        }
        if let Some(m) = &c.last_modified {
            req = req.header("If-Modified-Since", m.clone());
        }
    }
    let resp = req.send().map_err(|e| format!("couldn't download it ({})", redact(&e.to_string(), url)))?;
    clock.learn(&resp);
    let fetched_at = clock.now.unwrap_or_else(|| cached.map_or(0, |c| c.fetched_at));
    let fresh = if resp.status == 304 {
        let mut c = cached.cloned().ok_or("the server answered 304 without a copy")?;
        c.fetched_at = fetched_at;
        c
    } else if resp.is_success() {
        Cached {
            fetched_at,
            etag: resp.headers.get("etag").cloned(),
            last_modified: resp.headers.get("last-modified").cloned(),
            ics: ics::unfold(resp.bytes()),
        }
    } else {
        return Err(format!("couldn't download it (HTTP {})", resp.status));
    };
    if let Err(e) = data::write_json(&cache_path(url), &fresh) {
        log::warn(format!("calendar cache not saved: {e}"));
    }
    Ok(fresh)
}

/// Keep secret links out of messages.
fn redact(msg: &str, url: &str) -> String {
    let url = url.trim();
    if url.is_empty() {
        return msg.to_string();
    }
    msg.replace(url, "<link>").replace(&normalize_url(url), "<link>")
}

/// `webcal://` (what "subscribe" buttons hand out) is plain HTTPS.
pub fn normalize_url(url: &str) -> String {
    let u = url.trim();
    for p in ["webcal://", "webcals://"] {
        if u.len() >= p.len() && u[..p.len()].eq_ignore_ascii_case(p) {
            return format!("https://{}", &u[p.len()..]);
        }
    }
    u.to_string()
}

/// The data file for a calendar: a hash of its link, so the link itself
/// isn't written in the file name.
pub fn cache_path(url: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in normalize_url(url).bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("cache/{h:016x}.json")
}

pub fn is_fresh(fetched_at: i64, now: i64, refresh_secs: i64) -> bool {
    fetched_at > 0 && now >= fetched_at && now - fetched_at < refresh_secs
}

fn stamp(t: i64) -> String {
    Utc.timestamp_opt(t, 0).single().map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string()).unwrap_or_else(|| "an earlier download".into())
}

/// An HTTP `Date` (`Sat, 19 Dec 2026 15:04:05 GMT`) as Unix seconds.
pub fn parse_http_date(s: &str) -> Option<i64> {
    let s = s.trim();
    let s = s.split_once(',').map_or(s, |(_, rest)| rest.trim());
    let s = s.trim_end_matches("GMT").trim_end_matches("UTC").trim();
    NaiveDateTime::parse_from_str(s, "%d %b %Y %H:%M:%S").ok().map(|t| DateTime::<Utc>::from_naive_utc_and_offset(t, Utc).timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_dates() {
        assert_eq!(parse_http_date("Sat, 19 Dec 2026 15:04:05 GMT"), Some(1_797_692_645));
        assert_eq!(parse_http_date("19 Dec 2026 15:04:05 GMT"), Some(1_797_692_645));
        assert_eq!(parse_http_date("yesterday"), None);
    }

    #[test]
    fn freshness() {
        assert!(is_fresh(1000, 1000 + 899, 900));
        assert!(!is_fresh(1000, 1000 + 900, 900));
        assert!(!is_fresh(1000, 999, 900)); // clock went backwards
        assert!(!is_fresh(0, 10, 900));
        assert!(!is_fresh(1000, 1000, 0)); // refresh_minutes 0 = always fetch
    }

    #[test]
    fn urls() {
        assert_eq!(normalize_url(" webcal://p01-caldav.icloud.com/published/2/abc "), "https://p01-caldav.icloud.com/published/2/abc");
        assert_eq!(normalize_url("WEBCALS://x/y"), "https://x/y");
        assert_eq!(normalize_url("https://x/y.ics"), "https://x/y.ics");
        assert_eq!(cache_path("webcal://x/y"), cache_path("https://x/y"));
        assert_ne!(cache_path("https://x/y"), cache_path("https://x/z"));
        assert!(!cache_path("https://secret.example/abc").contains("secret"));
        assert_eq!(redact("error sending https://x/s3cret", "https://x/s3cret"), "error sending <link>");
    }
}
