//! Events of one calendar on one day: time zones (IANA names and embedded
//! VTIMEZONEs), recurrence, EXDATE, RECURRENCE-ID overrides, cancellations.

use crate::ics::{self, Component, IcsTime};
use crate::rrule::{RRule, Until};
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone, Utc};
use chrono_tz::Tz;
use std::collections::{HashMap, HashSet};

/// Look up an IANA zone name, tolerating case and prefixes such as
/// `/mozilla.org/20050126_1/America/New_York`.
pub fn find_tz(name: &str) -> Option<Tz> {
    let name = name.trim().trim_matches('"');
    if name.is_empty() {
        return None;
    }
    if let Ok(tz) = name.parse::<Tz>() {
        return Some(tz);
    }
    if let Ok(tz) = tz_insensitive(name) {
        return Some(tz);
    }
    // Try ever shorter `/`-suffixes.
    let mut rest = name;
    while let Some((_, tail)) = rest.split_once('/') {
        if let Ok(tz) = tz_insensitive(tail) {
            return Some(tz);
        }
        rest = tail;
    }
    windows_zone(name).and_then(|n| n.parse().ok())
}

fn tz_insensitive(name: &str) -> Result<Tz, ()> {
    chrono_tz::TZ_VARIANTS.iter().copied().find(|tz| tz.name().eq_ignore_ascii_case(name)).ok_or(())
}

/// The most common Windows zone names (Outlook), for files whose
/// VTIMEZONE is missing.
fn windows_zone(name: &str) -> Option<&'static str> {
    Some(match name {
        "GMT Standard Time" => "Europe/London",
        "Coordinated Universal Time" => "UTC",
        "Eastern Standard Time" => "America/New_York",
        "Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "US Mountain Standard Time" => "America/Phoenix",
        "Pacific Standard Time" => "America/Los_Angeles",
        "Alaskan Standard Time" => "America/Anchorage",
        "Hawaiian Standard Time" => "Pacific/Honolulu",
        "Atlantic Standard Time" => "America/Halifax",
        "Canada Central Standard Time" => "America/Regina",
        "Greenwich Standard Time" => "Atlantic/Reykjavik",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Romance Standard Time" => "Europe/Paris",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Central European Standard Time" => "Europe/Warsaw",
        "E. Europe Standard Time" => "Europe/Chisinau",
        "FLE Standard Time" => "Europe/Kiev",
        "GTB Standard Time" => "Europe/Bucharest",
        "Russian Standard Time" => "Europe/Moscow",
        "Israel Standard Time" => "Asia/Jerusalem",
        "India Standard Time" => "Asia/Kolkata",
        "China Standard Time" => "Asia/Shanghai",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Korea Standard Time" => "Asia/Seoul",
        "Singapore Standard Time" => "Asia/Singapore",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "E. Australia Standard Time" => "Australia/Brisbane",
        "Cen. Australia Standard Time" => "Australia/Adelaide",
        "W. Australia Standard Time" => "Australia/Perth",
        "New Zealand Standard Time" => "Pacific/Auckland",
        "E. South America Standard Time" => "America/Sao_Paulo",
        "SA Pacific Standard Time" => "America/Bogota",
        "South Africa Standard Time" => "Africa/Johannesburg",
        _ => return None,
    })
}

/// One STANDARD/DAYLIGHT part of a VTIMEZONE.
#[derive(Debug, Clone)]
struct Observance {
    start: NaiveDateTime,
    offset_from: i32,
    offset_to: i32,
    rrule: Option<RRule>,
    rdates: Vec<NaiveDateTime>,
}

/// A zone defined in the file itself.
#[derive(Debug, Clone)]
pub struct VTimezone {
    observances: Vec<Observance>,
}

impl VTimezone {
    fn from_component(c: &Component) -> Option<(String, VTimezone)> {
        let id = c.get("TZID")?.value.trim().to_string();
        let observances = c
            .children
            .iter()
            .filter(|o| o.name == "STANDARD" || o.name == "DAYLIGHT")
            .filter_map(|o| {
                let start = ics::parse_datetime(&o.get("DTSTART")?.value)?.0;
                let offset_to = ics::parse_offset(&o.get("TZOFFSETTO")?.value)?;
                let offset_from = o.get("TZOFFSETFROM").and_then(|p| ics::parse_offset(&p.value)).unwrap_or(offset_to);
                let rrule = o.get("RRULE").and_then(|p| RRule::parse(&p.value));
                let rdates = o.all("RDATE").flat_map(ics::parse_time_prop).map(|t| t.naive()).collect();
                Some(Observance { start, offset_from, offset_to, rrule, rdates })
            })
            .collect::<Vec<_>>();
        (!observances.is_empty()).then_some((id, VTimezone { observances }))
    }

    /// UTC offset in seconds for a wall-clock time in this zone.
    fn offset_at(&self, t: NaiveDateTime) -> i32 {
        let mut best: Option<(NaiveDateTime, i32)> = None;
        let lookback = t - Duration::days(400);
        for o in &self.observances {
            let mut onsets: Vec<NaiveDateTime> = o.rdates.iter().copied().filter(|d| *d <= t).collect();
            if o.start <= t {
                onsets.push(o.start);
            }
            if let Some(r) = &o.rrule {
                let until = r.until_raw.as_deref().and_then(ics::parse_datetime).map(|(u, utc)| {
                    // An UTC UNTIL: move it to this observance's wall clock.
                    Until::At(if utc { u + Duration::seconds(o.offset_from as i64) } else { u })
                });
                onsets.extend(r.expand(o.start, until, lookback.max(o.start), t + Duration::seconds(1)));
            }
            if let Some(latest) = onsets.into_iter().max() {
                if best.is_none_or(|(b, _)| latest > b) {
                    best = Some((latest, o.offset_to));
                }
            }
        }
        match best {
            Some((_, off)) => off,
            // Before every onset: the earliest observance's "from" offset.
            None => self.observances.iter().min_by_key(|o| o.start).map(|o| o.offset_from).unwrap_or(0),
        }
    }
}

/// How wall-clock times of an event map to instants.
#[derive(Debug, Clone)]
enum Zone<'a> {
    Tz(Tz),
    V(&'a VTimezone),
}

impl Zone<'_> {
    fn to_utc(&self, t: NaiveDateTime) -> DateTime<Utc> {
        match self {
            Zone::Tz(tz) => local_to_utc(*tz, t),
            Zone::V(v) => Utc.from_utc_datetime(&(t - Duration::seconds(v.offset_at(t) as i64))),
        }
    }

    fn to_local(&self, t: DateTime<Utc>) -> NaiveDateTime {
        match self {
            Zone::Tz(tz) => t.with_timezone(tz).naive_local(),
            Zone::V(v) => {
                let guess = t.naive_utc() + Duration::seconds(v.offset_at(t.naive_utc()) as i64);
                t.naive_utc() + Duration::seconds(v.offset_at(guess) as i64)
            }
        }
    }
}

/// A wall-clock time in `tz` as an instant. Ambiguous times (clocks going
/// back) take the first; times in a gap (clocks going forward) move ahead
/// by the gap, as RFC 5545 asks.
pub fn local_to_utc(tz: Tz, t: NaiveDateTime) -> DateTime<Utc> {
    match tz.from_local_datetime(&t).earliest() {
        Some(d) => d.with_timezone(&Utc),
        None => {
            // In a gap: use the offset from before it.
            let before = tz.from_utc_datetime(&(t - Duration::hours(24))).offset().fix().local_minus_utc();
            Utc.from_utc_datetime(&(t - Duration::seconds(before as i64)))
        }
    }
}

/// When one occurrence happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum When {
    /// Dates; `end` is exclusive.
    AllDay { start: NaiveDate, end: NaiveDate },
    Timed { start: DateTime<Utc>, end: DateTime<Utc> },
}

/// The identity of an occurrence, for EXDATE and RECURRENCE-ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Date(NaiveDate),
    Instant(DateTime<Utc>),
}

#[derive(Debug, Clone)]
struct Event {
    uid: String,
    summary: String,
    location: Option<String>,
    cancelled: bool,
    start: IcsTime,
    end: Option<IcsTime>,
    duration: Option<Duration>,
    rrule: Option<RRule>,
    rdates: Vec<IcsTime>,
    exdates: Vec<IcsTime>,
    recurrence_id: Option<IcsTime>,
}

impl Event {
    fn from_component(c: &Component) -> Option<Event> {
        let sp = c.get("DTSTART")?;
        let start = ics::parse_time_value(&sp.value, sp.param("VALUE"), sp.param("TZID"))?;
        let end = c.get("DTEND").and_then(|p| ics::parse_time_value(&p.value, p.param("VALUE"), p.param("TZID")));
        let text = |name: &str| c.get(name).map(|p| ics::unescape_text(&p.value)).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        Some(Event {
            uid: c.get("UID").map(|p| p.value.trim().to_string()).unwrap_or_default(),
            summary: text("SUMMARY").unwrap_or_else(|| "(no title)".to_string()),
            location: text("LOCATION"),
            cancelled: c.get("STATUS").is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED")),
            start,
            end,
            duration: c.get("DURATION").and_then(|p| ics::parse_duration(&p.value)),
            rrule: c.get("RRULE").and_then(|p| RRule::parse(&p.value)),
            rdates: c.all("RDATE").flat_map(ics::parse_time_prop).collect(),
            exdates: c.all("EXDATE").flat_map(ics::parse_time_prop).collect(),
            recurrence_id: c.get("RECURRENCE-ID").and_then(|p| ics::parse_time_value(&p.value, p.param("VALUE"), p.param("TZID"))),
        })
    }
}

/// A parsed calendar file.
#[derive(Debug, Clone)]
pub struct Calendar {
    events: Vec<Event>,
    zones: HashMap<String, VTimezone>,
}

/// One item to show on a day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub summary: String,
    pub location: Option<String>,
    pub when: When,
}

impl Calendar {
    pub fn parse(raw: &[u8]) -> Calendar {
        let mut events = Vec::new();
        let mut zones = HashMap::new();
        fn walk(c: &Component, events: &mut Vec<Event>, zones: &mut HashMap<String, VTimezone>) {
            for child in &c.children {
                match child.name.as_str() {
                    "VEVENT" => events.extend(Event::from_component(child)),
                    "VTIMEZONE" => zones.extend(VTimezone::from_component(child)),
                    "VCALENDAR" => walk(child, events, zones),
                    _ => {} // VTODO, VJOURNAL, VFREEBUSY…
                }
            }
        }
        for top in ics::parse(raw) {
            if top.name == "VCALENDAR" {
                walk(&top, &mut events, &mut zones);
            } else if top.name == "VEVENT" {
                events.extend(Event::from_component(&top));
            }
        }
        Calendar { events, zones }
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    fn zone<'a>(&'a self, tzid: Option<&str>, floating: Tz) -> Zone<'a> {
        let Some(id) = tzid else { return Zone::Tz(floating) };
        // An IANA name wins (Google, iCloud); else the file's own VTIMEZONE
        // (Outlook's Windows names); else a known Windows name; else floating.
        if let Ok(tz) = id.trim().parse::<Tz>() {
            return Zone::Tz(tz);
        }
        if let Some(v) = self.zones.get(id.trim()) {
            return Zone::V(v);
        }
        find_tz(id).map(Zone::Tz).unwrap_or(Zone::Tz(floating))
    }

    fn instant(&self, t: &IcsTime, floating: Tz) -> DateTime<Utc> {
        match t {
            IcsTime::Utc(u) => Utc.from_utc_datetime(u),
            IcsTime::Local(l, tz) => self.zone(tz.as_deref(), floating).to_utc(*l),
            IcsTime::Date(d) => self.zone(None, floating).to_utc(d.and_time(NaiveTime::MIN)),
        }
    }

    fn key(&self, t: &IcsTime, floating: Tz) -> Key {
        match t {
            IcsTime::Date(d) => Key::Date(*d),
            other => Key::Instant(self.instant(other, floating)),
        }
    }

    /// The events overlapping `day` (midnight to midnight in `tz`); floating
    /// times are read in `tz` too. Sorted: all-day first, then by start.
    pub fn items_on(&self, day: NaiveDate, tz: Tz) -> Vec<Item> {
        let win_start = local_to_utc(tz, day.and_time(NaiveTime::MIN));
        let win_end = local_to_utc(tz, (day + Duration::days(1)).and_time(NaiveTime::MIN));
        let overlaps = |w: &When| match *w {
            When::AllDay { start, end } => start <= day && day < end.max(start + Duration::days(1)),
            When::Timed { start, end } => {
                if end > start {
                    start < win_end && end > win_start
                } else {
                    start >= win_start && start < win_end
                }
            }
        };

        // Overrides by UID: their RECURRENCE-ID keys.
        let mut overridden: HashMap<&str, HashSet<Key>> = HashMap::new();
        for e in &self.events {
            if let Some(rid) = &e.recurrence_id {
                overridden.entry(e.uid.as_str()).or_default().insert(self.key(rid, tz));
                // A DATE-TIME RECURRENCE-ID may also be matched by its date
                // for all-day series written sloppily.
                if let IcsTime::Date(d) = rid {
                    overridden.entry(e.uid.as_str()).or_default().insert(Key::Date(*d));
                }
            }
        }

        let mut seen: HashSet<(String, When)> = HashSet::new();
        let mut out = Vec::new();
        for e in &self.events {
            if e.cancelled {
                continue;
            }
            let occurrences = if e.recurrence_id.is_some() {
                self.single(e, tz).into_iter().collect()
            } else {
                self.occurrences(e, day, tz, overridden.get(e.uid.as_str()))
            };
            for when in occurrences {
                if overlaps(&when) && seen.insert((e.summary.clone(), when)) {
                    out.push(Item { summary: e.summary.clone(), location: e.location.clone(), when });
                }
            }
        }
        out.sort_by(|a, b| {
            let rank = |w: &When| match w {
                When::AllDay { .. } => 0,
                When::Timed { .. } => 1,
            };
            rank(&a.when).cmp(&rank(&b.when)).then(a.when.cmp(&b.when)).then(a.summary.cmp(&b.summary))
        });
        out
    }

    /// End of an occurrence starting at `start` (same kind as DTSTART).
    fn single(&self, e: &Event, tz: Tz) -> Option<When> {
        match &e.start {
            IcsTime::Date(d) => Some(When::AllDay { start: *d, end: self.all_day_end(e, *d) }),
            other => {
                let start = self.instant(other, tz);
                Some(When::Timed { start, end: start + self.timed_duration(e, tz) })
            }
        }
    }

    fn all_day_end(&self, e: &Event, start: NaiveDate) -> NaiveDate {
        let end = match (&e.end, e.duration) {
            (Some(end), _) => end.naive().date(),
            (None, Some(d)) => start + Duration::days(d.num_days().max(1)),
            _ => start + Duration::days(1),
        };
        end.max(start + Duration::days(1))
    }

    fn timed_duration(&self, e: &Event, tz: Tz) -> Duration {
        match (&e.end, e.duration) {
            (Some(end), _) => (self.instant(end, tz) - self.instant(&e.start, tz)).max(Duration::zero()),
            (None, Some(d)) => d.max(Duration::zero()),
            _ => Duration::zero(),
        }
    }

    /// Every occurrence of a master event that could touch `day`.
    fn occurrences(&self, e: &Event, day: NaiveDate, tz: Tz, overridden: Option<&HashSet<Key>>) -> Vec<When> {
        let Some(first) = self.single(e, tz) else { return Vec::new() };
        if e.rrule.is_none() && e.rdates.is_empty() {
            return vec![first];
        }
        let (zone, all_day) = match &e.start {
            IcsTime::Local(_, id) => (self.zone(id.as_deref(), tz), false),
            IcsTime::Utc(_) => (Zone::Tz(Tz::UTC), false),
            IcsTime::Date(_) => (Zone::Tz(tz), true),
        };
        let dtstart = e.start.naive();
        let (dur_days, timed_dur, allday_len) = match first {
            When::AllDay { start, end } => ((end - start).num_days(), Duration::zero(), end - start),
            When::Timed { start, end } => ((end - start).num_days(), end - start, Duration::zero()),
        };
        // Wall-clock search range, generous around the day.
        let from = (day - Duration::days(dur_days + 2)).and_time(NaiveTime::MIN);
        let to = (day + Duration::days(3)).and_time(NaiveTime::MIN);

        let mut starts: Vec<NaiveDateTime> = Vec::new();
        if let Some(r) = &e.rrule {
            let until = r.until_raw.as_deref().and_then(|u| match ics::parse_time_value(u, None, None)? {
                IcsTime::Date(d) => Some(if all_day { Until::Date(d) } else { Until::At(d.and_hms_opt(23, 59, 59)?) }),
                IcsTime::Utc(u) => Some(if all_day {
                    // Compare dates in the display zone.
                    Until::Date(Utc.from_utc_datetime(&u).with_timezone(&tz).date_naive())
                } else {
                    Until::At(zone.to_local(Utc.from_utc_datetime(&u)))
                }),
                IcsTime::Local(l, _) => Some(Until::At(l)),
            });
            starts.extend(r.expand(dtstart, until, from, to));
        } else if dtstart >= from && dtstart < to {
            starts.push(dtstart);
        }
        for rd in &e.rdates {
            let t = match rd {
                IcsTime::Date(d) => d.and_time(if all_day { NaiveTime::MIN } else { dtstart.time() }),
                IcsTime::Utc(u) => zone.to_local(Utc.from_utc_datetime(u)),
                IcsTime::Local(l, id) => match id {
                    Some(_) => zone.to_local(self.instant(rd, tz)),
                    None => *l,
                },
            };
            if t >= from && t < to {
                starts.push(t);
            }
        }
        starts.sort();
        starts.dedup();

        let ex_keys: HashSet<Key> = e.exdates.iter().map(|x| self.key(x, tz)).collect();
        let ex_dates: HashSet<NaiveDate> = e.exdates.iter().filter_map(|x| if let IcsTime::Date(d) = x { Some(*d) } else { None }).collect();
        let mut out = Vec::new();
        for s in starts {
            let (when, key) = if all_day {
                let d = s.date();
                (When::AllDay { start: d, end: d + allday_len }, Key::Date(d))
            } else {
                let i = zone.to_utc(s);
                (When::Timed { start: i, end: i + timed_dur }, Key::Instant(i))
            };
            if ex_keys.contains(&key) || ex_dates.contains(&s.date()) {
                continue;
            }
            if overridden.is_some_and(|o| o.contains(&key) || o.contains(&Key::Date(s.date())) && all_day) {
                continue;
            }
            out.push(when);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::{America, Europe};

    fn d(y: i32, m: u32, dd: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, dd).unwrap()
    }
    fn wrap(events: &str) -> Vec<u8> {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\n{events}END:VCALENDAR\r\n").into_bytes()
    }
    fn titles(cal: &Calendar, day: NaiveDate, tz: Tz) -> Vec<String> {
        cal.items_on(day, tz).into_iter().map(|i| i.summary).collect()
    }
    fn local_times(cal: &Calendar, day: NaiveDate, tz: Tz) -> Vec<(String, String, String)> {
        cal.items_on(day, tz)
            .into_iter()
            .filter_map(|i| match i.when {
                When::Timed { start, end } => Some((
                    i.summary,
                    start.with_timezone(&tz).format("%m-%d %H:%M").to_string(),
                    end.with_timezone(&tz).format("%m-%d %H:%M").to_string(),
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn finds_zones() {
        assert_eq!(find_tz("America/Chicago"), Some(America::Chicago));
        assert_eq!(find_tz("america/chicago"), Some(America::Chicago));
        assert_eq!(find_tz("/mozilla.org/20050126_1/America/New_York"), Some(America::New_York));
        assert_eq!(find_tz("Pacific Standard Time"), Some(America::Los_Angeles));
        assert_eq!(find_tz("GMT Standard Time"), Some(Europe::London));
        assert_eq!(find_tz("Nowhere/Special"), None);
    }

    #[test]
    fn utc_tzid_and_floating_times() {
        let cal = Calendar::parse(&wrap(
            "BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:UTC\r\nDTSTART:20261219T150000Z\r\nDTEND:20261219T160000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:2\r\nSUMMARY:Paris\r\nDTSTART;TZID=Europe/Paris:20261219T090000\r\nDTEND;TZID=Europe/Paris:20261219T100000\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:3\r\nSUMMARY:Floating\r\nDTSTART:20261219T120000\r\nDTEND:20261219T123000\r\nEND:VEVENT\r\n",
        ));
        let t = local_times(&cal, d(2026, 12, 19), America::Chicago);
        assert_eq!(
            t,
            [
                ("Paris".to_string(), "12-19 02:00".to_string(), "12-19 03:00".to_string()),
                ("UTC".to_string(), "12-19 09:00".to_string(), "12-19 10:00".to_string()),
                ("Floating".to_string(), "12-19 12:00".to_string(), "12-19 12:30".to_string()),
            ]
        );
    }

    #[test]
    fn day_boundary_follows_the_display_zone() {
        // 03:00 UTC on the 20th is the evening of the 19th in Chicago.
        let cal = Calendar::parse(&wrap("BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Late\r\nDTSTART:20261220T030000Z\r\nDTEND:20261220T040000Z\r\nEND:VEVENT\r\n"));
        assert_eq!(titles(&cal, d(2026, 12, 19), America::Chicago), ["Late"]);
        assert!(titles(&cal, d(2026, 12, 20), America::Chicago).is_empty());
        assert_eq!(titles(&cal, d(2026, 12, 20), Tz::UTC), ["Late"]);
    }

    #[test]
    fn spans_midnight_on_both_days() {
        let cal = Calendar::parse(&wrap(
            "BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Night\r\nDTSTART;TZID=Europe/Berlin:20261219T220000\r\nDTEND;TZID=Europe/Berlin:20261220T020000\r\nEND:VEVENT\r\n",
        ));
        assert_eq!(titles(&cal, d(2026, 12, 19), Europe::Berlin), ["Night"]);
        assert_eq!(titles(&cal, d(2026, 12, 20), Europe::Berlin), ["Night"]);
        assert!(titles(&cal, d(2026, 12, 21), Europe::Berlin).is_empty());
        // Ending exactly at midnight is not on the next day.
        let cal = Calendar::parse(&wrap("BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:E\r\nDTSTART:20261219T220000\r\nDTEND:20261220T000000\r\nEND:VEVENT\r\n"));
        assert!(titles(&cal, d(2026, 12, 20), Tz::UTC).is_empty());
    }

    #[test]
    fn all_day_and_multi_day() {
        let cal = Calendar::parse(&wrap(
            "BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:One\r\nDTSTART;VALUE=DATE:20261219\r\nDTEND;VALUE=DATE:20261220\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:2\r\nSUMMARY:Trip\r\nDTSTART;VALUE=DATE:20261218\r\nDTEND;VALUE=DATE:20261221\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:3\r\nSUMMARY:NoEnd\r\nDTSTART;VALUE=DATE:20261219\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:4\r\nSUMMARY:Dur\r\nDTSTART;VALUE=DATE:20261217\r\nDURATION:P3D\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:5\r\nSUMMARY:Meeting\r\nDTSTART:20261219T090000Z\r\nDURATION:PT30M\r\nEND:VEVENT\r\n",
        ));
        let items = cal.items_on(d(2026, 12, 19), Tz::UTC);
        let names: Vec<_> = items.iter().map(|i| i.summary.as_str()).collect();
        // All-day first (by start date, then title), then timed.
        assert_eq!(names, ["Dur", "Trip", "NoEnd", "One", "Meeting"]);
        assert_eq!(titles(&cal, d(2026, 12, 20), Tz::UTC), ["Trip"]);
        assert!(titles(&cal, d(2026, 12, 21), Tz::UTC).is_empty()); // DTEND exclusive
        assert_eq!(titles(&cal, d(2026, 12, 18), Tz::UTC), ["Dur", "Trip"]);
        match items[4].when {
            When::Timed { start, end } => assert_eq!(end - start, Duration::minutes(30)),
            _ => panic!(),
        }
    }

    #[test]
    fn all_day_ignores_display_zone() {
        let cal = Calendar::parse(&wrap("BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Hol\r\nDTSTART;VALUE=DATE:20261225\r\nEND:VEVENT\r\n"));
        assert_eq!(titles(&cal, d(2026, 12, 25), chrono_tz::Pacific::Auckland), ["Hol"]);
        assert_eq!(titles(&cal, d(2026, 12, 25), chrono_tz::Pacific::Honolulu), ["Hol"]);
    }

    #[test]
    fn recurring_across_dst_keeps_wall_time() {
        // Weekly 09:00 New York; DST ends 2026-11-01.
        let cal = Calendar::parse(&wrap(
            "BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Standup\r\nDTSTART;TZID=America/New_York:20261026T090000\r\nDTEND;TZID=America/New_York:20261026T091500\r\nRRULE:FREQ=WEEKLY;BYDAY=MO\r\nEND:VEVENT\r\n",
        ));
        let before = cal.items_on(d(2026, 10, 26), Tz::UTC);
        let after = cal.items_on(d(2026, 11, 2), Tz::UTC);
        let start = |i: &Item| match i.when {
            When::Timed { start, .. } => start.format("%H:%M").to_string(),
            _ => String::new(),
        };
        assert_eq!(start(&before[0]), "13:00");
        assert_eq!(start(&after[0]), "14:00");
        assert_eq!(local_times(&cal, d(2026, 11, 2), America::New_York)[0].1, "11-02 09:00");
    }

    #[test]
    fn dst_gap_and_ambiguous_times() {
        // 2026-03-08 02:30 doesn't exist in New York; 2026-11-01 01:30 happens twice.
        let gap = local_to_utc(America::New_York, d(2026, 3, 8).and_hms_opt(2, 30, 0).unwrap());
        assert_eq!(gap.format("%H:%M").to_string(), "07:30"); // read as 03:30 EDT
        let amb = local_to_utc(America::New_York, d(2026, 11, 1).and_hms_opt(1, 30, 0).unwrap());
        assert_eq!(amb.format("%H:%M").to_string(), "05:30"); // first (EDT)
    }

    #[test]
    fn day_length_on_dst_change() {
        // A 23-hour day: an event at 23:30 local is still that day.
        let cal = Calendar::parse(&wrap("BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:X\r\nDTSTART;TZID=Europe/London:20260329T233000\r\nEND:VEVENT\r\n"));
        assert_eq!(titles(&cal, d(2026, 3, 29), Europe::London), ["X"]);
        assert!(titles(&cal, d(2026, 3, 30), Europe::London).is_empty());
    }

    #[test]
    fn vtimezone_with_windows_name() {
        let src = "BEGIN:VTIMEZONE\r\nTZID:My Custom Zone\r\nBEGIN:STANDARD\r\nDTSTART:16011104T020000\r\nRRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11\r\nTZOFFSETFROM:-0400\r\nTZOFFSETTO:-0500\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nDTSTART:16010311T020000\r\nRRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3\r\nTZOFFSETFROM:-0500\r\nTZOFFSETTO:-0400\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n\
            BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Summer\r\nDTSTART;TZID=My Custom Zone:20260715T090000\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:2\r\nSUMMARY:Winter\r\nDTSTART;TZID=My Custom Zone:20261215T090000\r\nEND:VEVENT\r\n";
        let cal = Calendar::parse(&wrap(src));
        let s = |day| match cal.items_on(day, Tz::UTC)[0].when {
            When::Timed { start, .. } => start.format("%H:%M").to_string(),
            _ => String::new(),
        };
        assert_eq!(s(d(2026, 7, 15)), "13:00");
        assert_eq!(s(d(2026, 12, 15)), "14:00");
    }

    #[test]
    fn exdate_removes_occurrences() {
        let cal = Calendar::parse(&wrap(
            "BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Daily\r\nDTSTART;TZID=Europe/Paris:20261214T090000\r\nRRULE:FREQ=DAILY\r\nEXDATE;TZID=Europe/Paris:20261216T090000,20261217T090000\r\nEXDATE:20261218T080000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:2\r\nSUMMARY:AllDay\r\nDTSTART;VALUE=DATE:20261214\r\nRRULE:FREQ=DAILY;COUNT=10\r\nEXDATE;VALUE=DATE:20261215\r\nEND:VEVENT\r\n",
        ));
        assert_eq!(titles(&cal, d(2026, 12, 15), Europe::Paris), ["Daily"]);
        assert!(titles(&cal, d(2026, 12, 16), Europe::Paris).contains(&"AllDay".to_string()));
        assert!(!titles(&cal, d(2026, 12, 16), Europe::Paris).contains(&"Daily".to_string()));
        assert!(!titles(&cal, d(2026, 12, 17), Europe::Paris).contains(&"Daily".to_string()));
        assert!(!titles(&cal, d(2026, 12, 18), Europe::Paris).contains(&"Daily".to_string()));
        assert_eq!(titles(&cal, d(2026, 12, 19), Europe::Paris), ["AllDay", "Daily"]);
        assert!(!titles(&cal, d(2026, 12, 15), Europe::Paris).contains(&"AllDay".to_string()));
    }

    #[test]
    fn recurrence_id_moves_and_cancels() {
        let cal = Calendar::parse(&wrap(
            "BEGIN:VEVENT\r\nUID:s\r\nSUMMARY:Sync\r\nDTSTART:20261214T150000Z\r\nDTEND:20261214T160000Z\r\nRRULE:FREQ=DAILY;COUNT=7\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID:20261216T150000Z\r\nSUMMARY:Sync (moved)\r\nDTSTART:20261217T180000Z\r\nDTEND:20261217T190000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID:20261218T150000Z\r\nSTATUS:CANCELLED\r\nSUMMARY:Sync\r\nDTSTART:20261218T150000Z\r\nEND:VEVENT\r\n",
        ));
        assert!(titles(&cal, d(2026, 12, 16), Tz::UTC).is_empty());
        assert_eq!(titles(&cal, d(2026, 12, 17), Tz::UTC), ["Sync", "Sync (moved)"]);
        assert!(titles(&cal, d(2026, 12, 18), Tz::UTC).is_empty());
        assert_eq!(titles(&cal, d(2026, 12, 19), Tz::UTC), ["Sync"]);
        assert!(titles(&cal, d(2026, 12, 21), Tz::UTC).is_empty()); // COUNT=7 ends on the 20th
    }

    #[test]
    fn recurrence_id_with_tzid() {
        let cal = Calendar::parse(&wrap(
            "BEGIN:VEVENT\r\nUID:s\r\nSUMMARY:Weekly\r\nDTSTART;TZID=America/Chicago:20261201T100000\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID;TZID=America/Chicago:20261215T100000\r\nSUMMARY:Weekly (late)\r\nDTSTART;TZID=America/Chicago:20261215T140000\r\nEND:VEVENT\r\n",
        ));
        assert_eq!(titles(&cal, d(2026, 12, 15), America::Chicago), ["Weekly (late)"]);
        assert_eq!(titles(&cal, d(2026, 12, 22), America::Chicago), ["Weekly"]);
    }

    #[test]
    fn cancelled_vtodo_and_junk() {
        let cal = Calendar::parse(&wrap(
            "junk line\r\nBEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Gone\r\nSTATUS:CANCELLED\r\nDTSTART:20261219T090000Z\r\nEND:VEVENT\r\n\
             BEGIN:VTODO\r\nUID:2\r\nSUMMARY:Todo\r\nDTSTART:20261219T090000Z\r\nEND:VTODO\r\n\
             BEGIN:VJOURNAL\r\nUID:3\r\nSUMMARY:Journal\r\nDTSTART:20261219T090000Z\r\nEND:VJOURNAL\r\n\
             BEGIN:VEVENT\r\nUID:4\r\nSUMMARY:Bad date\r\nDTSTART:soon\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:5\r\nSUMMARY:Kept\\, really\r\nLOCATION:Room \\;1\r\nDTSTART:20261219T090000Z\r\nEND:VEVENT\r\n",
        ));
        let items = cal.items_on(d(2026, 12, 19), Tz::UTC);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].summary, "Kept, really");
        assert_eq!(items[0].location.as_deref(), Some("Room ;1"));
    }

    #[test]
    fn recurring_all_day_multi_day() {
        // A 2-day all-day event every week on Fri.
        let cal = Calendar::parse(&wrap(
            "BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Weekend trip\r\nDTSTART;VALUE=DATE:20261204\r\nDTEND;VALUE=DATE:20261206\r\nRRULE:FREQ=WEEKLY;UNTIL=20261218\r\nEND:VEVENT\r\n",
        ));
        assert_eq!(titles(&cal, d(2026, 12, 12), Tz::UTC), ["Weekend trip"]);
        assert!(titles(&cal, d(2026, 12, 13), Tz::UTC).is_empty());
        assert_eq!(titles(&cal, d(2026, 12, 19), Tz::UTC), ["Weekend trip"]);
        assert!(titles(&cal, d(2026, 12, 25), Tz::UTC).is_empty());
    }

    #[test]
    fn until_in_utc_for_zoned_series() {
        // Google writes UNTIL in UTC: last one is 2026-12-17 09:00 Chicago (15:00Z).
        let cal = Calendar::parse(&wrap(
            "BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:U\r\nDTSTART;TZID=America/Chicago:20261214T090000\r\nRRULE:FREQ=DAILY;UNTIL=20261217T150000Z\r\nEND:VEVENT\r\n",
        ));
        assert_eq!(titles(&cal, d(2026, 12, 17), America::Chicago), ["U"]);
        assert!(titles(&cal, d(2026, 12, 18), America::Chicago).is_empty());
    }

    #[test]
    fn rdate_adds_occurrences() {
        let cal = Calendar::parse(&wrap(
            "BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:R\r\nDTSTART:20261201T090000Z\r\nRRULE:FREQ=MONTHLY;COUNT=2\r\nRDATE:20261219T090000Z\r\nEND:VEVENT\r\n",
        ));
        assert_eq!(titles(&cal, d(2026, 12, 19), Tz::UTC), ["R"]);
    }

    #[test]
    fn long_running_series_is_cheap_to_find() {
        let cal = Calendar::parse(&wrap("BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Old\r\nDTSTART:20000103T090000Z\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\n"));
        assert_eq!(titles(&cal, d(2026, 12, 19), Tz::UTC), ["Old"]);
    }
}
