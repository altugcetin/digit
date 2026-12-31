//! The battery history as a chart (see `chart`): a device's charge over the last day or week,
//! and when it was last charged. Control Center and the desktop's batteries widget show it
//! alike.

use crate::app::App;
use crate::chart::{self, Mark, View};
use crate::devices::Gadget;
use gtk::glib;
use kit::batterylog::{self as log, DAY, Point};

/// Whether a device's history opens on the week: this computer and the phone charge every day
/// or so, the rest last longer.
pub(crate) fn weekly(g: &Gadget) -> bool {
    !g.own && !g.path.starts_with("kdeconnect:")
}

/// The line under the chart: charging, or when the device was last charged, when known.
pub(crate) fn fact(app: &App, id: &str) -> Option<String> {
    if !app.prefs.borrow().battery_history {
        return Some("Battery history is off".into());
    }
    if crate::batteries::list(app).iter().any(|g| g.id == id && g.charging) {
        return Some("Charging".into());
    }
    let at = crate::batterylog::with(id, |d| d.and_then(|d| log::last_charged(&d.points)))?;
    Some(format!("Last charged {}", log::ago(at, log::now())))
}

/// The chart of device `id` over the last week or day: its history, and its reading now while
/// it's here.
pub(crate) fn shown(app: &App, id: &str, week: bool) -> View {
    let gadget = crate::batteries::list(app).into_iter().find(|g| g.id == id);
    let (points, name, glyph, coarse) = crate::batterylog::with(id, |d| match d {
        Some(d) => (d.points.clone(), d.name.clone(), d.glyph.clone(), d.coarse),
        None => (Vec::new(), String::new(), String::new(), false),
    });
    let (name, glyph) = match &gadget {
        Some(g) => (g.name.clone(), g.glyph.to_string()),
        None => (name, glyph),
    };
    let to = log::now();
    // The line runs on to now while the device is here and its history kept.
    let here = gadget.clone().filter(|_| app.prefs.borrow().battery_history).map(|g| Point { at: to, level: g.level, charging: g.charging, end: false });
    let mut v = view(name, glyph, &points, here, week, to, fact(app, id));
    // A level that's only Low, Normal or Full holds, then steps.
    v.steps = coarse || gadget.as_ref().is_some_and(|g| g.coarse.is_some());
    v
}

/// The card for a device called `name` with `points` in its history, and its reading `here`
/// while it is here, over the last week or day up to `to`.
fn view(name: String, glyph: String, points: &[Point], here: Option<Point>, week: bool, to: i64, note: Option<String>) -> View {
    let from = to - if week { 7 * DAY } else { DAY };
    let mark = |p: &Point| Mark { at: p.at as f64, value: p.level as f64 / 100.0, alt: p.charging, end: p.end };
    let marks = log::since(points, from).iter().chain(here.as_ref()).map(mark).collect();
    View {
        glyph,
        name,
        from: from as f64,
        to: to as f64,
        marks,
        scale: ["100%".into(), "50%".into(), "0%".into()],
        ticks: if week { days(from, to) } else { chart::clock_ticks(from, to, 6 * 3600, kit::clock::format()) },
        note,
        steps: false,
    }
}

/// The middle of each day of the week from `from` to `to`, named.
fn days(from: i64, to: i64) -> Vec<(f64, String)> {
    let Ok(start) = glib::DateTime::from_unix_local(from) else { return Vec::new() };
    let (y, m, d) = start.ymd();
    let Ok(midnight) = glib::DateTime::from_local(y, m, d, 0, 0, 0.0) else { return Vec::new() };
    let mut out = Vec::new();
    for k in 0..9 {
        let Ok(day) = midnight.add_days(k) else { continue };
        let (a, b) = (day.to_unix().max(from), day.add_days(1).map(|n| n.to_unix()).unwrap_or(i64::MAX).min(to));
        if b - a >= DAY / 2 && let Ok(name) = day.format("%a") {
            out.push(((a + b) as f64 / 2.0, name.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_week_is_marked_by_its_days() {
        let to = 1_796_569_856;
        let week = days(to - 7 * DAY, to);
        assert!((6..=7).contains(&week.len()), "{week:?}");
        assert!(week.iter().all(|(at, _)| *at > (to - 7 * DAY) as f64 && *at < to as f64));
    }

    #[test]
    fn a_device_here_runs_its_line_on_to_now() {
        let p = |at, level| Point { at, level, charging: false, end: false };
        let v = view("Mouse".into(), "mouse".into(), &[p(0, 90), p(DAY / 2, 80)], Some(p(DAY, 70)), false, DAY, None);
        assert_eq!(v.marks.iter().map(|m| (m.at, m.value)).collect::<Vec<_>>(), [(0.0, 0.9), (43_200.0, 0.8), (86_400.0, 0.7)]);
    }
}
