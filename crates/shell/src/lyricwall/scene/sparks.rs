//! What flies about behind the words, in the colors of the wallpaper: rings, confetti, sparks,
//! bubbles. A song has a few kinds of its own, one of which it keeps for the chorus. They go off
//! with some of its words, a while apart, whatever the style, and don't leave with the line.

use std::f32::consts::{PI, TAU};

use crate::lyricwall::color::Rgba;
use crate::lyricwall::geom::Transform;
use crate::lyricwall::lyrics::Lyrics;

use super::presets::{Enter, Layout};
use super::story::Part;
use super::stunts::{Shape, shape};
use super::{Builder, Item, clamp01f, ease_out_back, ease_out_cubic, ease_out_expo, lerp, mix64, rand01, word_key};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Spark {
    /// Rings shoot out, one after the other.
    Rings,
    /// Large soft circles grow behind it.
    Circles,
    Confetti,
    /// Streaks fly off to all sides.
    Streaks,
    Bubbles,
    /// A cloud of dust is pushed outward.
    Dust,
    Stars,
    /// Dots wind their way out.
    Whirl,
}

const ALL: [Spark; 8] = [Spark::Rings, Spark::Circles, Spark::Confetti, Spark::Streaks, Spark::Bubbles, Spark::Dust, Spark::Stars, Spark::Whirl];

/// Where and when one goes off.
pub(crate) struct Lit {
    pub at: f64,
    pub what: Spark,
    pub key: u64,
    /// How large it is, against others.
    pub big: f32,
}

/// How long the longest of them takes.
pub(crate) const BURN: f64 = 1.9;

/// The kinds a song has: two for its verses, and one for the chorus.
fn kinds(seed: u64) -> [Spark; 3] {
    let mut all = ALL;
    all.sort_by_key(|k| mix64(seed ^ (*k as u64 + 1).wrapping_mul(0x9E37_79B9)));
    [all[0], all[1], all[2]]
}

/// What goes off in a song, in order. Only with words whose times are known.
pub(crate) fn lit(ly: &Lyrics, parts: &[Part], seed: u64) -> Vec<Lit> {
    let kinds = kinds(seed);
    let mut out: Vec<Lit> = Vec::new();
    for (line, part) in ly.lines.iter().zip(parts).filter(|(l, _)| !l.whole) {
        // Some have enough of that already, and some need the quiet.
        let own = matches!(part.style.layout, Layout::Stars | Layout::Vinyl | Layout::Message | Layout::Solo | Layout::Dust) || matches!(part.style.enter, Enter::Burst | Enter::Flash);
        if own {
            continue;
        }
        let (chorus, apart) = (part.chorus.is_some(), if part.chorus.is_some() { 1.5 } else { 3.4 });
        for (i, w) in line.words.iter().enumerate() {
            let (key, long) = (word_key(w), w.text.chars().filter(|c| c.is_alphanumeric()).count());
            let last = out.last().map_or(f64::NEG_INFINITY, |l| l.at);
            if w.start - last < apart || (long < 4 && w.end - w.start < 0.5) || part.acts.iter().any(|a| a.0 == i) || rand01(seed ^ key, 11) > 0.7 {
                continue;
            }
            let what = if chorus && rand01(seed ^ key, 12) < 0.7 { kinds[2] } else { kinds[(mix64(seed ^ key) % 2) as usize] };
            out.push(Lit { at: w.start, what, key, big: if chorus { 1.25 } else { 1.0 } });
        }
    }
    out
}

impl Builder<'_, '_> {
    /// A dot `r` wide at `at` on the screen.
    pub(super) fn bit(&mut self, at: (f32, f32), r: f32, color: Rgba) {
        self.put(Shape::Dot, Transform::from_translate(at.0, at.1).pre_scale(r, r), color);
    }

    fn put(&mut self, kind: Shape, ts: Transform, color: Rgba) {
        if color.a <= 0.004 {
            return;
        }
        let Some(path) = shape(kind) else { return };
        self.push(Item::Shape { path, ts: ts.post_translate(self.drift.0, self.drift.1), color, shadow: None, gradient: None, glow: None, stroke: None });
    }

    /// `what`, `tau` seconds after it went off at `x`, `y`, for words `z` large.
    pub(super) fn spark(&mut self, what: Spark, key: u64, tau: f32, (x, y): (f32, f32), z: f32, alpha: f32) {
        let r = |salt: u64, i: usize| rand01(key ^ (salt * 977), i as u64);
        let tints = self.ctx.theme.tints;
        let color = |i: usize| tints[(i + (key % 4) as usize) % 4];
        let at = |dx: f32, dy: f32| Transform::from_translate(x + dx * z, y + dy * z);
        match what {
            Spark::Rings => {
                for i in 0..4 {
                    let p = clamp01f((tau - 0.09 * i as f32) / 0.95);
                    if p > 0.0 && p < 1.0 {
                        let far = 0.6 + 2.5 * ease_out_cubic(p);
                        let ts = at(0.0, 0.0).pre_rotate(-14.0 + 9.0 * i as f32 + 10.0 * p).pre_scale(far, far * 0.48);
                        self.put(Shape::Band, ts, color(i).with_alpha(alpha * 0.95 * (1.0 - p).powf(1.3)));
                    }
                }
            }
            Spark::Circles => {
                for i in 0..4 {
                    let p = clamp01f((tau - 0.12 * i as f32) / 1.3);
                    if p > 0.0 && p < 1.0 {
                        let far = (0.5 + 1.0 * r(1, i)) * ease_out_expo(p) * 1.35;
                        let ts = at((r(2, i) - 0.5) * 4.6, (r(3, i) - 0.5) * 1.7 - 0.2 * p).pre_scale(far, far);
                        self.put(Shape::Dot, ts, color(i).with_alpha(alpha * 0.34 * (1.0 - p)));
                        self.put(Shape::Ring, ts.pre_scale(1.0 + 0.3 * p, 1.0 + 0.3 * p), color(i).with_alpha(alpha * 0.7 * (1.0 - p)));
                    }
                }
            }
            Spark::Confetti => {
                // Shot up from both sides, and down it comes, turning over.
                for i in 0..34 {
                    let side = if i % 2 == 0 { -1.0f32 } else { 1.0 };
                    let t = tau - 0.12 * r(1, i);
                    let p = clamp01f(t / 1.75);
                    if t <= 0.0 || p >= 1.0 {
                        continue;
                    }
                    // The air slows it down.
                    let air = (1.0 - (-2.6 * t).exp()) / 2.6;
                    let (dx, dy) = (side * (1.9 - (1.5 + 5.6 * r(2, i)) * air) + 0.12 * (t * 7.0 + i as f32).sin(), 0.7 - (3.5 + 6.5 * r(3, i)) * air + 0.85 * t * t);
                    let flip = (t * (6.0 + 8.0 * r(4, i)) + i as f32).cos();
                    let ts = at(dx, dy).pre_rotate(r(5, i) * 360.0 + t * 200.0 * side).pre_scale(0.075 + 0.05 * r(6, i), 0.13 * flip.abs().max(0.12));
                    let c = color(i).lerp(Rgba::new(1.0, 1.0, 1.0, 1.0), if flip > 0.6 { 0.25 } else { 0.0 });
                    self.put(if i % 5 == 0 { Shape::Dot } else { Shape::Square }, if i % 5 == 0 { ts.pre_scale(0.5, 0.5) } else { ts }, c.with_alpha(alpha * clamp01f((1.0 - p) * 4.0)));
                }
            }
            Spark::Streaks => {
                for i in 0..26 {
                    let p = clamp01f(tau / (0.5 + 0.5 * r(1, i)));
                    if p < 1.0 {
                        let (turn, far) = (360.0 * (i as f32 + r(2, i)) / 26.0, 0.7 + (1.2 + 2.2 * r(3, i)) * ease_out_expo(p));
                        let ts = at(0.0, 0.0).pre_scale(1.5, 0.8).pre_rotate(turn).pre_translate(far, 0.0).pre_scale(0.75 * (1.0 - p) * (0.4 + r(4, i)), 0.055);
                        self.put(Shape::Streak, ts, color(i).with_alpha(alpha * (1.0 - p * p)));
                    }
                }
            }
            Spark::Bubbles => {
                for i in 0..16 {
                    let t = tau - 0.45 * r(1, i);
                    let p = clamp01f(t / 1.4);
                    if t <= 0.0 || p >= 1.0 {
                        continue;
                    }
                    let size = lerp(0.07, 0.3, r(2, i) * r(2, i)) * ease_out_back(clamp01f(t / 0.35)).max(0.0);
                    // They burst in the end.
                    let end = clamp01f((p - 0.86) / 0.14);
                    let ts = at((r(3, i) - 0.5) * 6.0 + 0.16 * (t * 4.0 + i as f32).sin(), 0.95 - (1.4 + 1.3 * r(4, i)) * t).pre_scale(size * (1.0 + 0.5 * end), size * (1.0 + 0.5 * end));
                    let seen = alpha * (1.0 - end);
                    self.put(Shape::Dot, ts, color(i).with_alpha(seen * 0.18));
                    self.put(Shape::Band, ts, color(i).with_alpha(seen * 0.85));
                    self.put(Shape::Dot, ts.pre_translate(-0.36, -0.38).pre_scale(0.17, 0.17), Rgba::new(1.0, 1.0, 1.0, seen * 0.75));
                }
            }
            Spark::Dust => {
                for i in 0..54 {
                    let p = clamp01f(tau / (0.9 + 0.8 * r(1, i)));
                    if p < 1.0 {
                        let (turn, far) = (r(2, i) * TAU, (0.5 + 2.4 * r(3, i).sqrt()) * ease_out_expo(p) + 0.3 * p);
                        let size = lerp(0.018, 0.06, r(4, i)) * (1.0 - 0.5 * p);
                        let twinkle = 0.65 + 0.35 * (tau * 11.0 + i as f32 * 2.0).sin();
                        self.put(Shape::Dot, at(turn.cos() * far * 1.5, turn.sin() * far * 0.75 - 0.25 * p * p).pre_scale(size, size), color(i).with_alpha(alpha * twinkle * (1.0 - p)));
                    }
                }
            }
            Spark::Stars => {
                for i in 0..12 {
                    let p = clamp01f((tau - 0.1 * r(1, i)) / 1.2);
                    if p > 0.0 && p < 1.0 {
                        let (turn, far) = (TAU * (i as f32 + 0.7 * r(2, i)) / 12.0, 0.8 + (1.0 + 1.5 * r(3, i)) * ease_out_cubic(p));
                        let size = lerp(0.09, 0.24, r(4, i)) * (PI * p.powf(0.6)).sin();
                        self.put(Shape::Star, at(turn.cos() * far * 1.4, turn.sin() * far * 0.7 + 0.5 * p * p).pre_rotate(260.0 * p * if i % 2 == 0 { 1.0 } else { -1.0 }).pre_scale(size, size), color(i).with_alpha(alpha));
                    }
                }
            }
            Spark::Whirl => {
                for i in 0..42 {
                    let k = i as f32 / 42.0;
                    let p = clamp01f((tau - 0.35 * k) / 1.2);
                    if p > 0.0 && p < 1.0 {
                        let (turn, far) = ((i % 3) as f32 * TAU / 3.0 + 5.2 * ease_out_cubic(p) + 1.6 * k, 0.3 + 2.4 * ease_out_cubic(p));
                        let size = lerp(0.075, 0.025, k) * (1.0 - 0.4 * p);
                        self.put(Shape::Dot, at(turn.cos() * far * 1.45, turn.sin() * far * 0.72).pre_scale(size, size), color(i % 3).with_alpha(alpha * (1.0 - p) * clamp01f(p * 8.0)));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_comes_up_and_no_song_has_one_twice() {
        let mut seen = std::collections::HashSet::new();
        for seed in 0..100 {
            let k = kinds(seed);
            assert!(k[0] != k[1] && k[1] != k[2] && k[0] != k[2]);
            seen.extend(k);
        }
        assert_eq!(seen.len(), ALL.len());
    }
}
