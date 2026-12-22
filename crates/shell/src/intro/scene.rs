//! The startup animation's picture: the wordmark writes itself in plain strokes, the dots of its
//! i's come in, and the backdrop closes onto the notch, which it shares its colour with.

use gtk::{graphene, gsk, prelude::*};
use kit::motion::{self, Curve};
use kit::palette::Rgb;
use kit::shape;
use std::f64::consts::PI;

// Timeline, in milliseconds.
const WRITE: f64 = 180.0;
const STAGGER: f64 = 80.0;
const STROKE: f64 = 620.0;
const DOTS: f64 = 980.0;
const DOT_MS: f64 = 420.0;
const CLEAR: f64 = 1900.0;
const CLEAR_MS: f64 = 300.0;
const CLOSE: f64 = 1860.0;
const CLOSE_MS: f64 = 700.0;
const MELT: f64 = CLOSE + CLOSE_MS;
const MELT_MS: f64 = 140.0;
pub const END: f64 = MELT + MELT_MS;

const HAND: Curve = Curve::new(0.45, 0.0, 0.15, 1.0);

/// The mark, in units of the bowl of its d; y points down from the middle of the bowl.
const LINE: f64 = 0.225;
const WIDE: f64 = 4.21;
const DOT: f64 = 0.155;
const DOT_Y: f64 = -0.88;
const DOT_X: [f64; 2] = [1.0, 3.0];

/// The notch at rest: a shape hanging from the top edge's middle, or floating under it.
#[derive(Clone, Copy, Debug)]
pub struct Rest {
    pub top: f64,
    pub width: f64,
    pub depth: f64,
    pub radius: f64,
    pub float: f64,
}

pub struct Colors {
    pub body: Rgb,
    pub ink: Rgb,
    pub accent: Rgb,
}

/// The strokes in the order they are written, with the letter each belongs to.
pub struct Mark(Vec<(f64, gsk::PathMeasure)>);

impl Mark {
    pub fn new() -> Self {
        let line = |order: f64, draw: &dyn Fn(&gsk::PathBuilder)| {
            let b = gsk::PathBuilder::new();
            draw(&b);
            (order, gsk::PathMeasure::new(&b.to_path()))
        };
        // A bowl starts at its stem, over the top and around.
        let bowl = |b: &gsk::PathBuilder, x: f32| {
            b.move_to(x + 0.5, 0.0);
            b.svg_arc_to(0.5, 0.5, 0.0, false, false, x - 0.5, 0.0);
            b.svg_arc_to(0.5, 0.5, 0.0, false, false, x + 0.5, 0.0);
        };
        let stem = |b: &gsk::PathBuilder, x: f32, from: f32, to: f32| {
            b.move_to(x, from);
            b.line_to(x, to);
        };
        let hook = (140.0 * PI / 180.0).sin_cos();
        Mark(vec![
            line(0.0, &|b| bowl(b, 0.0)),
            line(1.0, &|b| stem(b, 0.5, -1.22, 0.5)),
            line(2.0, &|b| stem(b, 1.0, -0.5, 0.5)),
            line(3.0, &|b| bowl(b, 2.0)),
            line(4.0, &|b| {
                stem(b, 2.5, -0.5, 0.62);
                b.svg_arc_to(0.5, 0.5, 0.0, false, true, (2.0 + 0.5 * hook.1) as f32, (0.62 + 0.5 * hook.0) as f32);
            }),
            line(5.0, &|b| stem(b, 3.0, -0.5, 0.5)),
            line(6.0, &|b| {
                stem(b, 3.68, -0.88, 0.22);
                b.svg_arc_to(0.28, 0.28, 0.0, false, false, 3.96, 0.5);
            }),
            line(7.0, &|b| {
                b.move_to(3.46, -0.5);
                b.line_to(3.98, -0.5);
            }),
        ])
    }
}

/// 0 to 1 over `ms` from `from`.
fn span(t: f64, from: f64, ms: f64) -> f64 {
    ((t - from) / ms).clamp(0.0, 1.0)
}

fn mix(a: f64, b: f64, k: f64) -> f64 {
    a + (b - a) * k
}

/// The backdrop's shape `k` of the way from the whole screen to the notch.
fn closing(w: f64, h: f64, rest: &Rest, k: f64) -> Rest {
    Rest {
        top: mix(0.0, rest.top, k),
        width: mix(w, rest.width, k),
        depth: mix(h, rest.depth, k),
        // Rounder on the way, as the shell's large panels are, down to the notch's own corners.
        radius: rest.radius * k + 64.0 * (PI * k.sqrt()).sin().max(0.0),
        float: rest.float * (k * 12.0).min(1.0),
    }
}

/// Draws the moment `t` milliseconds in on a `w` by `h` screen, closing onto `rest`, or fading
/// where there is no notch.
pub fn draw(s: &gtk::Snapshot, mark: &Mark, t: f64, w: f64, h: f64, colors: &Colors, rest: Option<Rest>) {
    let k = motion::IN_OUT_CUBIC.at(span(t, CLOSE, CLOSE_MS));
    let gone = match rest {
        Some(_) => span(t, MELT, MELT_MS),
        None => k,
    };
    if gone >= 1.0 {
        return;
    }
    let body = colors.body.alpha(1.0 - gone);
    match rest.filter(|_| k > 0.0) {
        Some(rest) => {
            let r = closing(w, h, &rest, k);
            if let Some((slab, coves)) = shape::island_parts(w / 2.0, r.top, r.width, r.depth, r.radius, 6.0 * (1.0 - r.float), r.radius * r.float) {
                s.push_rounded_clip(&slab);
                s.append_color(&body.rgba(), slab.bounds());
                s.pop();
                if let Some(c) = coves { s.append_fill(&c, gsk::FillRule::Winding, &body.rgba()); }
            }
        }
        None => s.append_color(&body.rgba(), &graphene::Rect::new(0.0, 0.0, w as f32, h as f32)),
    }

    // The mark goes along with the backdrop while it clears.
    let slab = rest.map_or(Rest { top: 0.0, width: w, depth: h, radius: 0.0, float: 0.0 }, |r| closing(w, h, &r, k));
    let clear = motion::STANDARD.at(span(t, CLEAR, CLEAR_MS));
    if clear >= 1.0 {
        return;
    }
    let unit = (h * 0.066).min(w * 0.6 / WIDE) * (slab.depth / h).sqrt();
    s.save();
    s.translate(&graphene::Point::new((w / 2.0 - (WIDE / 2.0 - 0.5 - LINE / 2.0) * unit) as f32, (slab.top + slab.depth / 2.0 + 0.1 * unit) as f32));
    s.scale(unit as f32, unit as f32);
    // Faded as one, so strokes don't show through where they meet.
    s.push_opacity(1.0 - clear);
    for (order, stroke) in &mark.0 {
        let p = span(t, WRITE + order * STAGGER, STROKE);
        if p <= 0.0 { continue; }
        let b = gsk::PathBuilder::new();
        let end = stroke.length() * HAND.at(p) as f32;
        match (stroke.point(0.0), stroke.point(end)) {
            (Some(from), Some(to)) if p < 1.0 => b.add_segment(&stroke.path(), &from, &to),
            _ => b.add_path(&stroke.path()),
        }
        // The pen comes down softly, so a stroke doesn't start as a dot.
        let pen = gsk::Stroke::new((LINE * motion::STANDARD.at((p * 3.0).min(1.0))) as f32);
        pen.set_line_cap(gsk::LineCap::Round);
        pen.set_line_join(gsk::LineJoin::Round);
        s.append_stroke(&b.to_path(), &pen, &colors.ink.rgba());
    }
    for (i, x) in DOT_X.into_iter().enumerate() {
        let p = motion::SETTLE.at(span(t, DOTS + i as f64 * 90.0, DOT_MS));
        if p <= 0.0 { continue; }
        let r = DOT * mix(0.4, 1.0, p);
        let y = DOT_Y - 0.22 * (1.0 - p);
        let dot = gsk::RoundedRect::from_rect(graphene::Rect::new((x - r) as f32, (y - r) as f32, (2.0 * r) as f32, (2.0 * r) as f32), r as f32);
        s.push_rounded_clip(&dot);
        s.append_color(&colors.accent.alpha(p).rgba(), dot.bounds());
        s.pop();
    }
    s.pop();
    s.restore();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backdrop_closes_from_the_whole_screen_onto_the_notch() {
        let rest = Rest { top: 6.0, width: 116.0, depth: 30.0, radius: 15.0, float: 1.0 };
        let (from, to) = (closing(1920.0, 1080.0, &rest, 0.0), closing(1920.0, 1080.0, &rest, 1.0));
        assert_eq!((from.top, from.width, from.depth, from.radius), (0.0, 1920.0, 1080.0, 0.0));
        assert_eq!((to.top, to.width, to.depth, to.float), (rest.top, rest.width, rest.depth, rest.float));
        assert!((to.radius - rest.radius).abs() < 1e-9);
    }

    #[test]
    fn the_wordmark_is_whole_before_it_clears() {
        let last = Mark::new().0.iter().map(|(order, _)| WRITE + order * STAGGER + STROKE).fold(0.0, f64::max);
        assert!(last < CLEAR - 300.0 && DOTS + 90.0 + DOT_MS < CLEAR - 300.0);
    }
}
