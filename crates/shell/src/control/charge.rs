//! Control Center's battery history, under the battery rings: the chosen device's charge over
//! the last day or week, and when it was last charged. Clicking a ring
//! opens it, clicking that ring again closes it, and another ring shows that device instead.

use super::{Control, Hit, State, fill, rounded};
use crate::draw::{self, Face};
use crate::feel;
use gtk::{glib, graphene, gsk, pango, prelude::*};
use kit::batterylog::{self as log, DAY, Point};
use kit::motion::{Curve, Tween};
use kit::palette::{GREEN, Rgb};

const OPEN: Curve = Curve::new(0.16, 1.0, 0.3, 1.0);
const SHUT: Curve = Curve::new(0.4, 0.0, 0.9, 0.6);
/// Space above the card, between it and the rings.
const TOP: f64 = 4.0;
const HEAD: f64 = 40.0;
const PLOT: f64 = 84.0;
const AXIS: f64 = 24.0;
const FACT: f64 = 20.0;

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
        let fact = self.charge.open.as_deref().and_then(|id| self.charge_fact(id));
        TOP + 6.0 + HEAD + PLOT + AXIS + if fact.is_some() { FACT } else { 0.0 } + 12.0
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
        let reveal = self.charge.reveal.value(now).clamp(0.0, 1.0);
        let full = self.charge_height();
        let vis = full * reveal;
        let Some(id) = self.charge.open.clone().filter(|_| vis >= 0.5) else { return 0.0 };
        let pal = self.app.palette_at(now);
        let cfg = self.app.cfg.clone();
        let canvas = self.canvas.clone();
        let keeping = self.app.prefs.borrow().battery_history;
        let gadget = crate::batteries::list(&self.app).into_iter().find(|g| g.id == id);
        let (all, name, glyph) = crate::batterylog::with(&id, |d| match d {
            Some(d) => (d.points.clone(), d.name.clone(), d.glyph.clone()),
            None => (Vec::new(), String::new(), String::new()),
        });
        let (name, glyph) = match &gadget {
            Some(g) => (g.name.clone(), g.glyph.to_string()),
            None => (name, glyph),
        };
        s.push_clip(&graphene::Rect::new((x0 - 8.0) as f32, y as f32, (inner + 16.0) as f32, vis as f32));
        s.push_opacity(reveal.powf(0.6));
        let top = y + TOP;
        fill(s, &rounded(x0, top, inner, full - TOP, 20.0 * self.app.round()), pal.tile(0.045));
        let (cx, cw) = (x0 + 16.0, inner - 32.0);
        let left = pango::Alignment::Left;
        let mut local: Vec<(Hit, f64, f64, f64, f64)> = Vec::new();

        // The device, and the span to show.
        let mid = top + 6.0 + HEAD / 2.0;
        let mut chips = cx + cw;
        for (week, label) in [(true, "Week"), (false, "Day")] {
            let key = Hit::Span(week);
            let w = draw::width(&canvas, &cfg, label, 12.5, Face::Text(560)).ceil() + 22.0;
            chips -= w;
            let on = self.feel.on(key, self.charge.week == week, now);
            let glow = self.feel.glow(key, now);
            feel::scaled(s, self.feel.scale(key, feel::PILL, now), chips + w / 2.0, mid, || {
                fill(s, &rounded(chips, mid - 13.0, w, 26.0, 13.0), pal.ink_main.alpha(0.13 * on + 0.07 * glow * (1.0 - on)));
                draw::text(s, &canvas, &cfg, label, 12.5, Face::Text(if self.charge.week == week { 560 } else { 500 }), pal.ink_meta.mix(pal.ink_main, on), chips, mid, w, pango::Alignment::Center);
            });
            local.push((key, chips, mid - 13.0, w, 26.0));
            chips -= 4.0;
        }
        if !glyph.is_empty() {
            draw::icon(s, &canvas, &cfg, &glyph, 18.0, true, pal.ink_meta, cx + 9.0, mid);
        }
        draw::text(s, &canvas, &cfg, &name, 14.0, Face::Text(560), pal.ink_main, cx + 26.0, mid, chips - cx - 32.0, left);

        // The chart: faint lines at 0, 50 and 100 %, the level as a line with the area under it.
        // Room on the right for the widest level label.
        let scale = draw::width(&canvas, &cfg, "100%", 11.0, Face::Number(500)).ceil() + 8.0;
        let (px, pw) = (cx, cw - scale);
        let (py, ph) = (top + 6.0 + HEAD + 6.0, PLOT - 12.0);
        let y_at = |level: f64| py + ph * (1.0 - level / 100.0);
        for level in [100.0, 50.0, 0.0] {
            let ly = y_at(level).round();
            s.append_color(&pal.ink_main.alpha(0.07).rgba(), &graphene::Rect::new(px as f32, (ly - 0.5) as f32, pw as f32, 1.0));
            draw::text(s, &canvas, &cfg, &format!("{level}%"), 11.0, Face::Number(500), pal.ink_faint, px + pw + 6.0, ly, scale, left);
        }
        let span = if self.charge.week { 7 * DAY } else { DAY };
        let to = log::now();
        let from = to - span;
        let mut points = log::since(&all, from).to_vec();
        if keeping && let Some(g) = &gadget {
            points.push(Point { at: to, level: g.level, charging: g.charging, end: false });
        }
        let x_at = |at: i64| px + (at - from) as f64 / span as f64 * pw;
        let drawn = self.charge.drawn.value(now).clamp(0.0, 1.0);
        s.push_clip(&graphene::Rect::new(px as f32, (py - 3.0) as f32, (pw * drawn + 3.0) as f32, (ph + 6.0) as f32));
        for run in points.split_inclusive(|p| p.end) {
            line(s, run, &x_at, &y_at, pal.accent);
        }
        s.pop();

        // When: the hours of the day, or the days of the week.
        let ay = py + ph + AXIS / 2.0 + 2.0;
        for (at, label) in ticks(from, to, self.charge.week) {
            let x = x_at(at);
            if x > px + 14.0 && x < px + pw - 14.0 {
                draw::text(s, &canvas, &cfg, &label, 11.0, Face::Text(450), pal.ink_meta, x - 30.0, ay, 60.0, pango::Alignment::Center);
            }
        }

        // What the history says.
        if let Some(fact) = self.charge_fact(&id) {
            draw::text(s, &canvas, &cfg, &fact, 13.0, Face::Text(500), pal.ink_main, cx, py + ph + AXIS + FACT / 2.0, cw, left);
        }
        s.pop();
        s.pop();
        hits.extend(local.into_iter().filter(|(_, _, hy, _, hh)| hy + hh <= y + vis + 0.5).map(|(h, hx, hy, hw, hh)| (h, hx, hy + shift, hw, hh)));
        vis
    }
}

/// One unbroken run of readings: the area under it and the line, green where it was charging.
/// A run of one reading is a dot.
fn line(s: &gtk::Snapshot, run: &[Point], x_at: &impl Fn(i64) -> f64, y_at: &impl Fn(f64) -> f64, accent: Rgb) {
    let at = |p: &Point| ((x_at(p.at)) as f32, y_at(p.level as f64) as f32);
    let tint = |p: &Point| if p.charging { GREEN } else { accent };
    let [first, ..] = run else { return };
    if run.len() == 1 {
        let (x, y) = at(first);
        let dot = gsk::PathBuilder::new();
        dot.add_circle(&graphene::Point::new(x, y), 2.5);
        s.append_fill(&dot.to_path(), gsk::FillRule::Winding, &tint(first).rgba());
        return;
    }
    let base = y_at(0.0) as f32;
    let area = gsk::PathBuilder::new();
    area.move_to(at(first).0, base);
    for p in run {
        let (x, y) = at(p);
        area.line_to(x, y);
    }
    area.line_to(at(&run[run.len() - 1]).0, base);
    area.close();
    s.append_fill(&area.to_path(), gsk::FillRule::Winding, &accent.alpha(0.14).rgba());
    let stroke = gsk::Stroke::new(2.0);
    stroke.set_line_cap(gsk::LineCap::Round);
    stroke.set_line_join(gsk::LineJoin::Round);
    // Each stretch is tinted by the reading it starts from.
    for part in run.windows(2).collect::<Vec<_>>().chunk_by(|a, b| a[0].charging == b[0].charging) {
        let path = gsk::PathBuilder::new();
        let (x, y) = at(&part[0][0]);
        path.move_to(x, y);
        for w in part {
            let (x, y) = at(&w[1]);
            path.line_to(x, y);
        }
        s.append_stroke(&path.to_path(), &stroke, &tint(&part[0][0]).rgba());
    }
}

/// Where the labels under the chart go: every six hours of the clock for a day, the middle of
/// each day for a week.
fn ticks(from: i64, to: i64, week: bool) -> Vec<(i64, String)> {
    let local = |at: i64| glib::DateTime::from_unix_local(at).ok();
    let Some(start) = local(from) else { return Vec::new() };
    let (y, m, d) = start.ymd();
    let Some(midnight) = glib::DateTime::from_local(y, m, d, 0, 0, 0.0).ok() else { return Vec::new() };
    let mut out = Vec::new();
    if week {
        for k in 0..9 {
            let Some(day) = midnight.add_days(k).ok() else { continue };
            let (a, b) = (day.to_unix().max(from), day.add_days(1).map(|n| n.to_unix()).unwrap_or(i64::MAX).min(to));
            if b - a >= DAY / 2 && let Ok(name) = day.format("%a") {
                out.push(((a + b) / 2, name.to_string()));
            }
        }
    } else {
        for k in 0..10 {
            let Some(at) = midnight.add_hours(6 * k).ok() else { continue };
            if at.to_unix() > from && at.to_unix() < to && let Ok(label) = at.format("%H:%M") {
                out.push((at.to_unix(), label.to_string()));
            }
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
    fn a_day_is_marked_every_six_hours_and_a_week_by_its_days() {
        let to = 1_796_569_856;
        let day = ticks(to - DAY, to, false);
        assert!((3..=4).contains(&day.len()), "{day:?}");
        assert!(day.windows(2).all(|w| w[1].0 - w[0].0 == 6 * 3600));
        assert!(day.iter().all(|(at, label)| *at > to - DAY && *at < to && label.len() == 5));
        let week = ticks(to - 7 * DAY, to, true);
        assert!((6..=7).contains(&week.len()), "{week:?}");
        assert!(week.iter().all(|(at, _)| *at > to - 7 * DAY && *at < to));
    }
}
