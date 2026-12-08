//! Control Center's battery history, under the battery rings: the chosen device's charge over
//! the last day or week, and when it was last charged. Clicking a ring opens it, clicking that
//! ring again closes it, and another ring shows that device instead.

use super::{Control, Hit, State};
use crate::chart::{self, Colors, Look, Mark, View};
use gtk::{glib, prelude::*};
use kit::batterylog::{self as log, DAY, Point};
use kit::motion::{Curve, Tween};

const OPEN: Curve = Curve::new(0.16, 1.0, 0.3, 1.0);
const SHUT: Curve = Curve::new(0.4, 0.0, 0.9, 0.6);

pub(super) struct Charge {
    /// The device whose history shows, by its id.
    pub(super) open: Option<String>,
    pub(super) reveal: Tween,
    /// The line drawing in from the left as the card opens or shows another device or span.
    pub(super) drawn: Tween,
    /// The last week rather than the last day.
    pub(super) week: bool,
}

impl Default for Charge {
    fn default() -> Self {
        Self { open: None, reveal: Tween::still(0.0), drawn: Tween::still(1.0), week: false }
    }
}

impl State {
    pub(super) fn charge_height(&self) -> f64 {
        chart::height(self.charge.open.as_deref().and_then(|id| self.charge_fact(id)).is_some())
    }

    /// The line under the chart: charging, or when the device was last charged, when known.
    fn charge_fact(&self, id: &str) -> Option<String> {
        if !self.app.prefs.borrow().battery_history {
            return Some("Battery history is off".into());
        }
        if crate::batteries::list(&self.app).iter().any(|g| g.id == id && g.charging) {
            return Some("Charging".into());
        }
        let at = crate::batterylog::with(id, |d| d.and_then(|d| log::last_charged(&d.points)))?;
        Some(format!("Last charged {}", log::ago(at, log::now())))
    }

    /// Draws the card at `y` as far as it is revealed; returns the height it takes.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_charge(&mut self, s: &gtk::Snapshot, now: i64, x0: f64, y: f64, inner: f64, shift: f64, hits: &mut Vec<(Hit, f64, f64, f64, f64)>) -> f64 {
        let Some(id) = self.charge.open.clone() else { return 0.0 };
        let gadget = crate::batteries::list(&self.app).into_iter().find(|g| g.id == id);
        let (points, name, glyph, coarse) = crate::batterylog::with(&id, |d| match d {
            Some(d) => (d.points.clone(), d.name.clone(), d.glyph.clone(), d.coarse),
            None => (Vec::new(), String::new(), String::new(), false),
        });
        let (name, glyph) = match &gadget {
            Some(g) => (g.name.clone(), g.glyph.to_string()),
            None => (name, glyph),
        };
        let to = log::now();
        // The line runs on to now while the device is here and its history kept.
        let here = gadget.clone().filter(|_| self.app.prefs.borrow().battery_history).map(|g| Point { at: to, level: g.level, charging: g.charging, end: false });
        let mut v = view(name, glyph, &points, here, self.charge.week, to, self.charge_fact(&id));
        // A level that's only Low, Normal or Full holds, then steps.
        v.steps = coarse || gadget.as_ref().is_some_and(|g| g.coarse.is_some());
        let cfg = self.app.cfg.clone();
        let look = Look { widget: self.canvas.upcast_ref(), cfg: &cfg, colors: Colors::panel(&self.app.palette_at(now)), round: self.app.round(), feel: &self.feel, now };
        let (reveal, drawn) = (self.charge.reveal.value(now).clamp(0.0, 1.0), self.charge.drawn.value(now));
        let spans = [(Hit::Span(false), "Day", !self.charge.week), (Hit::Span(true), "Week", self.charge.week)];
        chart::card(s, &look, &v, &spans, x0, y, inner, reveal, drawn, shift, hits)
    }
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
        ticks: if week { days(from, to) } else { chart::clock_ticks(from, to, 6 * 3600, "%H:%M") },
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

impl Control {
    /// Opens the history of the device behind ring `i`, closes it when it shows already, or
    /// shows the last day or week.
    pub(super) fn charge_act(&self, hit: Hit) {
        let now = glib::monotonic_time();
        let resize = match hit {
            Hit::Battery(i) => {
                let app = self.0.borrow().app.clone();
                let Some(g) = crate::batteries::list(&app).into_iter().nth(i) else { return };
                let mut s = self.0.borrow_mut();
                let shown = s.charge.reveal.target() > 0.0;
                if shown && s.charge.open.as_deref() == Some(g.id.as_str()) {
                    s.charge.reveal.go(0.0, now, 240, SHUT);
                    Some((240, SHUT))
                } else {
                    s.charge.open = Some(g.id.clone());
                    // This computer and the phone charge every day or so; the rest last longer.
                    s.charge.week = !g.own && !g.path.starts_with("kdeconnect:");
                    s.charge.drawn.set(0.0);
                    s.charge.drawn.go(1.0, now, 620, OPEN);
                    if !shown {
                        s.charge.reveal.go(1.0, now, 420, OPEN);
                        Some((420, OPEN))
                    } else {
                        // Another device may or may not have a line under its chart.
                        Some((260, OPEN))
                    }
                }
            }
            Hit::Span(week) => {
                let mut s = self.0.borrow_mut();
                if s.charge.week == week {
                    return;
                }
                s.charge.week = week;
                s.charge.drawn.set(0.0);
                s.charge.drawn.go(1.0, now, 620, OPEN);
                None
            }
            _ => return,
        };
        if let Some((ms, curve)) = resize {
            self.resize_with(ms, curve);
        }
        self.kick();
    }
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
