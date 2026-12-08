//! Battery history: each device's charge over the last weeks, so Control Center can show how it
//! went down and came back and when the device was last charged. The
//! shell notes a reading only when the level or charging changes, and when a device goes away.
//! It stays in a file in the state folder, on this computer only.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Pref that turns the history off; on by default.
pub const KEY: &str = "battery_history";
/// Days kept; older readings are dropped when the file is written.
pub const DAYS: i64 = 30;
pub const DAY: i64 = 86_400;
/// How often the shell notes the devices it sees, even when their level holds.
pub const HEARTBEAT: i64 = 5 * 60;
/// A device unseen for longer than this was away (the computer off or asleep, the history
/// off): its line stops where it was last seen rather than running on to its next reading.
pub const STALE: i64 = 15 * 60;

/// One reading: when (Unix seconds), the level, whether it was charging, and whether the device
/// went away right after it (no line runs on to the next reading).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "(i64, u8, u8)", into = "(i64, u8, u8)")]
pub struct Point {
    pub at: i64,
    pub level: u8,
    pub charging: bool,
    pub end: bool,
}

impl From<(i64, u8, u8)> for Point {
    fn from((at, level, flags): (i64, u8, u8)) -> Self {
        Self { at, level: level.min(100), charging: flags & 1 != 0, end: flags & 2 != 0 }
    }
}

impl From<Point> for (i64, u8, u8) {
    fn from(p: Point) -> Self {
        (p.at, p.level, p.charging as u8 | (p.end as u8) << 1)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    pub glyph: String,
    pub points: Vec<Point>,
    /// When it was last seen (Unix seconds); 0 when not known.
    #[serde(default)]
    pub seen: i64,
    /// Its level is only ever Low, Normal, High or Full: it holds and then steps.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub coarse: bool,
}

/// A device's reading as the shell sees it.
pub struct Reading<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub glyph: &'a str,
    pub level: u8,
    pub charging: bool,
    pub coarse: bool,
}

/// Device id → its readings, oldest first.
pub type Log = BTreeMap<String, Device>;

pub fn file() -> PathBuf {
    crate::theme::state_dir().join("batteries.json")
}

pub fn now() -> i64 {
    gtk::glib::real_time() / 1_000_000
}

pub fn read() -> Log {
    std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Writes the log through a temporary file, so a crash never leaves half of it.
pub fn write(log: &Log) -> std::io::Result<()> {
    let mut log = log.clone();
    prune(&mut log, now());
    crate::atomic::write(&file(), serde_json::to_string(&log).unwrap_or_default())
}

pub fn clear() {
    let _ = std::fs::remove_file(file());
}

/// Drops readings older than [`DAYS`], and devices left with none.
pub fn prune(log: &mut Log, now: i64) {
    let from = now - DAYS * DAY;
    for d in log.values_mut() {
        let old = d.points.iter().take_while(|p| p.at < from).count();
        d.points.drain(..old);
    }
    log.retain(|_, d| !d.points.is_empty());
}

/// Notes what a device reads at `at`, and that it was seen then; a reading the same as the last
/// one adds nothing, unless the device came back since. A device unseen for longer than
/// [`STALE`], or a clock gone back, stops the line before this reading. Returns whether the
/// readings changed (being seen alone isn't a change).
pub fn note(log: &mut Log, r: &Reading, at: i64) -> bool {
    let d = log.entry(r.id.to_string()).or_default();
    let mut changed = false;
    if d.name != r.name {
        d.name = r.name.to_string();
        changed = true;
    }
    if d.glyph != r.glyph {
        d.glyph = r.glyph.to_string();
        changed = true;
    }
    if d.coarse != r.coarse {
        d.coarse = r.coarse;
        changed = true;
    }
    if let Some(last) = d.points.last().copied().filter(|p| !p.end) {
        let away = d.seen > 0 && at - d.seen > STALE;
        if at < last.at || (away && d.seen <= last.at) {
            if let Some(p) = d.points.last_mut() {
                p.end = true;
            }
            changed = true;
        } else if away {
            d.points.push(Point { at: d.seen, end: true, ..last });
            changed = true;
        }
    }
    d.seen = at;
    let (level, charging) = (r.level.min(100), r.charging);
    match d.points.last() {
        Some(p) if !p.end && p.level == level && p.charging == charging => changed,
        _ => {
            d.points.push(Point { at, level, charging, end: false });
            true
        }
    }
}

/// Notes that device `id` went away at `at`: its line runs on to then and stops.
pub fn leave(log: &mut Log, id: &str, at: i64) -> bool {
    if let Some(d) = log.get_mut(id) {
        d.seen = d.seen.max(at);
    }
    let Some(last) = log.get_mut(id).and_then(|d| d.points.last_mut()) else { return false };
    if last.end {
        return false;
    }
    if last.at >= at {
        last.end = true;
    } else {
        let p = Point { at, end: true, ..*last };
        if let Some(d) = log.get_mut(id) {
            d.points.push(p);
        }
    }
    true
}

/// The readings that draw `from` onward: those after it and the one just before, which the line
/// starts from.
pub fn since(points: &[Point], from: i64) -> &[Point] {
    let first = points.iter().take_while(|p| p.at < from).count();
    &points[first.saturating_sub(1)..]
}

/// When the device was last charged: the end of the last time it was seen charging, or when it
/// came back at least five points fuller.
pub fn last_charged(points: &[Point]) -> Option<i64> {
    points.windows(2).filter(|w| w[0].charging || w[1].level >= w[0].level.saturating_add(5)).map(|w| w[1].at).max()
}

/// "5 minutes ago", "yesterday", "3 days ago".
pub fn ago(at: i64, now: i64) -> String {
    let d = (now - at).max(0);
    let n = |v: i64, one: &str, many: &str| if v == 1 { format!("1 {one} ago") } else { format!("{v} {many} ago") };
    match d {
        0..60 => "just now".into(),
        60..3600 => n(d / 60, "minute", "minutes"),
        3600..DAY => n(d / 3600, "hour", "hours"),
        _ if d < 2 * DAY => "yesterday".into(),
        _ => n(d / DAY, "day", "days"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(at: i64, level: u8) -> Point {
        Point { at, level, charging: false, end: false }
    }

    fn mouse(level: u8, charging: bool) -> Reading<'static> {
        Reading { id: "a", name: "Mouse", glyph: "mouse", level, charging, coarse: false }
    }

    fn ends(log: &Log) -> Vec<(i64, u8, bool)> {
        log["a"].points.iter().map(|p| (p.at, p.level, p.end)).collect()
    }

    #[test]
    fn a_device_unseen_for_long_stops_its_line_where_it_was_last_seen() {
        let mut log = Log::new();
        let t = 1000;
        note(&mut log, &mouse(80, false), t);
        // Seen by the heartbeat as it held, then the computer was off overnight.
        assert!(!note(&mut log, &mouse(80, false), t + HEARTBEAT));
        assert!(note(&mut log, &mouse(60, false), t + HEARTBEAT + 8 * 3600));
        assert_eq!(ends(&log), [(t, 80, false), (t + HEARTBEAT, 80, true), (t + HEARTBEAT + 8 * 3600, 60, false)]);
    }

    #[test]
    fn a_short_while_unseen_keeps_the_line() {
        let mut log = Log::new();
        note(&mut log, &mouse(80, false), 1000);
        note(&mut log, &mouse(79, false), 1000 + STALE - 1);
        assert_eq!(ends(&log), [(1000, 80, false), (1000 + STALE - 1, 79, false)]);
    }

    #[test]
    fn unseen_since_its_last_reading_marks_that_one_the_end() {
        let mut log = Log::new();
        note(&mut log, &mouse(80, false), 100);
        note(&mut log, &mouse(80, false), 100 + STALE + 1);
        assert_eq!(ends(&log), [(100, 80, true), (100 + STALE + 1, 80, false)]);
    }

    #[test]
    fn a_clock_gone_back_stops_the_line() {
        let mut log = Log::new();
        note(&mut log, &mouse(80, false), 1000);
        note(&mut log, &mouse(79, false), 400);
        assert_eq!(ends(&log), [(1000, 80, true), (400, 79, false)]);
    }

    #[test]
    fn a_history_from_before_devices_were_seen_runs_on() {
        let mut log = Log::new();
        log.insert("a".into(), Device { name: "Mouse".into(), glyph: "mouse".into(), points: vec![p(0, 80)], seen: 0, coarse: false });
        note(&mut log, &mouse(60, false), 8 * 3600);
        assert_eq!(ends(&log), [(0, 80, false), (8 * 3600, 60, false)]);
    }

    #[test]
    fn notes_only_changes_and_a_return_after_leaving() {
        let mut log = Log::new();
        assert!(note(&mut log, &mouse(80, false), 0));
        assert!(!note(&mut log, &mouse(80, false), 10));
        assert!(note(&mut log, &mouse(79, false), 20));
        assert!(note(&mut log, &mouse(79, true), 30));
        assert!(leave(&mut log, "a", 40));
        assert!(!leave(&mut log, "a", 50));
        assert!(note(&mut log, &mouse(79, true), 60));
        let pts = &log["a"].points;
        assert_eq!(pts.iter().map(|p| (p.at, p.level, p.charging, p.end)).collect::<Vec<_>>(), [(0, 80, false, false), (20, 79, false, false), (30, 79, true, false), (40, 79, true, true), (60, 79, true, false)]);
    }

    #[test]
    fn leaving_right_at_the_last_reading_marks_it() {
        let mut log = Log::new();
        note(&mut log, &mouse(50, false), 5);
        assert!(leave(&mut log, "a", 5));
        assert_eq!(log["a"].points, [Point { at: 5, level: 50, charging: false, end: true }]);
        assert!(!leave(&mut log, "unknown", 5));
    }

    #[test]
    fn readings_round_trip_as_short_tuples() {
        let mut log = Log::new();
        note(&mut log, &mouse(42, true), 7);
        leave(&mut log, "a", 9);
        let text = serde_json::to_string(&log).unwrap();
        assert!(text.contains("[7,42,1]") && text.contains("[9,42,3]"), "{text}");
        assert_eq!(serde_json::from_str::<Log>(&text).unwrap(), log);
    }

    #[test]
    fn prune_drops_old_readings_and_empty_devices() {
        let now = 100 * DAY;
        let mut log = Log::new();
        log.insert("old".into(), Device { points: vec![p(0, 50)], ..Default::default() });
        log.insert("new".into(), Device { points: vec![p(0, 50), p(now - DAY, 40)], ..Default::default() });
        prune(&mut log, now);
        assert!(!log.contains_key("old"));
        assert_eq!(log["new"].points, [p(now - DAY, 40)]);
    }

    #[test]
    fn since_keeps_the_reading_the_line_starts_from() {
        let pts = [p(0, 90), p(10, 80), p(20, 70)];
        assert_eq!(since(&pts, 15), &pts[1..]);
        assert_eq!(since(&pts, 0), &pts[..]);
        assert_eq!(since(&pts, 99), &pts[2..]);
    }

    #[test]
    fn last_charged_sees_charging_and_a_fuller_return() {
        let mut charging = p(10, 40);
        charging.charging = true;
        assert_eq!(last_charged(&[p(0, 50), charging, p(20, 90), p(30, 85)]), Some(20));
        let mut away = p(10, 30);
        away.end = true;
        assert_eq!(last_charged(&[p(0, 40), away, p(50, 100)]), Some(50));
        assert_eq!(last_charged(&[p(0, 40), p(10, 38)]), None);
    }

    #[test]
    fn words_for_times() {
        assert_eq!(ago(0, 30), "just now");
        assert_eq!(ago(0, 60), "1 minute ago");
        assert_eq!(ago(0, 3 * 3600), "3 hours ago");
        assert_eq!(ago(0, DAY + 5), "yesterday");
        assert_eq!(ago(0, 4 * DAY), "4 days ago");
    }
}
