//! Words that act out what they say: "düştü" spills its letters on the floor, "yağmur" drips, the
//! wind blows "rüzgar" about, "kırıldı" cracks, "unut" is wiped out letter by letter, "yalnız" is
//! left tiny on its own, and "dön" turns around. They do so in every style: what a style would
//! have drawn goes through here, one letter at a time, from the moment the word is sung.

use std::f32::consts::TAU;
use std::sync::Arc;

use crate::lyricwall::fx::Effect;
use crate::lyricwall::geom::{PathBuilder, Transform};
use crate::lyricwall::lyrics::Word;

use super::stunts::Stunt;
use super::{Builder, Ctx, Gradient, Item, WordSpec, clamp01f, ease_in_out, ease_out_bounce, ease_out_cubic, ease_out_expo, lerp, rand01, stroke_fill, word_key};

/// A word that acts, some time after it's sung.
#[derive(Clone, Copy)]
pub(crate) struct Act {
    pub effect: Effect,
    /// Seconds since it began, and how long it's sung for.
    pub tau: f32,
    dur: f32,
    pub key: u64,
}

impl Act {
    /// Whether its letters go each their own way.
    pub fn parts(&self) -> bool {
        matches!(self.effect, Effect::Spill | Effect::Drip | Effect::Blow | Effect::Crack | Effect::Forget) || self.stunt().is_some_and(Stunt::parts)
    }

    pub fn stunt(&self) -> Option<Stunt> {
        if let Effect::Stunt(st) = self.effect { Some(st) } else { None }
    }

    /// What it does to the word as a whole.
    pub fn pose(&self, s: &mut WordSpec, ctx: &Ctx) {
        match self.effect {
            Effect::Stunt(st) => st.pose(self, s, ctx),
            Effect::Alone => s.size *= lerp(1.0, 0.34, self.shrunk()),
            Effect::Turn => {
                let q = ease_in_out(clamp01f(self.tau / self.dur.clamp(0.9, 1.8)));
                s.rot += 360.0 * q * if self.key % 2 == 0 { 1.0 } else { -1.0 };
            }
            _ => {}
        }
    }

    fn shrunk(&self) -> f32 {
        ease_in_out(clamp01f(self.tau / 1.1))
    }
}

/// Moves what's drawn by `ts`, `dx`, `dy` on the screen.
fn moved(ts: Transform, dx: f32, dy: f32) -> Transform {
    ts.post_translate(dx, dy)
}

/// Makes an item of a letter's fainter.
pub(super) fn fade(item: &mut Item, k: f32) {
    let Item::Shape { color, shadow, gradient, glow, stroke, .. } = item else { return };
    if k >= 0.999 {
        return;
    }
    *color = color.mul_alpha(k);
    if let Some(s) = shadow {
        s.0 = s.0.mul_alpha(k);
    }
    if let Some(s) = glow {
        s.0 = s.0.mul_alpha(k);
    }
    if let Some(s) = stroke {
        s.0 = s.0.mul_alpha(k);
    }
    if let Some(g) = gradient {
        *g = Arc::new(Gradient { stops: g.stops.iter().map(|(at, c)| (*at, c.mul_alpha(k))).collect(), p0: g.p0, p1: g.p1, repeat: g.repeat });
    }
}

/// How high the crack through a word runs at `x`, from the middle of its letters: a jagged line.
fn crack(key: u64, x: f32) -> f32 {
    const STEP: f32 = 0.24;
    let at = |i: f32| (rand01(key, (i as i64 + 500) as u64) - 0.5) * 0.42;
    let i = (x / STEP).floor();
    lerp(at(i), at(i + 1.0), x / STEP - i)
}

impl<'a> Builder<'a, '_> {
    /// What the word `text` acts out now. It's told by where its text is, so that a style need
    /// not know: a line may have the same word twice, and only one of them is being sung.
    pub(super) fn act(&self, text: &str) -> Option<Act> {
        let (w, effect) = self.acts.iter().find(|(w, _)| std::ptr::eq(w.text.as_str(), text))?;
        let tau = (self.ctx.t - w.start) as f32;
        (tau >= 0.0).then_some(Act { effect: *effect, tau, dur: (w.end - w.start) as f32, key: word_key(w) })
    }

    /// How much is seen of the word `text` while another has just been left alone.
    pub(super) fn hushed(&self, text: &str) -> f32 {
        let alone = |(w, e): &&(&'a Word, Effect)| *e == Effect::Alone && w.start <= self.ctx.t;
        let Some((w, _)) = self.acts.iter().rev().find(alone).filter(|(w, _)| !std::ptr::eq(w.text.as_str(), text)) else { return 1.0 };
        let back = clamp01f((self.ctx.t - w.end - 0.3) as f32 / 0.6);
        self.act(&w.text).map_or(1.0, |a| 1.0 - 0.9 * a.shrunk() * (1.0 - back))
    }

    /// Draws `item`, the letter `i` of the `n` of a word that acts, whose middle is `cx` from the
    /// word's.
    pub(super) fn act_letter(&mut self, act: &Act, mut item: Item, i: usize, n: usize, cx: f32) {
        if let Some(st) = act.stunt() {
            return self.stunt_letter(st, act, item, i, n, cx);
        }
        let Item::Shape { ts, .. } = &mut item else { return self.push(item) };
        let Some((angle, _, sx, sy)) = ts.parts() else { return };
        let (size, k, wall) = (sy.abs(), i as u64, self.ctx.wall);
        let r = |salt: u64| rand01(act.key ^ salt, k);
        match act.effect {
            Effect::Spill => {
                let wait = (act.dur * 0.6).min(0.32) + r(1) * 0.28;
                let q = clamp01f((act.tau - wait) / 0.75);
                if q > 0.0 {
                    let (w, h) = (self.ctx.w, self.ctx.h);
                    // On the floor they're as large as each other, wherever the word goes on to.
                    let own = self.ctx.base * 0.85;
                    let heap = (rand01(act.key, 77) - 0.5) * w * 0.24;
                    let x = self.ctx.anchor.0 + heap + ((i as f32 - (n as f32 - 1.0) / 2.0) * 0.5 + (r(2) - 0.5) * 0.5) * own;
                    let y = h * 0.975 - own * if i % 3 == 1 { 0.78 } else { 0.33 };
                    let turn = angle + ease_out_cubic(q) * (r(3) - 0.5) * 240.0;
                    let grown = lerp(1.0, own / size, q);
                    *ts = Transform::from_translate(lerp(ts.tx, x.clamp(own, (w - own).max(own)), ease_out_cubic(q)), lerp(ts.ty, y, ease_out_bounce(q)))
                        .pre_rotate(turn)
                        .pre_scale(sx * grown, sy * grown);
                }
            }
            Effect::Blow => {
                // Gusts that come and go, and run through the word from its first letter on.
                let at = wall * 1.5 - i as f64 * 0.16 + act.key as f64 % 7.0;
                let gust = (0.5 + 0.5 * at.sin() as f32).powi(2) * clamp01f(act.tau / 0.4);
                let flap = |speed: f64, off: f32| (wall * speed - i as f64 * 0.7 + off as f64).sin() as f32;
                let lift = i as f32 / n.max(1) as f32;
                let (dx, dy) = (gust * (0.1 + 0.34 * lift) + flap(7.0, 0.0) * 0.02, (flap(5.6, 1.0) * 0.12 - 0.1 * lift) * gust);
                *ts = moved(*ts, dx * size, dy * size).pre_rotate(gust * (flap(6.4, 2.0) * 13.0 + 9.0)).pre_concat(Transform::from_row(1.0, 0.0, -0.3 * gust, 1.0, 0.0, 0.0));
            }
            Effect::Forget => {
                // Which one goes next is anyone's guess.
                let order = (0..n as u64).filter(|j| (rand01(act.key ^ 4, *j), *j) < (r(4), k)).count() as f32;
                let wait = (act.dur * 0.7).clamp(0.3, 0.9) + order * (1.3 / n.max(1) as f32).min(0.16);
                let q = clamp01f((act.tau - wait) / 0.32);
                *ts = ts.pre_translate(q * 0.16, -q * 0.03).pre_scale(1.0 + 0.35 * q, 1.0 - 0.12 * q);
                fade(&mut item, 1.0 - 0.94 * q);
            }
            Effect::Crack => return self.crack_letter(act, item, i, cx, size),
            Effect::Drip => {
                let from = *ts;
                self.push(item);
                return self.drip(act, from, i);
            }
            _ => {}
        }
        self.push(item);
    }

    /// The letter in two pieces, along the crack through the whole word.
    fn crack_letter(&mut self, act: &Act, item: Item, i: usize, cx: f32, size: f32) {
        let since = act.tau - (act.dur * 0.35).min(0.2);
        if since <= 0.0 {
            return self.push(item);
        }
        let Item::Shape { path, ts, color, shadow, gradient, glow, stroke } = item else { return };
        // It snaps, and the pieces drift apart.
        let open = 0.4 * ease_out_expo(clamp01f(since / 0.18)) + 0.6 * ease_out_cubic(clamp01f(since / 2.2));
        for (half, side) in [(0u64, -1.0f32), (1, 1.0)] {
            // From a letter's edge to the other, and well past them.
            let mut around: Vec<(f32, f32)> = (-5..=5).map(|j| j as f32 * 0.24).map(|x| (x, crack(act.key, cx + x))).collect();
            around.push((1.2, side * 2.0));
            around.push((-1.2, side * 2.0));
            let piece = path.cut(&around);
            let r = |salt: u64| rand01(act.key ^ salt, i as u64 * 2 + half) - 0.5;
            let (dx, dy) = ((cx * 0.05 + r(5) * 0.1) * open, (side * 0.055 + r(6) * 0.05 + if half == 1 { 0.05 * open } else { 0.0 }) * open);
            let ts = moved(ts, dx * size, dy * size).pre_translate(0.0, side * 0.2).pre_rotate(r(7) * 22.0 * open).pre_translate(0.0, -side * 0.2);
            self.push(Item::Shape { path: Arc::new(piece), ts, color, shadow, gradient: gradient.clone(), glow, stroke });
        }
    }

    /// Drops that gather under a letter and let go of it.
    fn drip(&mut self, act: &Act, letter: Transform, i: usize) {
        for lane in 0..2u64 {
            let r = |salt: u64| rand01(act.key ^ salt, i as u64 * 2 + lane);
            let every = 1.1 + r(8);
            let k = ((act.tau / every) - r(9) * 0.9).max(-1.0);
            if k < 0.0 {
                continue;
            }
            let k = k.fract();
            let (gather, fall) = (clamp01f(k / 0.35), clamp01f((k - 0.35) / 0.65));
            let (at, y) = ((r(10) - 0.5) * 0.4, 0.4 + 0.06 * gather + 3.2 * fall * fall);
            let Some(path) = drop_path() else { return };
            let color = self.ctx.theme.active.with_alpha(self.opacity() * 0.85 * (1.0 - fall.powi(3)) * clamp01f(gather * 2.0));
            let big = 0.17 * ease_out_cubic(gather) * (0.75 + 0.5 * r(11));
            let ts = letter.pre_translate(at, y).pre_scale(big, big * (1.0 + 0.5 * fall));
            self.push(Item::Shape { path: Arc::new(path), ts, color, shadow: None, gradient: None, glow: None, stroke: None });
        }
    }

    /// What's drawn once for the whole word: the wind around "rüzgar". `wide` and `size` are its
    /// own, in pixels.
    pub(super) fn act_around(&mut self, act: &Act, s: &WordSpec, wide: f32) {
        if act.effect != Effect::Blow {
            return;
        }
        let there = clamp01f(act.tau / 0.5) * s.color.a;
        for lane in 0..3u64 {
            let k = (self.ctx.wall as f32 * (0.36 + 0.08 * lane as f32) + rand01(act.key, lane)).fract();
            let Some(path) = gust_path(lane) else { return };
            let (x, y) = (s.cx + (k - 0.5) * (wide + s.size * 2.2), s.cy + (lane as f32 - 1.0) * s.size * 0.52);
            let color = self.ctx.theme.passive.with_alpha(there * 0.5 * (k * TAU / 2.0).sin());
            let ts = Transform::from_translate(x + self.drift.0, y + self.drift.1).pre_scale(s.size, s.size);
            self.shape(path, ts, color);
        }
    }
}

/// A drop, one high, hanging from the point its tip is at.
pub(super) fn drop_path() -> Option<crate::lyricwall::geom::Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(0.0, -0.5);
    pb.cubic_to(0.1, -0.15, 0.36, 0.0, 0.36, 0.26);
    pb.cubic_to(0.36, 0.72, -0.36, 0.72, -0.36, 0.26);
    pb.cubic_to(-0.36, 0.0, -0.1, -0.15, 0.0, -0.5);
    pb.close();
    pb.finish()
}

/// A streak of wind, some of them ending in a curl.
fn gust_path(lane: u64) -> Option<crate::lyricwall::geom::Path> {
    let mut pb = PathBuilder::new();
    let long = 0.5 + 0.18 * lane as f32;
    pb.move_to(-long, 0.0);
    pb.cubic_to(-long * 0.3, -0.07, long * 0.2, 0.07, long * 0.6, 0.0);
    if lane != 1 {
        pb.cubic_to(long * 0.6 + 0.24, -0.05, long * 0.6 + 0.16, -0.27, long * 0.6, -0.2);
        pb.cubic_to(long * 0.6 - 0.08, -0.16, long * 0.6 - 0.02, -0.08, long * 0.6 + 0.05, -0.11);
    }
    pb.finish().and_then(|p| stroke_fill(p, 0.035))
}
