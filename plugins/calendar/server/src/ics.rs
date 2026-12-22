//! iCalendar (RFC 5545) reading: unfolding, content lines, components, and
//! the values this plugin needs (dates, durations, text).

use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};

/// Undo line folding: a line break followed by a space or tab is removed
/// (with the space). Works on bytes, so a fold in the middle of a UTF-8
/// character is joined back before the text is decoded.
pub fn unfold(raw: &[u8]) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        let brk = if b == b'\r' && raw.get(i + 1) == Some(&b'\n') {
            2
        } else if b == b'\n' || b == b'\r' {
            1
        } else {
            0
        };
        if brk > 0 {
            match raw.get(i + brk) {
                Some(b' ') | Some(b'\t') => i += brk + 1,
                _ => {
                    out.push(b'\n');
                    i += brk;
                }
            }
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One content line: `NAME;PARAM=VALUE:value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prop {
    /// Upper case.
    pub name: String,
    /// Parameter names upper case; values unquoted.
    pub params: Vec<(String, String)>,
    pub value: String,
}

impl Prop {
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// Parse one (unfolded) line. `None` for junk.
pub fn parse_line(line: &str) -> Option<Prop> {
    let line = line.trim_end_matches(['\r', '\n']);
    // The value starts at the first ':' outside double quotes.
    let mut in_q = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => in_q = !in_q,
            ':' if !in_q => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = split_unquoted(head, ';').into_iter();
    let name = parts.next()?.trim().to_ascii_uppercase();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let params = parts
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            let v = v.trim();
            let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v);
            Some((k.trim().to_ascii_uppercase(), v.to_string()))
        })
        .collect();
    Some(Prop { name, params, value: value.to_string() })
}

fn split_unquoted(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut in_q = false;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if c == '"' {
            in_q = !in_q;
        } else if c == sep && !in_q {
            out.push(&s[start..i]);
            start = i + c.len_utf8();
        }
    }
    out.push(&s[start..]);
    out
}

/// A component (`VEVENT`, `VTIMEZONE`, `STANDARD`…) with its properties and
/// sub-components.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Component {
    pub name: String,
    pub props: Vec<Prop>,
    pub children: Vec<Component>,
}

impl Component {
    pub fn get(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Prop> + 'a {
        self.props.iter().filter(move |p| p.name == name)
    }
}

/// Parse a whole file into its top-level components (normally one
/// `VCALENDAR`). Tolerant: junk lines are skipped, unbalanced `END`s are
/// ignored and unclosed components are closed at the end.
pub fn parse(raw: &[u8]) -> Vec<Component> {
    let text = unfold(raw);
    let mut stack: Vec<Component> = Vec::new();
    let mut top: Vec<Component> = Vec::new();
    for line in text.split('\n') {
        let Some(p) = parse_line(line) else { continue };
        match p.name.as_str() {
            "BEGIN" => stack.push(Component { name: p.value.trim().to_ascii_uppercase(), ..Default::default() }),
            "END" => {
                let name = p.value.trim().to_ascii_uppercase();
                if !stack.iter().any(|c| c.name == name) {
                    continue;
                }
                // Close everything up to the matching BEGIN.
                while let Some(c) = stack.pop() {
                    let done = c.name == name;
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(c),
                        None => top.push(c),
                    }
                    if done {
                        break;
                    }
                }
            }
            _ => {
                if let Some(c) = stack.last_mut() {
                    c.props.push(p);
                }
            }
        }
    }
    while let Some(c) = stack.pop() {
        match stack.last_mut() {
            Some(parent) => parent.children.push(c),
            None => top.push(c),
        }
    }
    top
}

/// Undo TEXT escaping: `\\`, `\,`, `\;`, `\n`/`\N`.
pub fn unescape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A DATE or DATE-TIME value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IcsTime {
    /// `VALUE=DATE`.
    Date(NaiveDate),
    /// `…Z`.
    Utc(NaiveDateTime),
    /// Local time, in `TZID` if given, else floating.
    Local(NaiveDateTime, Option<String>),
}

impl IcsTime {
    pub fn is_date(&self) -> bool {
        matches!(self, IcsTime::Date(_))
    }

    /// The wall-clock value (midnight for a date).
    pub fn naive(&self) -> NaiveDateTime {
        match self {
            IcsTime::Date(d) => d.and_time(NaiveTime::MIN),
            IcsTime::Utc(t) | IcsTime::Local(t, _) => *t,
        }
    }
}

pub fn parse_date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    NaiveDate::from_ymd_opt(s[0..4].parse().ok()?, s[4..6].parse().ok()?, s[6..8].parse().ok()?)
}

/// `YYYYMMDDTHHMMSS[Z]` (seconds optional, for tolerance). Returns the
/// time and whether it ended in `Z`.
pub fn parse_datetime(s: &str) -> Option<(NaiveDateTime, bool)> {
    let s = s.trim();
    let (s, utc) = match s.strip_suffix(['Z', 'z']) {
        Some(rest) => (rest, true),
        None => (s, false),
    };
    let (d, t) = s.split_once(['T', 't'])?;
    let date = parse_date(d)?;
    if !t.bytes().all(|b| b.is_ascii_digit()) || !(t.len() == 4 || t.len() == 6) {
        return None;
    }
    let h: u32 = t[0..2].parse().ok()?;
    let m: u32 = t[2..4].parse().ok()?;
    let sec: u32 = if t.len() == 6 { t[4..6].parse().ok()? } else { 0 };
    // Leap seconds (60) are clamped.
    let time = NaiveTime::from_hms_opt(h, m, sec.min(59))?;
    Some((date.and_time(time), utc))
}

/// Parse one value of a DTSTART/DTEND/EXDATE/RECURRENCE-ID-style property.
pub fn parse_time_value(value: &str, value_type: Option<&str>, tzid: Option<&str>) -> Option<IcsTime> {
    let v = value.trim();
    let is_date = value_type.is_some_and(|t| t.eq_ignore_ascii_case("DATE")) || (v.len() == 8 && !v.contains('T'));
    if is_date {
        // Some writers put a DATE-TIME under VALUE=DATE: keep its date.
        return parse_date(v).or_else(|| parse_datetime(v).map(|(t, _)| t.date())).map(IcsTime::Date);
    }
    let (t, utc) = parse_datetime(v)?;
    Some(if utc {
        IcsTime::Utc(t)
    } else {
        IcsTime::Local(t, tzid.map(str::to_string).filter(|z| !z.trim().is_empty()))
    })
}

/// All values of a property (EXDATE/RDATE may hold several, comma-separated).
pub fn parse_time_prop(p: &Prop) -> Vec<IcsTime> {
    p.value
        .split(',')
        .filter_map(|v| parse_time_value(v, p.param("VALUE"), p.param("TZID")))
        .collect()
}

/// `[+-]P[nW][nD][T[nH][nM][nS]]`.
pub fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim();
    let (neg, s) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    let s = s.strip_prefix(['P', 'p'])?;
    let mut total = 0i64;
    let mut num = String::new();
    let mut in_time = false;
    let mut any = false;
    for c in s.chars() {
        match c.to_ascii_uppercase() {
            '0'..='9' => num.push(c),
            'T' => in_time = true,
            u => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                any = true;
                total += n * match (u, in_time) {
                    ('W', false) => 7 * 86400,
                    ('D', false) => 86400,
                    ('H', true) => 3600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
            }
        }
    }
    if !num.is_empty() || !any {
        return None;
    }
    Some(Duration::seconds(if neg { -total } else { total }))
}

/// A UTC offset like `-0500` or `+053000`, in seconds.
pub fn parse_offset(s: &str) -> Option<i32> {
    let s = s.trim();
    let (sign, rest) = match s.as_bytes().first()? {
        b'-' => (-1, &s[1..]),
        b'+' => (1, &s[1..]),
        _ => (1, s),
    };
    if !(rest.len() == 4 || rest.len() == 6) || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: i32 = rest[0..2].parse().ok()?;
    let m: i32 = rest[2..4].parse().ok()?;
    let sec: i32 = if rest.len() == 6 { rest[4..6].parse().ok()? } else { 0 };
    Some(sign * (h * 3600 + m * 60 + sec))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfolds_crlf_lf_and_tabs() {
        let raw = b"SUMMARY:Long\r\n  title\r\nDESCRIPTION:a\n\tb\nX:1";
        assert_eq!(unfold(raw), "SUMMARY:Long title\nDESCRIPTION:ab\nX:1");
    }

    #[test]
    fn unfolds_inside_a_utf8_character() {
        // "é" is C3 A9; fold between the two bytes.
        let raw = b"SUMMARY:Caf\xC3\r\n \xA9";
        assert_eq!(unfold(raw), "SUMMARY:Café");
    }

    #[test]
    fn parses_lines_with_quoted_params() {
        let p = parse_line(r#"DTSTART;TZID="America/New York:odd";VALUE=DATE-TIME:20261219T090000"#).unwrap();
        assert_eq!(p.name, "DTSTART");
        assert_eq!(p.param("TZID"), Some("America/New York:odd"));
        assert_eq!(p.param("VALUE"), Some("DATE-TIME"));
        assert_eq!(p.value, "20261219T090000");
        let p = parse_line("summary:a:b").unwrap();
        assert_eq!((p.name.as_str(), p.value.as_str()), ("SUMMARY", "a:b"));
        assert!(parse_line("this is junk").is_none());
        assert!(parse_line(":novalue").is_none());
        assert!(parse_line("BAD NAME:x").is_none());
    }

    #[test]
    fn unescapes_text() {
        assert_eq!(unescape_text(r"a\, b\; c\nd\Ne\\f\x"), "a, b; c\nd\ne\\fx");
    }

    #[test]
    fn builds_components_and_tolerates_junk() {
        let src = b"garbage\r\nBEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nSUMMARY:A\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:NOTHING\r\nBEGIN:VTODO\r\nSUMMARY:T\r\nEND:VTODO\r\nBEGIN:VEVENT\r\nSUMMARY:unclosed\r\n";
        let top = parse(src);
        assert_eq!(top.len(), 1);
        let cal = &top[0];
        assert_eq!(cal.name, "VCALENDAR");
        let names: Vec<_> = cal.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["VEVENT", "VTODO", "VEVENT"]);
        assert_eq!(cal.children[0].children[0].name, "VALARM");
        assert!(cal.children[0].get("ACTION").is_none());
    }

    #[test]
    fn parses_times() {
        assert_eq!(parse_time_value("20261219", Some("DATE"), None), Some(IcsTime::Date(NaiveDate::from_ymd_opt(2026, 12, 19).unwrap())));
        assert!(matches!(parse_time_value("20261219T090000Z", None, Some("X")), Some(IcsTime::Utc(_))));
        assert_eq!(
            parse_time_value("20261219T0930", None, Some("Europe/Paris")),
            Some(IcsTime::Local(NaiveDate::from_ymd_opt(2026, 12, 19).unwrap().and_hms_opt(9, 30, 0).unwrap(), Some("Europe/Paris".into())))
        );
        assert!(matches!(parse_time_value("20261219T090000", None, None), Some(IcsTime::Local(_, None))));
        assert!(parse_time_value("2026-12-19", None, None).is_none());
        let p = parse_line("EXDATE;TZID=Europe/Paris:20261219T090000,20261226T090000").unwrap();
        assert_eq!(parse_time_prop(&p).len(), 2);
    }

    #[test]
    fn parses_durations_and_offsets() {
        assert_eq!(parse_duration("PT1H30M"), Some(Duration::minutes(90)));
        assert_eq!(parse_duration("P1D"), Some(Duration::days(1)));
        assert_eq!(parse_duration("P2W"), Some(Duration::days(14)));
        assert_eq!(parse_duration("-PT15M"), Some(Duration::minutes(-15)));
        assert_eq!(parse_duration("P1DT2H"), Some(Duration::hours(26)));
        assert_eq!(parse_duration("PT"), None);
        assert_eq!(parse_duration("P1H"), None);
        assert_eq!(parse_offset("-0500"), Some(-5 * 3600));
        assert_eq!(parse_offset("+0530"), Some(19800));
        assert_eq!(parse_offset("x"), None);
    }
}
