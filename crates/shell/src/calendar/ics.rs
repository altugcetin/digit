//! Reads iCalendar files: events with their time zones, and the days repeating ones fall on.

use super::Event;
use gtk::glib;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

const DAY: i64 = 86_400;
/// The most days one event is taken to last.
const LONGEST: i64 = 3_660;

/// A moment as a wall clock shows it: days since 1970 and seconds into the day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Wall {
    day: i64,
    secs: i64,
}

fn day_of(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let year = y - era * 400;
    let day = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + year * 365 + year / 4 - year / 100 + day - 719_468
}

fn date_of(day: i64) -> (i64, i64, i64) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}

fn days_in(y: i64, m: i64) -> i64 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    day_of(ny, nm, 1) - day_of(y, m, 1)
}

/// Monday is 0.
fn weekday(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

impl Wall {
    fn unix(self, zone: &glib::TimeZone) -> Option<i64> {
        let (y, m, d) = date_of(self.day);
        if !(1..=9999).contains(&y) { return None; }
        let (h, mi, s) = (self.secs / 3600, self.secs / 60 % 60, self.secs % 60);
        glib::DateTime::new(zone, y as i32, m as i32, d as i32, h as i32, mi as i32, s as f64).ok().map(|d| d.to_unix())
    }

    fn at(unix: i64, zone: &glib::TimeZone) -> Option<Self> {
        let t = glib::DateTime::from_unix_utc(unix).ok()?.to_timezone(zone).ok()?;
        Some(Self { day: day_of(t.year().into(), t.month().into(), t.day_of_month().into()), secs: i64::from(t.hour() * 3600 + t.minute() * 60 + t.second()) })
    }
}

/// A date or a time as it's written, with the zone it's in.
#[derive(Clone)]
struct Stamp {
    wall: Wall,
    all_day: bool,
    utc: bool,
    zone: glib::TimeZone,
}

impl Stamp {
    fn unix(&self) -> Option<i64> { self.wall.unix(&self.zone) }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Every { Day, Week, Month, Year }

#[derive(Clone)]
struct Rule {
    every: Every,
    interval: i64,
    count: Option<u32>,
    until: Option<Wall>,
    /// Weekdays, each with which one of the month or year it is (0 is all of them).
    days: Vec<(i64, i64)>,
    month_days: Vec<i64>,
    months: Vec<i64>,
    positions: Vec<i64>,
    week_start: i64,
}

fn weekday_named(name: &str) -> Option<i64> {
    ["MO", "TU", "WE", "TH", "FR", "SA", "SU"].iter().position(|d| *d == name).map(|i| i as i64)
}

impl Rule {
    /// None for what isn't understood: the event then shows once rather than on wrong days.
    fn read(text: &str, start: &Stamp) -> Option<Self> {
        let text = text.to_ascii_uppercase();
        let parts: HashMap<&str, &str> = text.split(';').filter_map(|p| p.trim().split_once('=')).collect();
        if ["BYWEEKNO", "BYYEARDAY", "BYHOUR", "BYMINUTE", "BYSECOND"].iter().any(|k| parts.contains_key(k)) { return None; }
        let numbers = |key: &str, most: i64| -> Option<Vec<i64>> {
            let Some(list) = parts.get(key) else { return Some(Vec::new()) };
            list.split(',').map(|n| n.trim().parse().ok().filter(|n: &i64| *n != 0 && n.abs() <= most)).collect()
        };
        let days = match parts.get("BYDAY") {
            None => Vec::new(),
            Some(list) => list.split(',').map(|d| {
                let d = d.trim();
                let (nth, name) = d.split_at_checked(d.len().checked_sub(2)?)?;
                Some((weekday_named(name)?, if nth.is_empty() { 0 } else { nth.parse().ok()? }))
            }).collect::<Option<_>>()?,
        };
        Some(Self {
            every: match *parts.get("FREQ")? { "DAILY" => Every::Day, "WEEKLY" => Every::Week, "MONTHLY" => Every::Month, "YEARLY" => Every::Year, _ => return None },
            interval: match parts.get("INTERVAL") { Some(n) => n.parse().ok().filter(|n| (1..=10_000).contains(n))?, None => 1 },
            count: match parts.get("COUNT") { Some(n) => Some(n.parse().ok()?), None => None },
            until: match parts.get("UNTIL") {
                Some(v) => {
                    let until = stamp(v, &start.zone)?;
                    // A date takes in all of that day.
                    Some(if until.all_day { Wall { secs: DAY, ..until.wall } } else if until.utc { Wall::at(until.unix()?, &start.zone)? } else { until.wall })
                }
                None => None,
            },
            days,
            month_days: numbers("BYMONTHDAY", 31)?,
            months: numbers("BYMONTH", 12)?,
            positions: numbers("BYSETPOS", 366)?,
            week_start: parts.get("WKST").and_then(|d| weekday_named(d)).unwrap_or(0),
        })
    }

    fn fits_month(&self, m: i64) -> bool { self.months.is_empty() || self.months.contains(&m) }

    fn fits_month_day(&self, y: i64, m: i64, d: i64) -> bool {
        self.month_days.is_empty() || self.month_days.iter().any(|n| *n == d || (*n < 0 && days_in(y, m) + 1 + n == d))
    }

    /// The days of `first..end` that are among the weekdays, counting each from either end.
    fn weekdays(&self, first: i64, end: i64) -> impl Iterator<Item = i64> {
        (first..end).filter(move |day| {
            let (from_start, from_end) = ((day - first) / 7 + 1, (end - 1 - day) / 7 + 1);
            self.days.iter().any(|(w, nth)| *w == weekday(*day) && (*nth == 0 || *nth == from_start || *nth == -from_end))
        })
    }

    fn in_month(&self, y: i64, m: i64, start: i64) -> Vec<i64> {
        let (first, length) = (day_of(y, m, 1), days_in(y, m));
        if self.days.is_empty() {
            let own = date_of(start).2;
            return (1..=length).filter(|d| if self.month_days.is_empty() { *d == own } else { self.fits_month_day(y, m, *d) }).map(|d| first + d - 1).collect();
        }
        self.weekdays(first, first + length).filter(|day| self.fits_month_day(y, m, day - first + 1)).collect()
    }

    /// The first day of the `n`th period from `start`, and the days in it the event falls on.
    fn period(&self, start: i64, n: i64) -> (i64, Vec<i64>) {
        let (y, m, _) = date_of(start);
        let step = n * self.interval;
        let (first, mut days) = match self.every {
            Every::Day => {
                let day = start + step;
                let (y, m, d) = date_of(day);
                let fits = self.fits_month(m) && self.fits_month_day(y, m, d) && (self.days.is_empty() || self.days.iter().any(|(w, _)| *w == weekday(day)));
                (day, if fits { vec![day] } else { Vec::new() })
            }
            Every::Week => {
                let first = start - (weekday(start) - self.week_start).rem_euclid(7) + step * 7;
                let fits = |day: &i64| if self.days.is_empty() { weekday(*day) == weekday(start) } else { self.days.iter().any(|(w, _)| *w == weekday(*day)) };
                (first, (first..first + 7).filter(fits).filter(|d| self.fits_month(date_of(*d).1)).collect())
            }
            Every::Month => {
                let months = y * 12 + m - 1 + step;
                let (y, m) = (months.div_euclid(12), months.rem_euclid(12) + 1);
                (day_of(y, m, 1), if self.fits_month(m) { self.in_month(y, m, start) } else { Vec::new() })
            }
            Every::Year => {
                let y = y + step;
                let days = if self.months.is_empty() && !self.days.is_empty() && self.month_days.is_empty() {
                    self.weekdays(day_of(y, 1, 1), day_of(y + 1, 1, 1)).collect()
                } else {
                    let own = self.months.is_empty() && self.month_days.is_empty();
                    (1..=12).filter(|n| if own { *n == m } else { self.fits_month(*n) }).flat_map(|m| self.in_month(y, m, start)).collect()
                };
                (day_of(y, 1, 1), days)
            }
        };
        if !self.positions.is_empty() {
            let all = days.len() as i64;
            days = days.into_iter().enumerate().filter(|(i, _)| self.positions.iter().any(|p| *p == *i as i64 + 1 || *p == *i as i64 - all)).map(|(_, d)| d).collect();
        }
        (first, days)
    }

    /// The days the event falls on in `span`, the one it starts on first.
    fn days(&self, start: Wall, span: Range<i64>) -> Vec<i64> {
        let mut out = Vec::new();
        let mut left = self.count.unwrap_or(u32::MAX);
        let mut take = |day: i64| {
            if left == 0 || day >= span.end || self.until.is_some_and(|u| Wall { day, ..start } > u) { return false; }
            left -= 1;
            if day >= span.start { out.push(day); }
            true
        };
        if !take(start.day) { return out; }
        // Only a count has to be counted from the start.
        let mut n = 0;
        if self.count.is_none() {
            let (y, m, _) = date_of(start.day);
            let (sy, sm, _) = date_of(span.start.max(start.day));
            let past = match self.every {
                Every::Day => span.start - start.day,
                Every::Week => (span.start - start.day) / 7,
                Every::Month => (sy - y) * 12 + sm - m,
                Every::Year => sy - y,
            };
            n = (past / self.interval - 1).max(0);
        }
        loop {
            let (first, days) = self.period(start.day, n);
            if first >= span.end || self.until.is_some_and(|u| first > u.day) { return out; }
            for day in days.into_iter().filter(|d| *d > start.day) {
                if !take(day) { return out; }
            }
            n += 1;
        }
    }
}

/// An event with every day it's on.
pub struct Series {
    title: String,
    start: Stamp,
    /// Seconds, or days for an all-day event.
    length: i64,
    rule: Option<Rule>,
    /// Further times it's on, on top of the rule's.
    extra: Vec<Stamp>,
    /// Times it isn't on: taken out, or moved and told of on their own.
    skipped: HashSet<i64>,
    skipped_days: HashSet<i64>,
}

impl Series {
    fn between(&self, span: &Range<i64>, out: &mut Vec<Event>) {
        let long = if self.start.all_day { self.length } else { self.length / DAY };
        // A day more on both sides, for the time zone.
        let days = span.start.div_euclid(DAY) - long - 2..span.end.div_euclid(DAY) + 2;
        let start = self.start.wall;
        let mut walls: Vec<(Wall, &glib::TimeZone)> = match &self.rule {
            Some(rule) => rule.days(start, days).into_iter().map(|day| (Wall { day, ..start }, &self.start.zone)).collect(),
            None => vec![(start, &self.start.zone)],
        };
        walls.extend(self.extra.iter().map(|s| (s.wall, &s.zone)));
        let mut seen = HashSet::new();
        for (wall, zone) in walls {
            let Some(at) = wall.unix(zone) else { continue };
            if self.skipped.contains(&at) || self.skipped_days.contains(&wall.day) || !seen.insert(at) { continue; }
            // Days aren't all 24 hours long.
            let end = if self.start.all_day { Wall { day: wall.day + self.length, secs: 0 }.unix(zone).unwrap_or(at + DAY) } else { at + self.length };
            if at < span.end && end > span.start { out.push(Event { start: at, end, all_day: self.start.all_day, title: self.title.clone() }); }
        }
    }
}

/// What's on in `span`, in seconds since 1970.
pub fn between<'a>(all: impl IntoIterator<Item = &'a Series>, span: &Range<i64>) -> Vec<Event> {
    let mut out = Vec::new();
    for series in all { series.between(span, &mut out); }
    out
}

struct Prop {
    name: String,
    params: String,
    value: String,
}

impl Prop {
    fn read(line: &str) -> Option<Self> {
        let mut quoted = false;
        let colon = line.char_indices().find(|(_, c)| { if *c == '"' { quoted = !quoted; } *c == ':' && !quoted })?.0;
        let (name, params) = line[..colon].split_once(';').unwrap_or((&line[..colon], ""));
        Some(Self { name: name.to_ascii_uppercase(), params: params.to_string(), value: line[colon + 1..].to_string() })
    }

    fn param(&self, key: &str) -> Option<&str> {
        self.params.split(';').filter_map(|p| p.split_once('=')).find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.trim_matches('"'))
    }
}

struct Part {
    name: String,
    props: Vec<Prop>,
    parts: Vec<Part>,
}

impl Part {
    fn prop(&self, name: &str) -> Option<&Prop> { self.props.iter().find(|p| p.name == name) }
    fn value(&self, name: &str) -> Option<&str> { self.prop(name).map(|p| p.value.trim()) }
}

/// The file's time zones and events; what's inside an event, such as its alarms, stays there.
fn outline(text: &str) -> Vec<Part> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        let raw = raw.trim_end_matches('\r');
        match (raw.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => lines.push(raw.to_string()),
        }
    }
    let (mut open, mut done): (Vec<Part>, Vec<Part>) = (Vec::new(), Vec::new());
    for prop in lines.iter().filter_map(|l| Prop::read(l)) {
        let named = prop.value.trim().to_ascii_uppercase();
        match prop.name.as_str() {
            "BEGIN" if named == "VCALENDAR" => open.clear(),
            "BEGIN" => open.push(Part { name: named, props: Vec::new(), parts: Vec::new() }),
            "END" => if let Some(part) = open.pop_if(|p| p.name == named) {
                match open.last_mut() { Some(outer) => outer.parts.push(part), None => done.push(part) }
            },
            _ => if let Some(part) = open.last_mut() { part.props.push(prop); },
        }
    }
    done
}

fn stamp(value: &str, zone: &glib::TimeZone) -> Option<Stamp> {
    let value = value.trim();
    let digits: String = value.chars().filter(char::is_ascii_digit).collect();
    let num = |a: usize, b: usize| digits.get(a..b)?.parse::<i64>().ok();
    let (y, m, d) = (num(0, 4)?, num(4, 6)?, num(6, 8)?);
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=days_in(y, m)).contains(&d) { return None; }
    let day = day_of(y, m, d);
    if digits.len() < 14 { return Some(Stamp { wall: Wall { day, secs: 0 }, all_day: true, utc: false, zone: glib::TimeZone::local() }); }
    let (h, mi, s) = (num(8, 10)?, num(10, 12)?, num(12, 14)?.min(59));
    if h > 23 || mi > 59 { return None; }
    let utc = value.ends_with(['Z', 'z']);
    Some(Stamp { wall: Wall { day, secs: h * 3600 + mi * 60 + s }, all_day: false, utc, zone: if utc { glib::TimeZone::utc() } else { zone.clone() } })
}

/// "P1DT2H30M" in seconds.
fn duration(text: &str) -> Option<i64> {
    let text = text.trim().trim_start_matches('+').strip_prefix('P')?;
    let (mut total, mut number) = (0i64, String::new());
    for c in text.chars() {
        let unit = match c {
            '0'..='9' => { number.push(c); continue }
            'T' => continue,
            'W' => 7 * DAY,
            'D' => DAY,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        total = total.checked_add(std::mem::take(&mut number).parse::<i64>().ok()?.checked_mul(unit)?)?;
    }
    Some(total)
}

/// "+0530" in seconds.
fn offset(text: &str) -> Option<i64> {
    let (sign, digits) = match text.trim().split_at_checked(1)? { ("-", d) => (-1, d), ("+", d) => (1, d), _ => return None };
    let num = |a: usize| digits.get(a..a + 2).and_then(|n| n.parse::<i64>().ok());
    Some(sign * (num(0)? * 3600 + num(2)? * 60 + num(4).unwrap_or(0)))
}

fn zone_named(name: &str) -> Option<glib::TimeZone> {
    // An unknown one comes back as UTC, and goes by that name.
    Some(glib::TimeZone::new(Some(name))).filter(|z| z.identifier() == name)
}

/// The zone the system knows by this name. A file can say anything, so only what looks like
/// one is looked up: GLib would open a path.
fn known_zone(name: &str) -> Option<glib::TimeZone> {
    let plain = |n: &&str| !n.is_empty() && !n.starts_with('/') && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '/'));
    // Some put their own name before it: "/freeassociation.sourceforge.net/Europe/Istanbul".
    let tail = name.match_indices('/').rev().nth(1).map(|(i, _)| &name[i + 1..]);
    [Some(name), tail].into_iter().flatten().filter(plain).find_map(zone_named)
}

/// A zone the file describes itself, as Outlook does with names of its own.
fn described_zone(part: &Part) -> Option<glib::TimeZone> {
    let latest = |kind: &str| part.parts.iter().filter(|p| p.name == kind).max_by_key(|p| p.value("DTSTART").unwrap_or("").to_string());
    let posix = |secs: i64| format!("{}{:02}:{:02}:{:02}", if secs > 0 { '-' } else { '+' }, secs.abs() / 3600, secs.abs() / 60 % 60, secs.abs() % 60);
    let standard = latest("STANDARD").or_else(|| latest("DAYLIGHT"))?;
    let mut text = format!("STD{}", posix(offset(standard.value("TZOFFSETTO")?)?));
    // "the last Sunday of March at 2", as POSIX writes it.
    let turn = |p: &Part| {
        let start = stamp(p.value("DTSTART")?, &glib::TimeZone::utc())?;
        let rule = Rule::read(p.value("RRULE")?, &start)?;
        let over = rule.until.is_some_and(|u| u.unix(&glib::TimeZone::utc()).is_some_and(|u| u < glib::real_time() / 1_000_000));
        let (&[month], &[(day, nth)]) = (rule.months.as_slice(), rule.days.as_slice()) else { return None };
        if over || rule.every != Every::Year || !(nth == -1 || (1..=4).contains(&nth)) { return None; }
        let at = start.wall.secs;
        Some(format!(",M{month}.{}.{}/{:02}:{:02}:{:02}", if nth < 0 { 5 } else { nth }, (day + 1) % 7, at / 3600, at / 60 % 60, at % 60))
    };
    if let Some(daylight) = latest("DAYLIGHT")
        && let (Some(on), Some(off), Some(to)) = (turn(daylight), turn(standard), daylight.value("TZOFFSETTO").and_then(offset)) {
        text += &format!("DST{}{on}{off}", posix(to));
    }
    zone_named(&text)
}

/// None if `text` isn't a calendar at all, such as a login page sent in its place.
pub fn parse(text: &str) -> Option<Vec<Series>> {
    if !text.get(..text.floor_char_boundary(4096))?.to_ascii_uppercase().contains("BEGIN:VCALENDAR") { return None; }
    let parts = outline(text);
    let local = glib::TimeZone::local();
    let described: HashMap<&str, &Part> = parts.iter().filter(|p| p.name == "VTIMEZONE").filter_map(|p| Some((p.value("TZID")?, p))).collect();
    let mut zones: HashMap<String, glib::TimeZone> = HashMap::new();
    let mut read = |prop: &Prop, value: &str| {
        let zone = match prop.param("TZID") {
            Some(id) => zones.entry(id.to_string()).or_insert_with(|| known_zone(id).or_else(|| described.get(id).and_then(|p| described_zone(p))).unwrap_or_else(|| local.clone())),
            None => &local,
        };
        stamp(value, zone)
    };
    let mut all: Vec<(String, Series)> = Vec::new();
    // Single times of a repeating event that were changed or called off, by its id.
    let mut moved: HashMap<String, Vec<Stamp>> = HashMap::new();
    for part in parts.iter().filter(|p| p.name == "VEVENT") {
        let id = part.value("UID").unwrap_or("").to_string();
        let once = part.prop("RECURRENCE-ID").and_then(|p| read(p, &p.value));
        let again = part.prop("RECURRENCE-ID").is_some();
        if let Some(at) = once { moved.entry(id.clone()).or_default().push(at); }
        if part.value("STATUS").is_some_and(|s| s.eq_ignore_ascii_case("CANCELLED")) { continue; }
        let Some(start) = part.prop("DTSTART").and_then(|p| read(p, &p.value)) else { continue };
        let end = part.prop("DTEND").and_then(|p| read(p, &p.value));
        let lasts = part.value("DURATION").and_then(duration);
        let length = if start.all_day {
            end.map(|e| e.wall.day - start.wall.day).or(lasts.map(|s| s / DAY)).unwrap_or(1).clamp(1, LONGEST)
        } else {
            end.and_then(|e| Some(e.unix()? - start.unix()?)).or(lasts).unwrap_or(3600).clamp(1, LONGEST * DAY)
        };
        let mut list = |name: &str| -> Vec<Stamp> {
            part.props.iter().filter(|p| p.name == name).flat_map(|p| p.value.split(',').map(move |v| (p, v))).filter_map(|(p, v)| read(p, v.split('/').next()?)).collect()
        };
        let (extra, out) = if again { Default::default() } else { (list("RDATE"), list("EXDATE")) };
        let title = part.value("SUMMARY").unwrap_or("").replace("\\,", ",").replace("\\;", ";").replace("\\n", " ").replace("\\N", " ");
        let rule = part.value("RRULE").filter(|_| !again).and_then(|r| Rule::read(r, &start));
        let mut series = Series { title, start, length, rule, extra, skipped: HashSet::new(), skipped_days: HashSet::new() };
        series.skip(&out);
        all.push((if again { String::new() } else { id }, series));
    }
    for (id, series) in &mut all {
        if let Some(times) = moved.get(id.as_str()).filter(|_| !id.is_empty()) { series.skip(times); }
    }
    Some(all.into_iter().map(|(_, s)| s).collect())
}

impl Series {
    fn skip(&mut self, times: &[Stamp]) {
        for t in times {
            if t.all_day { self.skipped_days.insert(t.wall.day); } else if let Some(at) = t.unix() { self.skipped.insert(at); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calendar(body: &str) -> Vec<Series> {
        parse(&format!("BEGIN:VCALENDAR\r\n{}\r\nEND:VCALENDAR\r\n", body.trim().replace('\n', "\r\n"))).unwrap()
    }

    fn event(body: &str) -> Vec<Series> { calendar(&format!("BEGIN:VEVENT\n{body}\nEND:VEVENT")) }

    /// The UTC times something is on between two dates.
    fn on(all: &[Series], from: (i64, i64, i64), to: (i64, i64, i64)) -> Vec<String> {
        let day = |(y, m, d)| day_of(y, m, d) * DAY;
        let mut events = between(all, &(day(from)..day(to)));
        events.sort_by_key(|e| e.start);
        events.iter().map(|e| glib::DateTime::from_unix_utc(e.start).unwrap().format("%m-%d %H:%M").unwrap().to_string()).collect()
    }

    /// The days a rule gives, up to the end of `year`.
    fn days(start: &str, rule: &str, year: i64) -> Vec<String> {
        let start = stamp(start, &glib::TimeZone::utc()).unwrap();
        let rule = Rule::read(rule, &start).unwrap();
        rule.days(start.wall, start.wall.day..day_of(year + 1, 1, 1)).iter().map(|d| { let (y, m, d) = date_of(*d); format!("{y}-{m}-{d}") }).collect()
    }

    #[test]
    fn days_and_dates_agree() {
        assert_eq!((day_of(1970, 1, 1), day_of(2026, 12, 31)), (0, 20_818));
        for day in (-800_000..800_000).step_by(97) { let (y, m, d) = date_of(day); assert_eq!(day_of(y, m, d), day); }
        assert_eq!((weekday(day_of(2026, 12, 31)), days_in(2028, 2), days_in(2100, 2)), (3, 29, 28));
    }

    // The examples of RFC 5545, shortened.
    #[test]
    fn rules_give_the_days_the_standard_says() {
        let all = |start: &str, rule: &str, year: i64| days(start, rule, year).join(" ");
        assert_eq!(all("19970902T090000Z", "FREQ=DAILY;INTERVAL=10;COUNT=5", 1999), "1997-9-2 1997-9-12 1997-9-22 1997-10-2 1997-10-12");
        assert_eq!(all("19970902T090000Z", "FREQ=WEEKLY;INTERVAL=2;WKST=SU;COUNT=5;BYDAY=TU,TH", 1999), "1997-9-2 1997-9-4 1997-9-16 1997-9-18 1997-9-30");
        assert_eq!(all("19970805T090000Z", "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=MO", 1999), "1997-8-5 1997-8-10 1997-8-19 1997-8-24");
        assert_eq!(all("19970805T090000Z", "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU", 1999), "1997-8-5 1997-8-17 1997-8-19 1997-8-31");
        assert_eq!(all("19970905T090000Z", "FREQ=MONTHLY;COUNT=4;BYDAY=1FR", 1999), "1997-9-5 1997-10-3 1997-11-7 1997-12-5");
        assert_eq!(all("19970922T090000Z", "FREQ=MONTHLY;COUNT=3;BYDAY=-2MO", 1999), "1997-9-22 1997-10-20 1997-11-17");
        assert_eq!(all("19970928T090000Z", "FREQ=MONTHLY;BYMONTHDAY=-3;COUNT=3", 1999), "1997-9-28 1997-10-29 1997-11-28");
        assert_eq!(all("19970902T090000Z", "FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13;COUNT=4", 2001), "1997-9-2 1998-2-13 1998-3-13 1998-11-13");
        assert_eq!(all("19970904T090000Z", "FREQ=MONTHLY;COUNT=3;BYDAY=TU,WE,TH;BYSETPOS=3", 1999), "1997-9-4 1997-10-7 1997-11-6");
        assert_eq!(all("19970929T090000Z", "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-2;COUNT=3", 1999), "1997-9-29 1997-10-30 1997-11-27");
        assert_eq!(all("19970610T090000Z", "FREQ=YEARLY;COUNT=4;BYMONTH=6,7", 1999), "1997-6-10 1997-7-10 1998-6-10 1998-7-10");
        assert_eq!(all("19970519T090000Z", "FREQ=YEARLY;BYDAY=20MO;COUNT=3", 2001), "1997-5-19 1998-5-18 1999-5-17");
        assert_eq!(all("19961105T090000Z", "FREQ=YEARLY;INTERVAL=4;BYMONTH=11;BYDAY=TU;BYMONTHDAY=2,3,4,5,6,7,8;COUNT=3", 2010), "1996-11-5 2000-11-7 2004-11-2");
        assert_eq!(all("20240229", "FREQ=YEARLY", 2032), "2024-2-29 2028-2-29 2032-2-29");
        assert_eq!(all("20260131", "FREQ=MONTHLY", 2026), "2026-1-31 2026-3-31 2026-5-31 2026-7-31 2026-8-31 2026-10-31 2026-12-31");
        assert_eq!(all("20261228", "FREQ=DAILY;UNTIL=20261230", 2027), "2026-12-28 2026-12-29 2026-12-30");
        assert_eq!(all("20261228T090000Z", "FREQ=DAILY;UNTIL=20261230T085959Z", 2027), "2026-12-28 2026-12-29");
        assert_eq!(all("20260101", "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30", 2090), "2026-1-1", "a day that never comes ends");
    }

    #[test]
    fn a_rule_that_began_long_ago_gives_the_same_days_as_counting_from_its_start() {
        let start = stamp("19990104T090000Z", &glib::TimeZone::utc()).unwrap();
        for text in ["FREQ=DAILY;INTERVAL=3", "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,SU;WKST=SU", "FREQ=MONTHLY;INTERVAL=5;BYDAY=-1FR", "FREQ=YEARLY;INTERVAL=3;BYMONTH=2,12", "FREQ=WEEKLY;INTERVAL=7"] {
            let rule = Rule::read(text, &start).unwrap();
            let every = rule.days(start.wall, start.wall.day..day_of(2030, 1, 1));
            for from in (day_of(2026, 1, 1)..day_of(2027, 6, 1)).step_by(13) {
                let near: Vec<i64> = every.iter().copied().filter(|d| (from..from + 40).contains(d)).collect();
                assert_eq!(rule.days(start.wall, from..from + 40), near, "{text}");
            }
        }
    }

    #[test]
    fn what_a_rule_says_that_isnt_understood_shows_the_event_once() {
        for rule in ["FREQ=YEARLY;BYWEEKNO=20", "FREQ=HOURLY", "FREQ=DAILY;INTERVAL=0", "FREQ=WEEKLY;BYDAY=XX", "FREQ=WEEKLY;BYDAY=ü", "nonsense"] {
            let all = event(&format!("DTSTART:20260105T090000Z\nRRULE:{rule}"));
            assert_eq!(on(&all, (2026, 1, 1), (2027, 1, 1)), ["01-05 09:00"], "{rule}");
        }
    }

    #[test]
    fn times_are_read_in_the_zone_they_were_written_in() {
        let all = event("DTSTART;TZID=America/New_York:20260302T090000\nDTEND;TZID=America/New_York:20260302T100000\nRRULE:FREQ=WEEKLY;UNTIL=20260316T130000Z");
        // 9 in the morning there, through the change to summer time.
        assert_eq!(on(&all, (2026, 3, 1), (2026, 4, 1)), ["03-02 14:00", "03-09 13:00", "03-16 13:00"]);
        assert_eq!(on(&event("DTSTART;TZID=\"/freeassociation.sourceforge.net/Asia/Tokyo\":20260302T090000"), (2026, 3, 1), (2026, 4, 1)), ["03-02 00:00"]);
        assert!(known_zone("/etc/localtime").is_none() && known_zone("../../../etc/localtime").is_none() && known_zone("").is_none());
    }

    #[test]
    fn a_zone_the_file_describes_is_followed() {
        let zone = "BEGIN:VTIMEZONE\nTZID:W. Europe Standard Time\nBEGIN:STANDARD\nDTSTART:16010101T030000\nTZOFFSETFROM:+0200\nTZOFFSETTO:+0100\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=10\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETFROM:+0100\nTZOFFSETTO:+0200\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=3\nEND:DAYLIGHT\nEND:VTIMEZONE\nBEGIN:VTIMEZONE\nTZID:Odd Time\nBEGIN:STANDARD\nDTSTART:16010101T000000\nTZOFFSETFROM:-0330\nTZOFFSETTO:-0330\nEND:STANDARD\nEND:VTIMEZONE\n";
        let all = calendar(&format!("{zone}BEGIN:VEVENT\nDTSTART;TZID=W. Europe Standard Time:20260327T090000\nRRULE:FREQ=DAILY;COUNT=4\nEND:VEVENT\nBEGIN:VEVENT\nDTSTART;TZID=Odd Time:20260710T090000\nEND:VEVENT"));
        assert_eq!(on(&all, (2026, 3, 1), (2026, 8, 1)), ["03-27 08:00", "03-28 08:00", "03-29 07:00", "03-30 07:00", "07-10 12:30"]);
    }

    #[test]
    fn single_times_are_taken_out_moved_added_and_called_off() {
        let all = calendar("BEGIN:VEVENT\nUID:a\nDTSTART;TZID=Europe/Istanbul:20260105T090000\nRRULE:FREQ=WEEKLY\nEXDATE;TZID=Europe/Istanbul:20260112T090000,20260119T090000\nRDATE:20260107T100000Z\nSUMMARY:Class\nEND:VEVENT\nBEGIN:VEVENT\nUID:a\nRECURRENCE-ID:20260126T060000Z\nDTSTART:20260127T080000Z\nSUMMARY:Class\nEND:VEVENT\nBEGIN:VEVENT\nUID:a\nRECURRENCE-ID;TZID=Europe/Istanbul:20260202T090000\nDTSTART:20260202T060000Z\nSTATUS:CANCELLED\nEND:VEVENT\nBEGIN:VEVENT\nUID:b\nDTSTART:20260106T060000Z\nSTATUS:CANCELLED\nEND:VEVENT");
        assert_eq!(on(&all, (2026, 1, 1), (2026, 2, 10)), ["01-05 06:00", "01-07 10:00", "01-27 08:00", "02-09 06:00"]);
    }

    #[test]
    fn an_event_is_as_long_as_it_says() {
        let length = |body: &str| { let e = between(&event(body), &(0..day_of(2030, 1, 1) * DAY)).remove(0); (e.end - e.start, e.all_day) };
        assert_eq!(length("DTSTART:20261027T090000Z\nDURATION:PT1H30M"), (5400, false));
        assert_eq!(length("DTSTART:20261027T090000Z\nDTEND:20261027T110000Z\nBEGIN:VALARM\nDURATION:PT5M\nSUMMARY:Wrong\nEND:VALARM"), (7200, false));
        assert_eq!(length("DTSTART:20261027T090000Z"), (3600, false));
        assert!(length("DTSTART;VALUE=DATE:20261027\nDTEND;VALUE=DATE:20261030").1);
        let trip = event("DTSTART;VALUE=DATE:20261027\nDTEND;VALUE=DATE:20261030\nSUMMARY:Trip");
        let local = |d: i64| Wall { day: day_of(2026, 10, d), secs: 0 }.unix(&glib::TimeZone::local()).unwrap();
        assert_eq!([26, 27, 29, 30].map(|d| between(&trip, &(local(d)..local(d) + 3600)).len()), [0, 1, 1, 0]);
    }

    #[test]
    fn reads_titles_over_folded_lines() {
        let all = event("DTSTART:20261027T090000Z\nSUMMARY;LANGUAGE=\"a:b\":Stand\n up\\, daily");
        assert_eq!(all[0].title, "Standup, daily");
    }

    #[test]
    fn only_a_calendar_is_read_as_one() {
        assert!(parse("<html>Sign in to the network</html>").is_none() && parse("").is_none());
        assert!(parse("BEGIN:VCALENDAR\nEND:VCALENDAR").is_some_and(|c| c.is_empty()));
        assert!(event("DTSTART:20261399T990000Z").is_empty() && event("SUMMARY:No time").is_empty());
    }
}
