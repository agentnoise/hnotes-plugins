//! RRULE expansion in wall-clock time (RFC 5545 §3.3.10): FREQ
//! DAILY/WEEKLY/MONTHLY/YEARLY with INTERVAL, COUNT, UNTIL, BYDAY (with
//! ordinals for MONTHLY/YEARLY), BYMONTHDAY, BYMONTH, BYSETPOS and WKST.
//! Other BY* parts are ignored; sub-daily frequencies are not expanded.

use chrono::{Datelike, Duration, Months, NaiveDate, NaiveDateTime, Weekday};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// The end of a rule, already in the series' wall-clock time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    /// Occurrences starting at or before this wall-clock time.
    At(NaiveDateTime),
    /// Occurrences on or before this date (a DATE-valued UNTIL).
    Date(NaiveDate),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RRule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    /// The raw UNTIL value (resolved against the series' zone by the caller).
    pub until_raw: Option<String>,
    /// (ordinal, weekday); ordinal 0 = every.
    pub by_day: Vec<(i32, Weekday)>,
    pub by_month_day: Vec<i32>,
    pub by_month: Vec<u32>,
    pub by_set_pos: Vec<i32>,
    pub wkst: Weekday,
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s.to_ascii_uppercase().as_str() {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

fn int_list(v: &str) -> Vec<i32> {
    v.split(',').filter_map(|x| x.trim().trim_start_matches('+').parse().ok()).collect()
}

impl RRule {
    /// Parse an RRULE value. `None` if FREQ is missing or not one we expand.
    pub fn parse(value: &str) -> Option<RRule> {
        let mut r = RRule {
            freq: Freq::Daily,
            interval: 1,
            count: None,
            until_raw: None,
            by_day: Vec::new(),
            by_month_day: Vec::new(),
            by_month: Vec::new(),
            by_set_pos: Vec::new(),
            wkst: Weekday::Mon,
        };
        let mut freq = None;
        for part in value.trim().split(';') {
            let Some((k, v)) = part.split_once('=') else { continue };
            let v = v.trim();
            match k.trim().to_ascii_uppercase().as_str() {
                "FREQ" => {
                    freq = Some(match v.to_ascii_uppercase().as_str() {
                        "DAILY" => Freq::Daily,
                        "WEEKLY" => Freq::Weekly,
                        "MONTHLY" => Freq::Monthly,
                        "YEARLY" => Freq::Yearly,
                        _ => return None,
                    })
                }
                "INTERVAL" => r.interval = v.parse().ok().filter(|n| *n > 0).unwrap_or(1),
                "COUNT" => r.count = v.parse().ok(),
                "UNTIL" => r.until_raw = Some(v.to_string()),
                "BYDAY" => {
                    r.by_day = v
                        .split(',')
                        .filter_map(|d| {
                            let d = d.trim();
                            if d.len() < 2 {
                                return None;
                            }
                            let (n, w) = d.split_at(d.len() - 2);
                            let n = if n.is_empty() || n == "+" { 0 } else { n.trim_start_matches('+').parse().ok()? };
                            Some((n, weekday(w)?))
                        })
                        .collect()
                }
                "BYMONTHDAY" => r.by_month_day = int_list(v).into_iter().filter(|d| *d != 0 && d.abs() <= 31).collect(),
                "BYMONTH" => r.by_month = int_list(v).into_iter().filter(|m| (1..=12).contains(m)).map(|m| m as u32).collect(),
                "BYSETPOS" => r.by_set_pos = int_list(v).into_iter().filter(|p| *p != 0).collect(),
                "WKST" => r.wkst = weekday(v).unwrap_or(Weekday::Mon),
                _ => {}
            }
        }
        r.freq = freq?;
        Some(r)
    }

    /// Occurrence start times `t` with `from <= t < to` (wall clock).
    /// `dtstart` is always the first occurrence and counts toward COUNT.
    pub fn expand(&self, dtstart: NaiveDateTime, until: Option<Until>, from: NaiveDateTime, to: NaiveDateTime) -> Vec<NaiveDateTime> {
        let mut out = Vec::new();
        let time = dtstart.time();
        let start_date = dtstart.date();
        let interval = self.interval.max(1) as i64;
        let past_until = |t: NaiveDateTime| match until {
            Some(Until::At(u)) => t > u,
            Some(Until::Date(d)) => t.date() > d,
            None => false,
        };
        // Without COUNT, skip whole periods that end before `from`.
        let mut k: i64 = 0;
        if self.count.is_none() && from.date() > start_date {
            let span = match self.freq {
                Freq::Daily => (from.date() - start_date).num_days(),
                Freq::Weekly => (from.date() - start_date).num_days() / 7,
                Freq::Monthly => months_between(start_date, from.date()),
                Freq::Yearly => (from.date().year() - start_date.year()) as i64,
            };
            k = (span / interval - 1).max(0);
        }
        let mut produced: u32 = 0;
        if k == 0 {
            // DTSTART itself.
            if past_until(dtstart) {
                return out;
            }
            produced = 1;
            if dtstart >= from && dtstart < to {
                out.push(dtstart);
            }
            if self.count == Some(1) {
                return out;
            }
        }
        let week0 = start_date - Duration::days(days_from_wkst(start_date.weekday(), self.wkst) as i64);
        // A rule that matches nothing (BYMONTHDAY=30;BYMONTH=2) must still end.
        let max_periods = 20_000;
        for _ in 0..max_periods {
            let (anchor, dates) = match self.freq {
                Freq::Daily => {
                    let d = start_date + Duration::days(k * interval);
                    (d, self.filter_day(d).then_some(d).into_iter().collect::<Vec<_>>())
                }
                Freq::Weekly => {
                    let ws = week0 + Duration::days(7 * k * interval);
                    (ws, self.weekly(ws, start_date))
                }
                Freq::Monthly => {
                    let Some(m) = first_of_month(start_date).checked_add_months(Months::new((k * interval) as u32)) else { break };
                    (m, self.monthly(m, start_date))
                }
                Freq::Yearly => {
                    let y = start_date.year() + (k * interval) as i32;
                    let Some(jan1) = NaiveDate::from_ymd_opt(y, 1, 1) else { break };
                    (jan1, self.yearly(y, start_date))
                }
            };
            k += 1;
            if anchor > to.date() {
                break;
            }
            let dates = apply_set_pos(dates, &self.by_set_pos);
            for d in dates {
                let t = d.and_time(time);
                if t <= dtstart {
                    continue;
                }
                if past_until(t) {
                    return out;
                }
                produced += 1;
                if t >= from && t < to {
                    out.push(t);
                }
                if self.count.is_some_and(|c| produced >= c) {
                    return out;
                }
            }
        }
        out
    }

    fn month_ok(&self, d: NaiveDate) -> bool {
        self.by_month.is_empty() || self.by_month.contains(&d.month())
    }

    /// DAILY: BYMONTH, BYMONTHDAY and BYDAY limit the days.
    fn filter_day(&self, d: NaiveDate) -> bool {
        self.month_ok(d)
            && (self.by_month_day.is_empty() || self.by_month_day.iter().any(|md| month_day_matches(d, *md)))
            && (self.by_day.is_empty() || self.by_day.iter().any(|(_, w)| *w == d.weekday()))
    }

    fn weekly(&self, week_start: NaiveDate, start_date: NaiveDate) -> Vec<NaiveDate> {
        let days: Vec<Weekday> = if self.by_day.is_empty() {
            vec![start_date.weekday()]
        } else {
            self.by_day.iter().map(|(_, w)| *w).collect()
        };
        let mut out: Vec<NaiveDate> = (0..7)
            .map(|i| week_start + Duration::days(i))
            .filter(|d| days.contains(&d.weekday()) && self.month_ok(*d))
            .collect();
        out.sort();
        out
    }

    fn monthly(&self, first: NaiveDate, start_date: NaiveDate) -> Vec<NaiveDate> {
        if !self.month_ok(first) {
            return Vec::new();
        }
        let days = month_days(first);
        self.days_in_span(&days, start_date, true)
    }

    fn yearly(&self, year: i32, start_date: NaiveDate) -> Vec<NaiveDate> {
        let months: Vec<u32> = if !self.by_month.is_empty() {
            self.by_month.clone()
        } else if !self.by_day.is_empty() && self.by_month_day.is_empty() {
            // BYDAY over the whole year (ordinals count within the year).
            let Some(jan1) = NaiveDate::from_ymd_opt(year, 1, 1) else { return Vec::new() };
            let days: Vec<NaiveDate> = jan1.iter_days().take_while(|d| d.year() == year).collect();
            return self.days_in_span(&days, start_date, false);
        } else {
            vec![start_date.month()]
        };
        let mut out = Vec::new();
        for m in months {
            if let Some(first) = NaiveDate::from_ymd_opt(year, m, 1) {
                out.extend(self.days_in_span(&month_days(first), start_date, true));
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// The days of one month (or year) the rule picks: BYMONTHDAY and/or
    /// BYDAY (ordinals within the span), else DTSTART's day of the month.
    fn days_in_span(&self, days: &[NaiveDate], start_date: NaiveDate, is_month: bool) -> Vec<NaiveDate> {
        let by_md = |d: &NaiveDate| self.by_month_day.iter().any(|md| month_day_matches(*d, *md));
        let mut out: Vec<NaiveDate> = if !self.by_day.is_empty() {
            let mut picked = Vec::new();
            for (n, w) in &self.by_day {
                let of_day: Vec<NaiveDate> = days.iter().copied().filter(|d| d.weekday() == *w).collect();
                if *n == 0 {
                    picked.extend(of_day);
                } else {
                    let idx = if *n > 0 { *n as i64 - 1 } else { of_day.len() as i64 + *n as i64 };
                    if idx >= 0 && (idx as usize) < of_day.len() {
                        picked.push(of_day[idx as usize]);
                    }
                }
            }
            if !self.by_month_day.is_empty() {
                picked.retain(by_md);
            }
            picked
        } else if !self.by_month_day.is_empty() {
            days.iter().copied().filter(by_md).collect()
        } else if is_month {
            // DTSTART's day; months without it are skipped (RFC 5545).
            days.iter().copied().filter(|d| d.day() == start_date.day()).collect()
        } else {
            Vec::new()
        };
        out.sort();
        out.dedup();
        out
    }
}

fn month_day_matches(d: NaiveDate, md: i32) -> bool {
    if md > 0 {
        d.day() as i32 == md
    } else {
        let len = days_in_month(d) as i32;
        d.day() as i32 == len + md + 1
    }
}

fn first_of_month(d: NaiveDate) -> NaiveDate {
    d.with_day(1).unwrap_or(d)
}

fn days_in_month(d: NaiveDate) -> u32 {
    let first = first_of_month(d);
    let next = first.checked_add_months(Months::new(1)).unwrap_or(first);
    (next - first).num_days() as u32
}

fn month_days(first: NaiveDate) -> Vec<NaiveDate> {
    first.iter_days().take(days_in_month(first) as usize).collect()
}

fn months_between(a: NaiveDate, b: NaiveDate) -> i64 {
    (b.year() as i64 - a.year() as i64) * 12 + b.month() as i64 - a.month() as i64
}

fn days_from_wkst(d: Weekday, wkst: Weekday) -> u32 {
    (d.num_days_from_monday() + 7 - wkst.num_days_from_monday()) % 7
}

fn apply_set_pos(dates: Vec<NaiveDate>, pos: &[i32]) -> Vec<NaiveDate> {
    if pos.is_empty() {
        return dates;
    }
    let n = dates.len() as i32;
    let mut out: Vec<NaiveDate> = pos
        .iter()
        .filter_map(|p| {
            let i = if *p > 0 { p - 1 } else { n + p };
            (0..n).contains(&i).then(|| dates[i as usize])
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(y: i32, m: u32, d: u32, h: u32, mi: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, mi, 0).unwrap()
    }
    fn days(v: &[NaiveDateTime]) -> Vec<String> {
        v.iter().map(|t| t.date().format("%Y-%m-%d").to_string()).collect()
    }
    fn exp(rule: &str, start: NaiveDateTime, until: Option<Until>, from: NaiveDateTime, to: NaiveDateTime) -> Vec<String> {
        days(&RRule::parse(rule).unwrap().expand(start, until, from, to))
    }

    #[test]
    fn parses() {
        let r = RRule::parse("FREQ=MONTHLY;INTERVAL=2;BYDAY=2MO,-1FR,+3TU,SU;BYMONTHDAY=1,-1;BYMONTH=1,13;COUNT=5;WKST=SU;UNTIL=20270101T000000Z").unwrap();
        assert_eq!(r.freq, Freq::Monthly);
        assert_eq!(r.interval, 2);
        assert_eq!(r.by_day, vec![(2, Weekday::Mon), (-1, Weekday::Fri), (3, Weekday::Tue), (0, Weekday::Sun)]);
        assert_eq!(r.by_month_day, vec![1, -1]);
        assert_eq!(r.by_month, vec![1]);
        assert_eq!(r.count, Some(5));
        assert_eq!(r.wkst, Weekday::Sun);
        assert_eq!(r.until_raw.as_deref(), Some("20270101T000000Z"));
        assert!(RRule::parse("FREQ=HOURLY").is_none());
        assert!(RRule::parse("INTERVAL=2").is_none());
    }

    #[test]
    fn daily_with_interval_and_count() {
        let s = dt(2026, 12, 1, 9, 0);
        assert_eq!(exp("FREQ=DAILY;INTERVAL=3;COUNT=4", s, None, dt(2026, 1, 1, 0, 0), dt(2027, 1, 1, 0, 0)), ["2026-12-01", "2026-12-04", "2026-12-07", "2026-12-10"]);
    }

    #[test]
    fn count_counts_from_dtstart_even_outside_window() {
        let s = dt(2026, 12, 1, 9, 0);
        assert_eq!(exp("FREQ=DAILY;COUNT=5", s, None, dt(2026, 12, 4, 0, 0), dt(2026, 12, 20, 0, 0)), ["2026-12-04", "2026-12-05"]);
    }

    #[test]
    fn until_is_inclusive() {
        let s = dt(2026, 12, 1, 9, 0);
        let r = exp("FREQ=DAILY", s, Some(Until::At(dt(2026, 12, 3, 9, 0))), dt(2026, 1, 1, 0, 0), dt(2027, 1, 1, 0, 0));
        assert_eq!(r, ["2026-12-01", "2026-12-02", "2026-12-03"]);
        let d = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let r = exp("FREQ=DAILY", s, Some(Until::Date(d)), dt(2026, 1, 1, 0, 0), dt(2027, 1, 1, 0, 0));
        assert_eq!(r, ["2026-12-01", "2026-12-02"]);
    }

    #[test]
    fn weekly_byday_and_interval() {
        // Tue 2026-12-01; every 2 weeks on Tue and Thu.
        let s = dt(2026, 12, 1, 9, 0);
        let r = exp("FREQ=WEEKLY;INTERVAL=2;BYDAY=TU,TH", s, None, dt(2026, 12, 1, 0, 0), dt(2026, 12, 31, 0, 0));
        assert_eq!(r, ["2026-12-01", "2026-12-03", "2026-12-15", "2026-12-17", "2026-12-29"]);
    }

    #[test]
    fn weekly_wkst_matters_with_interval() {
        // RFC 5545 example: Tue 1997-08-05, WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU.
        let s = dt(1997, 8, 5, 9, 0);
        let mo = exp("FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=MO", s, None, dt(1997, 1, 1, 0, 0), dt(1998, 1, 1, 0, 0));
        assert_eq!(mo, ["1997-08-05", "1997-08-10", "1997-08-19", "1997-08-24"]);
        let su = exp("FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU", s, None, dt(1997, 1, 1, 0, 0), dt(1998, 1, 1, 0, 0));
        assert_eq!(su, ["1997-08-05", "1997-08-17", "1997-08-19", "1997-08-31"]);
    }

    #[test]
    fn weekly_default_day_and_skip_ahead() {
        let s = dt(2020, 1, 6, 9, 0); // Monday
        let r = exp("FREQ=WEEKLY", s, None, dt(2026, 12, 14, 0, 0), dt(2026, 12, 22, 0, 0));
        assert_eq!(r, ["2026-12-14", "2026-12-21"]);
    }

    #[test]
    fn monthly_ordinal_bydays() {
        let s = dt(2026, 1, 12, 9, 0); // 2nd Monday of Jan 2026
        let r = exp("FREQ=MONTHLY;BYDAY=2MO", s, None, dt(2026, 1, 1, 0, 0), dt(2026, 5, 1, 0, 0));
        assert_eq!(r, ["2026-01-12", "2026-02-09", "2026-03-09", "2026-04-13"]);
        let s = dt(2026, 1, 30, 9, 0); // last Friday of Jan 2026
        let r = exp("FREQ=MONTHLY;BYDAY=-1FR", s, None, dt(2026, 1, 1, 0, 0), dt(2026, 5, 1, 0, 0));
        assert_eq!(r, ["2026-01-30", "2026-02-27", "2026-03-27", "2026-04-24"]);
    }

    #[test]
    fn monthly_bymonthday_and_skips_short_months() {
        let s = dt(2026, 1, 31, 9, 0);
        let r = exp("FREQ=MONTHLY", s, None, dt(2026, 1, 1, 0, 0), dt(2026, 6, 1, 0, 0));
        assert_eq!(r, ["2026-01-31", "2026-03-31", "2026-05-31"]);
        let s = dt(2026, 1, 1, 9, 0);
        let r = exp("FREQ=MONTHLY;BYMONTHDAY=1,-1", s, None, dt(2026, 1, 1, 0, 0), dt(2026, 3, 2, 0, 0));
        assert_eq!(r, ["2026-01-01", "2026-01-31", "2026-02-01", "2026-02-28", "2026-03-01"]);
    }

    #[test]
    fn monthly_bysetpos_last_weekday() {
        let s = dt(2026, 1, 30, 9, 0);
        let r = exp("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1", s, None, dt(2026, 1, 1, 0, 0), dt(2026, 6, 1, 0, 0));
        assert_eq!(r, ["2026-01-30", "2026-02-27", "2026-03-31", "2026-04-30", "2026-05-29"]);
    }

    #[test]
    fn monthly_friday_13th() {
        let s = dt(2026, 2, 13, 9, 0);
        let r = exp("FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13", s, None, dt(2026, 1, 1, 0, 0), dt(2027, 12, 31, 0, 0));
        assert_eq!(r, ["2026-02-13", "2026-03-13", "2026-11-13", "2027-08-13"]);
    }

    #[test]
    fn yearly_simple_and_leap_day() {
        let s = dt(2024, 2, 29, 0, 0);
        let r = exp("FREQ=YEARLY", s, None, dt(2024, 1, 1, 0, 0), dt(2033, 1, 1, 0, 0));
        assert_eq!(r, ["2024-02-29", "2028-02-29", "2032-02-29"]);
    }

    #[test]
    fn yearly_bymonth_byday() {
        // US Thanksgiving: 4th Thursday of November.
        let s = dt(2024, 11, 28, 0, 0);
        let r = exp("FREQ=YEARLY;BYMONTH=11;BYDAY=4TH", s, None, dt(2024, 1, 1, 0, 0), dt(2027, 12, 31, 0, 0));
        assert_eq!(r, ["2024-11-28", "2025-11-27", "2026-11-26", "2027-11-25"]);
        // Several months.
        let s = dt(2026, 3, 1, 0, 0);
        let r = exp("FREQ=YEARLY;BYMONTH=3,9;BYMONTHDAY=1;COUNT=4", s, None, dt(2026, 1, 1, 0, 0), dt(2030, 1, 1, 0, 0));
        assert_eq!(r, ["2026-03-01", "2026-09-01", "2027-03-01", "2027-09-01"]);
    }

    #[test]
    fn yearly_byday_within_year() {
        // The 20th Monday of the year (RFC example style).
        let s = dt(2026, 5, 18, 0, 0);
        let r = exp("FREQ=YEARLY;BYDAY=20MO;COUNT=2", s, None, dt(2026, 1, 1, 0, 0), dt(2030, 1, 1, 0, 0));
        assert_eq!(r, ["2026-05-18", "2027-05-17"]);
    }

    #[test]
    fn daily_filtered_by_bymonth() {
        let s = dt(2026, 12, 30, 9, 0);
        let r = exp("FREQ=DAILY;BYMONTH=1;COUNT=3", s, None, dt(2026, 1, 1, 0, 0), dt(2028, 1, 1, 0, 0));
        // DTSTART always counts, then January days.
        assert_eq!(r, ["2026-12-30", "2027-01-01", "2027-01-02"]);
    }

    #[test]
    fn impossible_rule_terminates() {
        let s = dt(2026, 1, 1, 9, 0);
        let r = exp("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30", s, None, dt(2026, 1, 1, 0, 0), dt(9999, 1, 1, 0, 0));
        assert_eq!(r, ["2026-01-01"]);
    }
}
