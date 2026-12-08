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

/// Notes what device `id` reads at `at`; a reading the same as the last one adds nothing, unless
/// the device came back since. Returns whether the log changed.
pub fn note(log: &mut Log, id: &str, name: &str, glyph: &str, at: i64, level: u8, charging: bool) -> bool {
    let d = log.entry(id.to_string()).or_default();
    let mut changed = false;
    if d.name != name {
        d.name = name.to_string();
        changed = true;
    }
    if d.glyph != glyph {
        d.glyph = glyph.to_string();
        changed = true;
    }
    let level = level.min(100);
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

    #[test]
    fn notes_only_changes_and_a_return_after_leaving() {
        let mut log = Log::new();
        assert!(note(&mut log, "a", "Mouse", "mouse", 0, 80, false));
        assert!(!note(&mut log, "a", "Mouse", "mouse", 10, 80, false));
        assert!(note(&mut log, "a", "Mouse", "mouse", 20, 79, false));
        assert!(note(&mut log, "a", "Mouse", "mouse", 30, 79, true));
        assert!(leave(&mut log, "a", 40));
        assert!(!leave(&mut log, "a", 50));
        assert!(note(&mut log, "a", "Mouse", "mouse", 60, 79, true));
        let pts = &log["a"].points;
        assert_eq!(pts.iter().map(|p| (p.at, p.level, p.charging, p.end)).collect::<Vec<_>>(), [(0, 80, false, false), (20, 79, false, false), (30, 79, true, false), (40, 79, true, true), (60, 79, true, false)]);
    }

    #[test]
    fn leaving_right_at_the_last_reading_marks_it() {
        let mut log = Log::new();
        note(&mut log, "a", "Mouse", "mouse", 5, 50, false);
        assert!(leave(&mut log, "a", 5));
        assert_eq!(log["a"].points, [Point { at: 5, level: 50, charging: false, end: true }]);
        assert!(!leave(&mut log, "unknown", 5));
    }

    #[test]
    fn readings_round_trip_as_short_tuples() {
        let mut log = Log::new();
        note(&mut log, "a", "Mouse", "mouse", 7, 42, true);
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
