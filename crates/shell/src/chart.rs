//! The history card opened under (or over) a row of rings: what it shows and the spans to
//! choose from, a chart of the values over the span, and a line of what they say. Control
//! Center's battery and system histories draw with it, on a card of their own, and so does the
//! desktop's System widget, in the widget's own ink on its card or straight on the wallpaper.

use crate::config::Config;
use crate::draw::{self, Face};
use crate::feel::{self, Feel};
use gtk::{glib, graphene, gsk, pango, prelude::*};
use kit::palette::{GREEN, Palette, Rgb};

/// Space above the card, between it and the rings.
const TOP: f64 = 4.0;
const HEAD: f64 = 40.0;
const PLOT: f64 = 84.0;
const AXIS: f64 = 24.0;
const NOTE: f64 = 20.0;

/// One reading: when (seconds), how high (0 to 1), whether it is in green (charging), and
/// whether the line stops after it (the device went away, the readings paused).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mark {
    pub at: f64,
    pub value: f64,
    pub alt: bool,
    pub end: bool,
}

/// What a card shows.
pub(crate) struct View {
    pub glyph: String,
    pub name: String,
    pub from: f64,
    pub to: f64,
    pub marks: Vec<Mark>,
    /// The labels at the top, the middle and the bottom of the chart.
    pub scale: [String; 3],
    /// Where the labels under the chart go, and what they say.
    pub ticks: Vec<(f64, String)>,
    pub note: Option<String>,
    /// The values hold until the next reading and then step, rather than going over to it.
    pub steps: bool,
}

/// The colors a card draws in: its own fill (none when it sits on another card or straight on
/// the wallpaper), the ink of its text, the dimmer ink of what's secondary, the faint ink of the
/// chart's labels, its lines, and the chart's line.
#[derive(Clone, Copy)]
pub(crate) struct Colors {
    pub fill: Option<Rgb>,
    pub ink: Rgb,
    pub meta: Rgb,
    pub faint: Rgb,
    pub grid: Rgb,
    pub line: Rgb,
}

impl Colors {
    /// On a panel of the shell: a card of its own, the line in the accent.
    pub fn panel(pal: &Palette) -> Self {
        Self { fill: Some(pal.tile(0.045)), ink: pal.ink_main, meta: pal.ink_meta, faint: pal.ink_faint, grid: pal.ink_main.alpha(0.07), line: pal.accent }
    }

    /// In one ink, as the desktop's widgets draw.
    pub fn ink(ink: Rgb) -> Self {
        Self { fill: None, ink, meta: ink.alpha(0.72), faint: ink.alpha(0.55), grid: ink.alpha(0.14), line: ink }
    }
}

/// How the card draws: the widget it's in, the config, its colors and roundness, its buttons'
/// feel, and the frame's time.
pub(crate) struct Look<'a, K> {
    pub widget: &'a gtk::Widget,
    pub cfg: &'a Config,
    pub colors: Colors,
    pub round: f64,
    pub feel: &'a Feel<K>,
    pub now: i64,
}

/// The card's height, with a line under the chart or without.
pub(crate) fn height(note: bool) -> f64 {
    TOP + 6.0 + HEAD + PLOT + AXIS + if note { NOTE } else { 0.0 } + 12.0
}

fn fill(s: &gtk::Snapshot, x: f64, y: f64, w: f64, h: f64, r: f64, c: Rgb) {
    draw::fill(s, &draw::round(x, y, w, h, r), c);
}

/// Draws the card at `y`, as far as `reveal` shows it, its line `drawn` in from the left so far;
/// returns the height it takes. `spans` are the spans to choose from: each one's button, label
/// and whether it's chosen; the buttons go in `hits`, moved down by `shift`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn card<K: Copy + PartialEq>(s: &gtk::Snapshot, look: &Look<K>, v: &View, spans: &[(K, &str, bool)], x0: f64, y: f64, inner: f64, reveal: f64, drawn: f64, shift: f64, hits: &mut Vec<(K, f64, f64, f64, f64)>) -> f64 {
    let full = height(v.note.is_some());
    let vis = full * reveal;
    if vis < 0.5 {
        return 0.0;
    }
    let (w, cfg, c, now) = (look.widget, look.cfg, look.colors, look.now);
    let left = pango::Alignment::Left;
    s.push_clip(&graphene::Rect::new((x0 - 8.0) as f32, y as f32, (inner + 16.0) as f32, vis as f32));
    s.push_opacity(reveal.powf(0.6));
    let top = y + TOP;
    // On a card of its own its content keeps in from the card's edges.
    let inset = match c.fill {
        Some(f) => {
            fill(s, x0, top, inner, full - TOP, 20.0 * look.round, f);
            16.0
        }
        None => 0.0,
    };
    let (cx, cw) = (x0 + inset, inner - 2.0 * inset);
    let mut local: Vec<(K, f64, f64, f64, f64)> = Vec::new();

    // What it shows, and the spans to choose from.
    let mid = top + 6.0 + HEAD / 2.0;
    let mut chips = cx + cw;
    for &(key, label, chosen) in spans.iter().rev() {
        let pw = draw::width(w, cfg, label, 12.5, Face::Text(560)).ceil() + 22.0;
        chips -= pw;
        let on = look.feel.on(key, chosen, now);
        let glow = look.feel.glow(key, now);
        feel::scaled(s, look.feel.scale(key, feel::PILL, now), chips + pw / 2.0, mid, || {
            fill(s, chips, mid - 13.0, pw, 26.0, 13.0, c.ink.alpha(0.13 * on + 0.07 * glow * (1.0 - on)));
            draw::text(s, w, cfg, label, 12.5, Face::Text(if chosen { 560 } else { 500 }), c.meta.mix(c.ink, on), chips, mid, pw, pango::Alignment::Center);
        });
        local.push((key, chips, mid - 13.0, pw, 26.0));
        chips -= 4.0;
    }
    if !v.glyph.is_empty() {
        draw::icon(s, w, cfg, &v.glyph, 18.0, true, c.meta, cx + 9.0, mid);
    }
    draw::text(s, w, cfg, &v.name, 14.0, Face::Text(560), c.ink, cx + 26.0, mid, chips - cx - 32.0, left);

    // The chart: faint lines at the top, the middle and the bottom, labelled on the right, and
    // the values as a line with the area under it.
    let scale = v.scale.iter().map(|l| draw::width(w, cfg, l, 11.0, Face::Number(500))).fold(0.0, f64::max).ceil() + 8.0;
    let (px, pw) = (cx, cw - scale);
    let (py, ph) = (top + 6.0 + HEAD + 6.0, PLOT - 12.0);
    let y_at = |value: f64| py + ph * (1.0 - value.clamp(0.0, 1.0));
    for (value, label) in [1.0, 0.5, 0.0].into_iter().zip(&v.scale) {
        let ly = y_at(value).round();
        s.append_color(&c.grid.rgba(), &graphene::Rect::new(px as f32, (ly - 0.5) as f32, pw as f32, 1.0));
        draw::text(s, w, cfg, label, 11.0, Face::Number(500), c.faint, px + pw + 6.0, ly, scale, left);
    }
    let span = (v.to - v.from).max(1.0);
    let x_at = |at: f64| px + (at - v.from) / span * pw;
    s.push_clip(&graphene::Rect::new(px as f32, (py - 3.0) as f32, (pw * drawn.clamp(0.0, 1.0) + 3.0) as f32, (ph + 6.0) as f32));
    for run in v.marks.split_inclusive(|m| m.end) {
        let run = if v.steps { stepped(run) } else { run.to_vec() };
        line(s, &run, &x_at, &y_at, c.line, 0.14);
    }
    s.pop();
    let ay = py + ph + AXIS / 2.0 + 2.0;
    for (at, label) in &v.ticks {
        let x = x_at(*at);
        if x > px + 14.0 && x < px + pw - 14.0 {
            draw::text(s, w, cfg, label, 11.0, Face::Text(450), c.meta, x - 30.0, ay, 60.0, pango::Alignment::Center);
        }
    }

    // What the values say.
    if let Some(note) = &v.note {
        draw::text(s, w, cfg, note, 13.0, Face::Text(500), c.ink, cx, py + ph + AXIS + NOTE / 2.0, cw, left);
    }
    s.pop();
    s.pop();
    hits.extend(local.into_iter().filter(|(_, _, hy, _, hh)| hy + hh <= y + vis + 0.5).map(|(h, hx, hy, hw, hh)| (h, hx, hy + shift, hw, hh)));
    vis
}

/// `run` held at each value until the next reading, where it steps to that one.
fn stepped(run: &[Mark]) -> Vec<Mark> {
    let mut out = Vec::with_capacity(run.len() * 2);
    for (i, m) in run.iter().enumerate() {
        if let Some(prev) = i.checked_sub(1).map(|i| run[i]) {
            out.push(Mark { at: m.at, end: false, ..prev });
        }
        out.push(*m);
    }
    out
}

/// One unbroken run of readings in `accent`: the area under it, `area` as strong, and the line,
/// green where it is `alt`. A run of one reading is a dot.
pub(crate) fn line(s: &gtk::Snapshot, run: &[Mark], x_at: &impl Fn(f64) -> f64, y_at: &impl Fn(f64) -> f64, accent: Rgb, area: f64) {
    let at = |m: &Mark| (x_at(m.at) as f32, y_at(m.value) as f32);
    let tint = |m: &Mark| if m.alt { GREEN } else { accent };
    let [first, .., last] = run else {
        if let [only] = run {
            let (x, y) = at(only);
            let dot = gsk::PathBuilder::new();
            dot.add_circle(&graphene::Point::new(x, y), 2.5);
            s.append_fill(&dot.to_path(), gsk::FillRule::Winding, &tint(only).rgba());
        }
        return;
    };
    let base = y_at(0.0) as f32;
    let under = gsk::PathBuilder::new();
    under.move_to(at(first).0, base);
    for m in run {
        let (x, y) = at(m);
        under.line_to(x, y);
    }
    under.line_to(at(last).0, base);
    under.close();
    s.append_fill(&under.to_path(), gsk::FillRule::Winding, &accent.alpha(area).rgba());
    let stroke = gsk::Stroke::new(2.0);
    stroke.set_line_cap(gsk::LineCap::Round);
    stroke.set_line_join(gsk::LineJoin::Round);
    // Each stretch is tinted by the reading it starts from.
    for part in run.windows(2).collect::<Vec<_>>().chunk_by(|a, b| a[0].alt == b[0].alt) {
        let path = gsk::PathBuilder::new();
        let (x, y) = at(&part[0][0]);
        path.move_to(x, y);
        for pair in part {
            let (x, y) = at(&pair[1]);
            path.line_to(x, y);
        }
        s.append_stroke(&path.to_path(), &stroke, &tint(&part[0][0]).rgba());
    }
}

/// Labels on the clock every `step` seconds between `from` and `to` (Unix seconds), as `format`
/// writes the time ("%H:%M").
pub(crate) fn clock_ticks(from: i64, to: i64, step: i64, format: &str) -> Vec<(f64, String)> {
    let offset = glib::DateTime::from_unix_local(from).map(|d| d.utc_offset().as_seconds()).unwrap_or(0);
    let mut at = (from + offset).div_euclid(step) * step + step - offset;
    let mut out = Vec::new();
    while at < to {
        if let Ok(label) = glib::DateTime::from_unix_local(at).and_then(|d| d.format(format)) {
            out.push((at as f64, label.to_string()));
        }
        at += step;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stepped_run_holds_each_value_until_the_next() {
        let m = |at: f64, value: f64| Mark { at, value, alt: false, end: false };
        let steps: Vec<(f64, f64)> = stepped(&[m(0.0, 0.55), m(10.0, 0.2), m(20.0, 0.2)]).iter().map(|m| (m.at, m.value)).collect();
        assert_eq!(steps, [(0.0, 0.55), (10.0, 0.55), (10.0, 0.2), (20.0, 0.2), (20.0, 0.2)]);
    }

    #[test]
    fn clock_ticks_fall_on_whole_steps_of_the_local_clock() {
        let to = 1_796_569_856;
        let ticks = clock_ticks(to - 86_400, to, 6 * 3600, "%H:%M");
        assert!((3..=4).contains(&ticks.len()), "{ticks:?}");
        assert!(ticks.iter().all(|(_, label)| ["00:00", "06:00", "12:00", "18:00"].contains(&label.as_str())), "{ticks:?}");
        let minutes = clock_ticks(to - 600, to, 120, "%H:%M");
        assert_eq!(minutes.len(), 5, "{minutes:?}");
        assert!(minutes.iter().all(|(_, label)| label.ends_with(['0', '2', '4', '6', '8'])));
    }
}
