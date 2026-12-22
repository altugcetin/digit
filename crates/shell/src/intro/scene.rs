//! The startup animation's picture, in the shell's own flat shapes: a dot rises and turns into a
//! clover, drops and spreads into a pill, the pill parts into five discs, and each disc unfolds
//! into its letter of the wordmark. Then the backdrop closes onto the notch, which it shares its
//! colour with.

use gtk::{graphene, gsk, prelude::*};
use kit::motion::{self, Curve};
use kit::palette::Rgb;
use kit::shape;
use std::f64::consts::PI;

// Timeline, in milliseconds.
const BORN: f64 = 120.0;
const RISE_MS: f64 = 700.0;
const FALL: f64 = 860.0;
const LAND: f64 = 1180.0;
const SPREAD_MS: f64 = 460.0;
const PART: f64 = 1400.0;
const PART_MS: f64 = 300.0;
const UNFOLD: f64 = 1640.0;
const STAGGER: f64 = 65.0;
const UNFOLD_MS: f64 = 760.0;
const CLOSE: f64 = 3080.0;
const CLOSE_MS: f64 = 700.0;
const CLEAR: f64 = 3120.0;
const CLEAR_MS: f64 = 300.0;
const MELT: f64 = CLOSE + CLOSE_MS;
const MELT_MS: f64 = 140.0;
pub const END: f64 = MELT + MELT_MS;

/// The mark, in units of the bowl of its d; y points down from the middle of the bowl.
const LINE: f64 = 0.225;
const WIDE: f64 = 4.21;
const DOT: f64 = 0.155;
const DOT_Y: f64 = -0.88;
/// Where each letter's disc ends up: a bowl's middle, or a stem.
const SEATS: [f64; 5] = [0.0, 1.0, 2.0, 3.0, 3.68];
/// The discs before they unfold, evenly spaced around the middle of the word.
const MIDDLE: f64 = 1.62;
const GAP: f64 = 0.92;
const DISC: f64 = 0.30;
/// How high the clover rises, and its size there.
const APEX: f64 = -0.62;
const CLOVER: f64 = 0.62;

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

/// A stroke that grows both ways from where its disc was.
struct Piece {
    letter: usize,
    line: gsk::PathMeasure,
    /// How far along the line it starts from, and its wait after the letter begins, of 0 to 1.
    from: f64,
    wait: f64,
    /// The disc itself turns into it, rather than it coming out of what is already there.
    body: bool,
}

pub struct Mark(Vec<Piece>);

impl Mark {
    pub fn new() -> Self {
        let piece = |letter, from, wait, body, draw: &dyn Fn(&gsk::PathBuilder)| {
            let b = gsk::PathBuilder::new();
            draw(&b);
            Piece { letter, line: gsk::PathMeasure::new(&b.to_path()), from, wait, body }
        };
        let stem = |b: &gsk::PathBuilder, x: f32, top: f32, bottom: f32| {
            b.move_to(x, top);
            b.line_to(x, bottom);
        };
        let hook = (140.0 * PI / 180.0).sin_cos();
        Mark(vec![
            piece(0, 1.22, 0.22, false, &|b| stem(b, 0.5, -1.22, 0.5)),
            piece(1, 0.5, 0.0, true, &|b| stem(b, 1.0, -0.5, 0.5)),
            piece(2, 0.5, 0.22, false, &|b| {
                stem(b, 2.5, -0.5, 0.62);
                b.svg_arc_to(0.5, 0.5, 0.0, false, true, (2.0 + 0.5 * hook.1) as f32, (0.62 + 0.5 * hook.0) as f32);
            }),
            piece(3, 0.5, 0.0, true, &|b| stem(b, 3.0, -0.5, 0.5)),
            piece(4, 0.88, 0.0, true, &|b| {
                stem(b, 3.68, -0.88, 0.22);
                b.svg_arc_to(0.28, 0.28, 0.0, false, false, 3.96, 0.5);
            }),
            piece(4, 0.22, 0.26, false, &|b| {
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

fn disc(s: &gtk::Snapshot, x: f64, y: f64, r: f64, color: Rgb) {
    let shape = gsk::RoundedRect::from_rect(graphene::Rect::new((x - r) as f32, (y - r) as f32, (2.0 * r) as f32, (2.0 * r) as f32), r as f32);
    s.push_rounded_clip(&shape);
    s.append_color(&color.rgba(), shape.bounds());
    s.pop();
}

/// The dot that rises, turns and drops, as an outline whose four leaves come out and go in.
fn clover(t: f64) -> gsk::Path {
    let rise = motion::SETTLE.at(span(t, BORN, RISE_MS));
    let fall = span(t, FALL, LAND - FALL);
    let leaves = motion::IN_OUT_CUBIC.at(span(t, BORN + 120.0, 520.0)) * (1.0 - motion::IN_OUT_CUBIC.at(span(t, FALL - 80.0, 320.0)));
    let y = mix(mix(0.15, APEX, rise), 0.0, Curve::new(0.5, 0.0, 0.85, 0.6).at(fall));
    let size = mix(CLOVER * motion::SETTLE.at(span(t, BORN, RISE_MS * 0.8)), DISC, Curve::new(0.5, 0.0, 0.7, 1.0).at(fall));
    let turn = 1.25 * PI * motion::GENTLE.at(span(t, BORN, LAND - BORN));
    // Longer on its way down.
    let long = 1.0 + 0.16 * (PI * fall).sin();
    let b = gsk::PathBuilder::new();
    const STEPS: usize = 128;
    for i in 0..STEPS {
        let a = i as f64 / STEPS as f64 * 2.0 * PI;
        let r = size * (1.0 - 0.09 * leaves + 0.19 * leaves * (4.0 * a).cos());
        let (px, py) = ((MIDDLE + r * (a + turn).cos() / long) as f32, (y + r * (a + turn).sin() * long) as f32);
        if i == 0 { b.move_to(px, py); } else { b.line_to(px, py); }
    }
    b.close();
    b.to_path()
}

/// Where the discs are on their way out from the middle.
fn seat(letter: usize, t: f64) -> f64 {
    let out = Curve::new(0.2, 0.55, 0.2, 1.0).at(span(t, LAND, SPREAD_MS));
    MIDDLE + (letter as f64 - 2.0) * GAP * out
}

/// Half the height of the pill at `x`, from `parted` 0 (whole) up to where only its discs are left.
fn half(x: f64, seats: &[f64; 5], parted: f64) -> f64 {
    let round = seats.iter().map(|c| (DISC * DISC - (x - c).powi(2)).max(0.0).sqrt()).fold(0.0, f64::max);
    let neck = seats.windows(2).filter(|w| x >= w[0] && x <= w[1]).map(|w| {
        let u = (x - w[0]) / (w[1] - w[0]).max(1e-6);
        DISC * (1.0 - parted * (4.0 * u * (1.0 - u)).powf(1.6))
    }).fold(0.0, f64::max);
    round.max(neck)
}

/// The pill the dot spreads into, thinning between its discs until they come apart.
fn pill(t: f64) -> gsk::Path {
    let seats: [f64; 5] = std::array::from_fn(|i| seat(i, t));
    let parted = 5.0 * span(t, PART, PART_MS).powi(2);
    let (left, right) = (seats[0] - DISC, seats[4] + DISC);
    const STEPS: usize = 360;
    // Closer together toward the ends, where the outline turns fastest.
    let at = |i: usize| mix(left, right, 0.5 - 0.5 * (PI * i as f64 / STEPS as f64).cos());
    let b = gsk::PathBuilder::new();
    b.move_to(left as f32, 0.0);
    for i in 1..STEPS { b.line_to(at(i) as f32, -half(at(i), &seats, parted) as f32); }
    b.line_to(right as f32, 0.0);
    for i in (1..STEPS).rev() { b.line_to(at(i) as f32, half(at(i), &seats, parted) as f32); }
    b.close();
    b.to_path()
}

/// One letter, `p` of the way from its disc.
fn letter(s: &gtk::Snapshot, mark: &Mark, n: usize, p: f64, colors: &Colors) {
    let open = Curve::new(0.3, 0.0, 0.1, 1.0);
    let k = open.at(p);
    let shift = (seat(n, UNFOLD) - SEATS[n]) * (1.0 - k);
    let color = colors.ink.mix(colors.accent, motion::STANDARD.at(span(p, 0.3, 0.6)));
    let round = |width: f64| {
        let pen = gsk::Stroke::new(width as f32);
        pen.set_line_cap(gsk::LineCap::Round);
        pen.set_line_join(gsk::LineJoin::Round);
        pen
    };
    let width = mix(2.0 * DISC, LINE, open.at((p * 1.25).min(1.0)));
    // The disc of a d or g opens into its bowl, and the stem rides on its side.
    let bowl = matches!(n, 0 | 2);
    let radius = 0.5 * k;
    let x = SEATS[n] + shift;
    if bowl {
        if radius <= width / 2.0 {
            disc(s, x, 0.0, radius + width / 2.0, color);
        } else {
            let b = gsk::PathBuilder::new();
            b.add_circle(&graphene::Point::new(x as f32, 0.0), radius as f32);
            s.append_stroke(&b.to_path(), &round(width), &color.rgba());
        }
    }
    s.save();
    s.translate(&graphene::Point::new((shift - if bowl { 0.5 - radius } else { 0.0 }) as f32, 0.0));
    for piece in mark.0.iter().filter(|m| m.letter == n) {
        let grown = open.at(span(p, piece.wait, 1.0 - piece.wait));
        if grown <= 0.0 && !piece.body { continue; }
        let length = piece.line.length() as f64;
        let (a, z) = (piece.from * (1.0 - grown), mix(piece.from, length, grown));
        // The rest of a t's or a bowl's disc is as wide as the line by the time others leave it.
        let pen = round(if piece.body { width } else { LINE.min(width) * (grown * 6.0).min(1.0) });
        if z - a < 1e-3 {
            if let Some(at) = piece.line.point(a as f32) {
                let at = at.position(&piece.line.path());
                disc(s, at.x() as f64, at.y() as f64, width / 2.0, color);
            }
            continue;
        }
        let b = gsk::PathBuilder::new();
        match (piece.line.point(a as f32), piece.line.point(z as f32)) {
            (Some(from), Some(to)) if grown < 1.0 => b.add_segment(&piece.line.path(), &from, &to),
            _ => b.add_path(&piece.line.path()),
        }
        s.append_stroke(&b.to_path(), &pen, &color.rgba());
    }
    s.restore();
    // The dot of an i comes off the top of its stem and keeps the accent.
    if matches!(n, 1 | 3) {
        let up = open.at(span(p, 0.2, 0.8));
        if up > 0.0 { disc(s, x, mix(-0.5 * k, DOT_Y, up), mix(LINE / 2.0, DOT, up), colors.accent); }
    }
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
    if t <= BORN {
        return;
    }
    let unit = (h * 0.066).min(w * 0.6 / WIDE) * (slab.depth / h).sqrt();
    s.save();
    s.translate(&graphene::Point::new((w / 2.0 - (WIDE / 2.0 - 0.5 - LINE / 2.0) * unit) as f32, (slab.top + slab.depth / 2.0 + 0.1 * unit) as f32));
    s.scale(unit as f32, unit as f32);
    // Faded as one, so strokes don't show through where they meet.
    s.push_opacity(1.0 - clear);
    if t < LAND {
        s.append_fill(&clover(t), gsk::FillRule::Winding, &colors.accent.rgba());
    } else if t < UNFOLD {
        s.append_fill(&pill(t), gsk::FillRule::Winding, &colors.accent.rgba());
    } else {
        for n in 0..5 { letter(s, mark, n, span(t, UNFOLD + n as f64 * STAGGER, UNFOLD_MS), colors); }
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
    fn the_pill_is_whole_when_it_lands_and_five_discs_before_they_unfold() {
        let seats: [f64; 5] = std::array::from_fn(|i| seat(i, UNFOLD));
        let parted = 5.0 * span(UNFOLD, PART, PART_MS).powi(2);
        for w in seats.windows(2) {
            let between = (w[0] + w[1]) / 2.0;
            assert!((half(between, &seats, 0.0) - DISC).abs() < 1e-9);
            assert_eq!(half(between, &seats, parted), 0.0);
        }
        assert!(seats.iter().all(|c| (half(*c, &seats, parted) - DISC).abs() < 1e-9));
        assert!((0..5).all(|i| seat(i, LAND) == MIDDLE) && LAND + SPREAD_MS <= UNFOLD);
    }

    #[test]
    fn the_wordmark_is_whole_and_rests_before_it_clears() {
        const { assert!(UNFOLD + 4.0 * STAGGER + UNFOLD_MS < CLOSE - 300.0 && CLOSE <= CLEAR) };
    }
}
