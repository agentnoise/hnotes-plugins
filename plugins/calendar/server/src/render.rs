//! Picking the day, and drawing the day's events as HTML or Markdown.

use crate::calendar::{Item, When};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use hnotes_plugin::ui::escape;

/// The first `YYYY-MM-DD` in the note's file name (not its folders).
pub fn date_from_note_path(path: &str) -> Option<NaiveDate> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let b = name.as_bytes();
    if b.len() < 10 {
        return None;
    }
    for i in 0..=b.len() - 10 {
        let w = &b[i..i + 10];
        let shape = w.iter().enumerate().all(|(j, c)| if j == 4 || j == 7 { *c == b'-' } else { c.is_ascii_digit() });
        let before_ok = i == 0 || !b[i - 1].is_ascii_digit();
        let after_ok = i + 10 == b.len() || !b[i + 10].is_ascii_digit();
        if shape && before_ok && after_ok {
            if let Ok(d) = NaiveDate::parse_from_str(std::str::from_utf8(w).ok()?, "%Y-%m-%d") {
                return Some(d);
            }
        }
    }
    None
}

/// Which day a block (or command) is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaySpec {
    Date(NaiveDate),
    /// Days from today (`today` 0, `tomorrow` 1, `yesterday` -1).
    Relative(i64),
}

/// Read the block's text: empty → the note's date, else today.
pub fn day_spec(source: &str, note_path: Option<&str>) -> Result<DaySpec, String> {
    let line = source.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    match line.to_ascii_lowercase().as_str() {
        "" => Ok(note_path.and_then(date_from_note_path).map(DaySpec::Date).unwrap_or(DaySpec::Relative(0))),
        "today" => Ok(DaySpec::Relative(0)),
        "tomorrow" => Ok(DaySpec::Relative(1)),
        "yesterday" => Ok(DaySpec::Relative(-1)),
        other => NaiveDate::parse_from_str(other, "%Y-%m-%d")
            .map(DaySpec::Date)
            .map_err(|_| format!("'{line}' is not a date: write YYYY-MM-DD, today, tomorrow or yesterday, or leave the block empty")),
    }
}

impl DaySpec {
    pub fn needs_today(&self) -> bool {
        matches!(self, DaySpec::Relative(_))
    }

    pub fn resolve(&self, today: NaiveDate) -> NaiveDate {
        match self {
            DaySpec::Date(d) => *d,
            DaySpec::Relative(n) => today + Duration::days(*n),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeFormat {
    H24,
    H12,
}

impl TimeFormat {
    pub fn from_setting(s: Option<&str>) -> Self {
        if s.is_some_and(|s| s.trim().eq_ignore_ascii_case("12h")) {
            TimeFormat::H12
        } else {
            TimeFormat::H24
        }
    }
}

/// A calendar's look and its events for the day.
#[derive(Debug, Clone)]
pub struct CalendarDay {
    pub name: String,
    pub color: String,
    pub items: Vec<Item>,
    /// Shown instead of (or beside) the events: why it failed, or that it
    /// may be out of date.
    pub problem: Option<String>,
    /// No events could be read at all.
    pub failed: bool,
}

const PALETTE: [&str; 8] = ["#3b82f6", "#ef4444", "#10b981", "#f59e0b", "#8b5cf6", "#ec4899", "#14b8a6", "#64748b"];

/// The colour setting if it's a plain CSS colour, else one from a palette.
pub fn safe_color(setting: Option<&str>, index: usize) -> String {
    if let Some(c) = setting.map(str::trim).filter(|c| !c.is_empty() && c.len() <= 40) {
        let hex = c.strip_prefix('#').is_some_and(|h| matches!(h.len(), 3 | 4 | 6 | 8) && h.chars().all(|x| x.is_ascii_hexdigit()));
        let named = c.chars().all(|x| x.is_ascii_alphabetic());
        let func = (c.starts_with("rgb(") || c.starts_with("rgba(") || c.starts_with("hsl(") || c.starts_with("hsla("))
            && c.ends_with(')')
            && c.chars().all(|x| x.is_ascii_alphanumeric() || " ,.%()/".contains(x));
        if hex || named || func {
            return c.to_string();
        }
    }
    PALETTE[index % PALETTE.len()].to_string()
}

fn clock(t: DateTime<Utc>, tz: Tz, fmt: TimeFormat) -> String {
    let l = t.with_timezone(&tz);
    match fmt {
        TimeFormat::H24 => l.format("%H:%M").to_string(),
        TimeFormat::H12 => l.format("%-I:%M %p").to_string(),
    }
}

/// A time, with the date when it's not on `day`.
fn time_on(t: DateTime<Utc>, day: NaiveDate, tz: Tz, fmt: TimeFormat) -> String {
    let local = t.with_timezone(&tz).date_naive();
    if local == day {
        clock(t, tz, fmt)
    } else {
        format!("{} {}", local.format("%b %-d"), clock(t, tz, fmt))
    }
}

/// "09:00–10:00", "All day", "All day (Dec 18 – Dec 20)".
pub fn when_label(w: &When, day: NaiveDate, tz: Tz, fmt: TimeFormat) -> String {
    match *w {
        When::AllDay { start, end } => {
            let last = end - Duration::days(1);
            if last <= start {
                "All day".to_string()
            } else {
                format!("All day ({} – {})", start.format("%b %-d"), last.format("%b %-d"))
            }
        }
        When::Timed { start, end } if end > start => format!("{}–{}", time_on(start, day, tz, fmt), time_on(end, day, tz, fmt)),
        When::Timed { start, .. } => time_on(start, day, tz, fmt),
    }
}

/// One line of text from a calendar: no line breaks.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Row<'a> {
    item: &'a Item,
    cal: &'a CalendarDay,
}

fn rows(cals: &[CalendarDay]) -> Vec<Row<'_>> {
    let mut rows: Vec<Row> = cals.iter().flat_map(|cal| cal.items.iter().map(move |item| Row { item, cal })).collect();
    rows.sort_by(|a, b| {
        let rank = |w: &When| matches!(w, When::Timed { .. }) as u8;
        rank(&a.item.when).cmp(&rank(&b.item.when)).then(a.item.when.cmp(&b.item.when)).then(a.item.summary.cmp(&b.item.summary))
    });
    rows
}

fn day_title(day: NaiveDate) -> String {
    format!("{}, {} {} {}", day.format("%A"), day.day(), day.format("%B"), day.year())
}

/// The code block: inline styles only (hnotes removes `<style>`), theme
/// variables with fallbacks, every calendar text escaped.
pub fn html(day: NaiveDate, tz: Tz, fmt: TimeFormat, cals: &[CalendarDay], notes: &[String]) -> String {
    let mut h = String::new();
    h.push_str("<div style=\"font-family:var(--font-sans, sans-serif);color:var(--color-text-primary, currentColor);font-size:0.95em;line-height:1.45\">");
    h.push_str(&format!(
        "<div style=\"font-weight:600;margin-bottom:6px\">{} <span style=\"font-weight:400;opacity:0.6;font-size:0.85em\">{}</span></div>",
        escape(&day_title(day)),
        escape(tz.name())
    ));
    if cals.is_empty() {
        h.push_str("<div style=\"opacity:0.7\">No calendars yet: add one in Settings → Plugins → Calendar.</div></div>");
        return h;
    }
    let rows = rows(cals);
    if rows.is_empty() {
        h.push_str("<div style=\"opacity:0.7\">No events</div>");
    }
    for r in &rows {
        let color = escape(&r.cal.color);
        h.push_str(&format!(
            "<div style=\"display:flex;gap:10px;align-items:baseline;padding:3px 0 3px 8px;margin:2px 0;border-left:3px solid {color}\">"
        ));
        h.push_str(&format!(
            "<span style=\"flex:0 0 auto;min-width:7.5em;opacity:0.75;font-variant-numeric:tabular-nums;white-space:nowrap\">{}</span>",
            escape(&when_label(&r.item.when, day, tz, fmt))
        ));
        h.push_str("<span style=\"flex:1 1 auto\">");
        h.push_str(&format!("<span style=\"font-weight:500\">{}</span>", escape(&one_line(&r.item.summary))));
        if let Some(loc) = &r.item.location {
            h.push_str(&format!("<span style=\"opacity:0.7\"> · {}</span>", escape(&one_line(loc))));
        }
        h.push_str(&format!(
            "<span style=\"opacity:0.6;font-size:0.85em;color:{color}\"> {}</span>",
            escape(&one_line(&r.cal.name))
        ));
        h.push_str("</span></div>");
    }
    for cal in cals {
        if let Some(p) = &cal.problem {
            let icon = if cal.failed { "⚠" } else { "ⓘ" };
            h.push_str(&format!(
                "<div style=\"margin-top:4px;font-size:0.85em;opacity:0.8\">{icon} <span style=\"color:{}\">{}</span>: {}</div>",
                escape(&cal.color),
                escape(&one_line(&cal.name)),
                escape(&one_line(p))
            ));
        }
    }
    for n in notes {
        h.push_str(&format!("<div style=\"margin-top:4px;font-size:0.85em;opacity:0.8\">ⓘ {}</div>", escape(n)));
    }
    h.push_str("</div>");
    h
}

/// Escape characters Markdown would read as formatting or links.
pub fn md_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in one_line(s).chars() {
        if "\\`*_[]<>#|~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The slash command: `- 09:00–10:00 Standup (Work)`.
pub fn markdown(day: NaiveDate, tz: Tz, fmt: TimeFormat, cals: &[CalendarDay]) -> String {
    let rows = rows(cals);
    let mut out = String::new();
    if rows.is_empty() {
        out.push_str("- No events\n");
    }
    for r in &rows {
        let mut line = format!("- {} {}", when_label(&r.item.when, day, tz, fmt), md_escape(&r.item.summary));
        if let Some(loc) = &r.item.location {
            line.push_str(&format!(", {}", md_escape(loc)));
        }
        line.push_str(&format!(" ({})\n", md_escape(&r.cal.name)));
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use chrono_tz::America;

    fn d(y: i32, m: u32, dd: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, dd).unwrap()
    }
    fn utc(y: i32, m: u32, dd: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, dd, h, mi, 0).unwrap()
    }

    #[test]
    fn dates_from_note_paths() {
        assert_eq!(date_from_note_path("2026-12-19.md"), Some(d(2026, 12, 19)));
        assert_eq!(date_from_note_path("Journal/2026/12/2026-12-19.md"), Some(d(2026, 12, 19)));
        assert_eq!(date_from_note_path("Daily/Notes 2026-12-19 Sat.md"), Some(d(2026, 12, 19)));
        assert_eq!(date_from_note_path("2026-12-19/Meeting.md"), None); // folder, not file name
        assert_eq!(date_from_note_path("Ideas.md"), None);
        assert_eq!(date_from_note_path("2026-13-45.md"), None);
        assert_eq!(date_from_note_path("12026-12-19.md"), None);
    }

    #[test]
    fn day_specs() {
        assert_eq!(day_spec("", Some("Journal/2026-12-01.md")), Ok(DaySpec::Date(d(2026, 12, 1))));
        assert_eq!(day_spec("  \n", Some("Ideas.md")), Ok(DaySpec::Relative(0)));
        assert_eq!(day_spec("", None), Ok(DaySpec::Relative(0)));
        assert_eq!(day_spec("2027-01-05", Some("2026-12-01.md")), Ok(DaySpec::Date(d(2027, 1, 5))));
        assert_eq!(day_spec("Tomorrow\n", None), Ok(DaySpec::Relative(1)));
        assert_eq!(day_spec("yesterday", None).unwrap().resolve(d(2026, 1, 1)), d(2025, 12, 31));
        assert!(day_spec("next week", None).is_err());
    }

    #[test]
    fn colours_are_sanitised() {
        assert_eq!(safe_color(Some("#3B82F6"), 0), "#3B82F6");
        assert_eq!(safe_color(Some("tomato"), 0), "tomato");
        assert_eq!(safe_color(Some("rgb(1, 2, 3)"), 0), "rgb(1, 2, 3)");
        assert_eq!(safe_color(Some("red;background:url(x)"), 1), PALETTE[1]);
        assert_eq!(safe_color(Some("\"><script>"), 2), PALETTE[2]);
        assert_eq!(safe_color(None, 9), PALETTE[1]);
    }

    #[test]
    fn labels() {
        let day = d(2026, 12, 19);
        let tz = America::Chicago;
        let w = When::Timed { start: utc(2026, 12, 19, 15, 0), end: utc(2026, 12, 19, 16, 30) };
        assert_eq!(when_label(&w, day, tz, TimeFormat::H24), "09:00–10:30");
        assert_eq!(when_label(&w, day, tz, TimeFormat::H12), "9:00 AM–10:30 AM");
        let night = When::Timed { start: utc(2026, 12, 20, 3, 0), end: utc(2026, 12, 20, 8, 0) };
        assert_eq!(when_label(&night, day, tz, TimeFormat::H24), "21:00–Dec 20 02:00");
        let zero = When::Timed { start: utc(2026, 12, 19, 15, 0), end: utc(2026, 12, 19, 15, 0) };
        assert_eq!(when_label(&zero, day, tz, TimeFormat::H24), "09:00");
        assert_eq!(when_label(&When::AllDay { start: day, end: d(2026, 12, 20) }, day, tz, TimeFormat::H24), "All day");
        assert_eq!(when_label(&When::AllDay { start: d(2026, 12, 18), end: d(2026, 12, 21) }, day, tz, TimeFormat::H24), "All day (Dec 18 – Dec 20)");
    }

    fn sample() -> Vec<CalendarDay> {
        vec![
            CalendarDay {
                name: "Work <b>".into(),
                color: "#3b82f6".into(),
                items: vec![
                    Item { summary: "Standup".into(), location: None, when: When::Timed { start: utc(2026, 12, 19, 9, 0), end: utc(2026, 12, 19, 10, 0) } },
                    Item { summary: "<script>alert(1)</script> & \"q\"".into(), location: Some("Room <1>\nB".into()), when: When::Timed { start: utc(2026, 12, 19, 8, 0), end: utc(2026, 12, 19, 8, 30) } },
                ],
                problem: None,
                failed: false,
            },
            CalendarDay {
                name: "Home".into(),
                color: "tomato".into(),
                items: vec![Item { summary: "Holiday *yay* [[x]]".into(), location: None, when: When::AllDay { start: d(2026, 12, 19), end: d(2026, 12, 20) } }],
                problem: Some("could not refresh (HTTP 500); showing a copy from 2026-12-19 08:00 UTC, may be out of date".into()),
                failed: false,
            },
            CalendarDay { name: "Broken".into(), color: "#000".into(), items: vec![], problem: Some("HTTP 404".into()), failed: true },
        ]
    }

    #[test]
    fn html_escapes_and_orders() {
        let h = html(d(2026, 12, 19), Tz::UTC, TimeFormat::H24, &sample(), &[]);
        assert!(!h.contains("<script>"));
        assert!(h.contains("&lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;q&quot;"));
        assert!(h.contains("Work &lt;b&gt;"));
        assert!(h.contains("Room &lt;1&gt; B"));
        let hol = h.find("Holiday").unwrap();
        let early = h.find("alert").unwrap();
        let stand = h.find("Standup").unwrap();
        assert!(hol < early && early < stand, "all-day first, then by time");
        assert!(h.contains("Broken</span>: HTTP 404"));
        assert!(h.contains("may be out of date"));
        assert!(h.contains("Saturday, 19 December 2026"));
    }

    #[test]
    fn html_empty_states() {
        let none = html(d(2026, 12, 19), Tz::UTC, TimeFormat::H24, &[], &[]);
        assert!(none.contains("No calendars yet"));
        let cal = CalendarDay { name: "A".into(), color: "#fff".into(), items: vec![], problem: None, failed: false };
        assert!(html(d(2026, 12, 19), Tz::UTC, TimeFormat::H24, &[cal], &[]).contains("No events"));
    }

    #[test]
    fn markdown_list() {
        let md = markdown(d(2026, 12, 19), Tz::UTC, TimeFormat::H24, &sample());
        let lines: Vec<&str> = md.lines().collect();
        assert_eq!(lines[0], r"- All day Holiday \*yay\* \[\[x\]\] (Home)");
        assert_eq!(lines[1], r#"- 08:00–08:30 \<script\>alert(1)\</script\> & "q", Room \<1\> B (Work \<b\>)"#);
        assert_eq!(lines[2], "- 09:00–10:00 Standup (Work \\<b\\>)");
        assert_eq!(markdown(d(2026, 12, 19), Tz::UTC, TimeFormat::H24, &[]), "- No events\n");
    }
}
