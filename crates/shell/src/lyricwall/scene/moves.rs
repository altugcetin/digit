//! Digit's styles in which a line is on the move for as long as it's sung: a camera that goes from
//! word to word, a tunnel they come out of, a ribbon they're carried along on, and words that are
//! made of dust and go back to it.

use std::f32::consts::TAU;

use crate::lyricwall::lyrics::{Line, Word};

use super::presets::Preset;
use super::wheel::filling;
use super::{
    Builder, Pose, WordSpec, clamp01, clamp01f, ease_in_out, ease_out_back, ease_out_cubic, ease_out_quart, exit_alpha, held_stretch, lerp, rand01, repeat_tilt, word_key,
};

/// How far it has got from the word before to `w`, for as long as that's sung, within reason.
pub(super) fn step(w: &Word, t: f64) -> f32 {
    ease_in_out(clamp01((t - w.start) / (w.end - w.start).clamp(0.26, 0.6)))
}

/// A word somewhere on the wall the camera goes along.
struct Place {
    x: f32,
    y: f32,
    /// In degrees, and the size of its letters.
    angle: f32,
    size: f32,
}

/// Where words so `wide` (in ems) are on the wall: next to the one before, under it, or round a
/// corner. The corners turn one way and then the other, so that it never comes back to where it was.
fn wall(wide: &[f32], seed: u64) -> Vec<Place> {
    let mut out: Vec<Place> = Vec::with_capacity(wide.len());
    // Where the word before ends, and which way it runs.
    let (mut end, mut angle, mut turned) = ((0.0f32, 0.0f32), 0.0f32, false);
    for (i, w) in wide.iter().enumerate() {
        let r = |salt: u64| rand01(seed ^ salt, i as u64);
        // Short words may be large.
        let size = lerp(0.8, if *w < 2.6 { 1.75 } else { 1.15 }, r(1));
        let way = |a: f32| (a.to_radians().cos(), a.to_radians().sin());
        if let Some(last) = out.last() {
            let (u, before) = (way(angle), last.size);
            // From the end of the last word: along it, and down from it.
            let go = |along: f32, down: f32| (end.0 + u.0 * along - u.1 * down, end.1 + u.1 * along + u.0 * down);
            if r(2) < 0.3 {
                let next = if turned { angle - 90.0 } else { angle + 90.0 };
                (end, turned) = (if turned { go(0.52 * size, -0.1 * before) } else { go(0.55 * size, 0.2 * before) }, !turned);
                angle = next;
            } else if r(3) < 0.45 {
                end = go(-wide[i - 1] * before * 0.8, (before + size) * 0.52);
            } else {
                end = go(0.34 * before.max(size), 0.0);
            }
        }
        let (u, long) = (way(angle), w * size);
        out.push(Place { x: end.0 + u.0 * long / 2.0, y: end.1 + u.1 * long / 2.0, angle, size });
        end = (end.0 + u.0 * long, end.1 + u.1 * long);
    }
    out
}

impl Builder<'_, '_> {
    // -----------------------------------------------------------------------
    // Camera: the words are all over a wall, and it goes from one to the next.

    pub(super) fn camera(&mut self, pr: &Preset, line: &Line, seed: u64, exit: f32) {
        let (t, words) = (self.ctx.t, &line.words);
        let Some(a) = words.iter().rposition(|w| w.start <= t) else { return };
        let alpha = exit_alpha(exit) * self.opacity();
        let wide: Vec<f32> = words.iter().map(|w| self.measure(&w.text, pr.weight, 1.0).max(0.3)).collect();
        let places = wall(&wide, seed);
        // As close as shows the word large, but whole.
        let near = |i: usize| (self.ctx.base * 2.0 * pr.size).min(self.ctx.w * 0.74 / wide[i]) / places[i].size;
        let tau = (t - words[0].start) as f32;
        let come = ease_out_cubic(clamp01f(tau / 0.5));
        let (mut x, mut y, mut turn, mut zoom) = (places[0].x - (1.0 - come) * 3.0, places[0].y, places[0].angle, near(0).ln());
        for i in 1..=a {
            let q = step(&words[i], t);
            x += q * (places[i].x - places[i - 1].x);
            y += q * (places[i].y - places[i - 1].y);
            turn += q * (places[i].angle - places[i - 1].angle);
            // On the way it draws back, to come close again.
            zoom += q * (near(i).ln() - near(i - 1).ln()) - 0.62 * (q * std::f32::consts::PI).sin();
        }
        // It never quite stands still.
        let since = clamp01f((t - words[a].start) as f32 / 2.5);
        let zoom = zoom.exp() * (0.96 + 0.13 * since);
        turn += 3.0 * (tau * 0.7 + rand01(seed, 9) * TAU).sin();
        let (sin, cos) = (-turn).to_radians().sin_cos();
        for (i, w) in words.iter().enumerate().take(a + 1).skip(a.saturating_sub(6)) {
            let p = &places[i];
            let (dx, dy) = ((p.x - x) * zoom, (p.y - y) * zoom);
            let gone = (i + 1..=a).map(|k| step(&words[k], t)).sum::<f32>();
            let q = clamp01((t - w.start) / 0.3);
            let e = ease_out_back(q).max(0.0);
            let color = self.ctx.theme.active.lerp(self.ctx.theme.passive, gone);
            let (sx, sy) = (dx * cos - dy * sin, dx * sin + dy * cos);
            // Those past the edges fade out there.
            let inside = clamp01f((0.62 - (sx / self.ctx.w).abs().max((sy / self.ctx.h).abs())) / 0.2);
            let seen = alpha * clamp01f(q * 4.0) * (1.0 - gone / 6.5).max(0.0).powf(1.4) * if i < a { inside } else { 1.0 };
            let mut spec = WordSpec::new(&w.text, pr.weight, p.size * zoom * lerp(0.55, 1.0, e), self.ctx.anchor.0 + sx, self.ctx.anchor.1 + sy, color.with_alpha(seen));
            spec.rot = p.angle - turn + repeat_tilt(w, t);
            spec.clamp = false;
            spec.sing = filling(w, self.ctx.t_sing);
            self.word(spec);
        }
    }

    // -----------------------------------------------------------------------
    // Tunnel: each word comes from far away, and goes by.

    pub(super) fn tunnel(&mut self, pr: &Preset, line: &Line, seed: u64, exit: f32) {
        let (t, words) = (self.ctx.t, &line.words);
        let Some(a) = words.iter().rposition(|w| w.start <= t) else { return };
        let alpha = exit_alpha(exit) * self.opacity();
        for (i, w) in words.iter().enumerate().take(a + 1).skip(a.saturating_sub(2)) {
            let tau = (t - w.start) as f32;
            let come = ease_out_quart(clamp01f(tau / 0.42));
            let by = (i + 1..=a).map(|k| step(&words[k], t)).sum::<f32>();
            // It comes on slowly while it's sung, and is past at once when the next one is.
            let near = 0.16 * clamp01f(tau / 2.0) + 1.25 * by;
            let seen = alpha * clamp01f(come * 2.0) * (1.0 - by).max(0.0).powf(1.3);
            if seen <= 0.004 {
                continue;
            }
            let adv = self.measure(&w.text, pr.weight, 1.0) * held_stretch(w, self.ctx.t_sing);
            let size = (self.ctx.base * 2.0 * pr.size).min(self.ctx.w * 0.72 / adv.max(0.1));
            let k = lerp(0.06, 1.0, come) * near.exp2();
            // Each from another side, and past on that side.
            let side = (rand01(seed, i as u64) * TAU).sin_cos();
            let off = self.ctx.base * (1.5 * (1.0 - come) + 2.6 * by);
            let mut spec = WordSpec::new(&w.text, pr.weight, size * k, self.ctx.anchor.0 + side.1 * off * 1.7, self.ctx.anchor.1 + side.0 * off, self.ctx.theme.active.with_alpha(seen));
            spec.rot = (rand01(seed, i as u64 + 70) - 0.5) * (34.0 * (1.0 - come) - 26.0 * by) + repeat_tilt(w, t);
            spec.clamp = false;
            spec.stretch = held_stretch(w, self.ctx.t_sing);
            spec.sing = filling(w, self.ctx.t_sing);
            spec.ghosts = (come < 0.9).then(|| (0.0, 0.16 * (1.0 - come), 2));
            self.word(spec);
        }
    }

    // -----------------------------------------------------------------------
    // Ribbon: the line comes in from the right and is carried off to the left, up and down waves.

    pub(super) fn ribbon(&mut self, pr: &Preset, line: &Line, seed: u64, exit: f32) {
        let (t, words) = (self.ctx.t, &line.words);
        let Some(a) = words.iter().rposition(|w| w.start <= t) else { return };
        let alpha = exit_alpha(exit) * self.opacity();
        let wide: Vec<f32> = words.iter().map(|w| self.measure(&w.text, pr.weight, 1.0)).collect();
        let size = (self.ctx.base * 1.55 * pr.size).min(self.ctx.w * 0.7 / wide.iter().copied().fold(0.1, f32::max));
        let mut at = Vec::with_capacity(words.len());
        let mut x = 0.0;
        for w in &wide {
            at.push(x + w / 2.0);
            x += w + 0.42;
        }
        let tau = (t - words[0].start) as f32;
        let mut cam = at[0] - (1.0 - ease_out_cubic(clamp01f(tau / 0.55))) * 4.0;
        for i in 1..=a {
            cam += step(&words[i], t) * (at[i] - at[i - 1]);
        }
        // Even while a word is held, it goes on.
        cam += 0.5 * clamp01f((t - words[a].start) as f32 / 2.0) - 0.1;
        let (long, high) = (1.05, 0.34 + 0.2 * rand01(seed, 3));
        let phase = self.ctx.wall as f32 * 1.7 % TAU;
        let edge = self.ctx.w / 2.0 / size;
        for (i, w) in words.iter().enumerate().take(a + 1) {
            let mid = at[i] - cam;
            if mid + wide[i] / 2.0 < -edge {
                continue;
            }
            let q = clamp01((t - w.start) / 0.32);
            let gone = (i + 1..=a).map(|k| step(&words[k], t)).sum::<f32>().min(1.0);
            let color = self.ctx.theme.active.lerp(self.ctx.theme.passive, gone);
            let mut spec = WordSpec::new(&w.text, pr.weight, size, self.ctx.anchor.0 + mid * size, self.ctx.anchor.1, color.with_alpha(alpha * lerp(1.0, 0.75, gone)));
            spec.clamp = false;
            spec.sing = filling(w, self.ctx.t_sing);
            let pose = |k: usize, n: usize, cx: f32| {
                let x = mid + cx;
                let own = clamp01f(q * 2.2 - k as f32 / n.max(1) as f32 * 1.2);
                let e = ease_out_back(own).max(0.0);
                let mut p = Pose::REST;
                p.dy = high * (x * long + phase).sin() + (1.0 - e) * 0.9;
                p.rot = (high * long * (x * long + phase).cos()).atan().to_degrees();
                p.dx = (1.0 - e) * 0.8;
                // It fades out toward the left end.
                p.alpha = clamp01f(own * 3.0) * clamp01f((x + edge) / (edge * 0.35));
                p
            };
            self.letters(spec, &pose);
        }
    }

    // -----------------------------------------------------------------------
    // Dust: it gathers to make a word, and is blown off when the next one comes.

    pub(super) fn dust_words(&mut self, pr: &Preset, line: &Line, exit: f32) {
        let (t, words) = (self.ctx.t, &line.words);
        let Some(a) = words.iter().rposition(|w| w.start <= t) else { return };
        let alpha = exit_alpha(exit) * self.opacity();
        for i in a.saturating_sub(1)..=a {
            let w = &words[i];
            let (tau, after) = ((t - w.start) as f32, words.get(i + 1).filter(|_| i < a).map_or(0.0, |n| (t - n.start) as f32));
            if after > 0.7 {
                continue;
            }
            let adv = self.measure(&w.text, pr.weight, 1.0);
            let size = (self.ctx.base * 2.1 * pr.size).min(self.ctx.w * 0.8 / adv.max(0.1));
            // Slowly on to the left, as all of these are.
            let (x, y) = (self.ctx.anchor.0 + size * (0.12 - 0.2 * tau.min(3.0)), self.ctx.anchor.1);
            let there = clamp01f((tau - 0.16) / 0.26) * (1.0 - clamp01f(after / 0.14));
            let mut spec = WordSpec::new(&w.text, pr.weight, size, x, y, self.ctx.theme.active.with_alpha(alpha * there));
            spec.clamp = false;
            spec.sing = filling(w, self.ctx.t_sing);
            self.word(spec);
            // Once it's a word, its dust isn't seen.
            let (come, go) = (clamp01f(tau / 0.42), clamp01f(after / 0.7));
            if come >= 1.0 && go <= 0.0 {
                continue;
            }
            let key = word_key(w);
            let dots = self.fonts.dots(&w.text, pr.weight);
            for (k, (dx, dy)) in dots.iter().enumerate() {
                let r = |salt: u64| rand01(key ^ salt, k as u64);
                let own = ease_out_cubic(clamp01f(come * 1.35 - 0.35 * r(1)));
                // The left of it goes first.
                let off = clamp01f(go * 1.6 - 0.6 * ((dx / adv.max(0.1)) + 0.5));
                let (from, turn) = ((1.0 - own) * (1.2 + 3.4 * r(2)), r(3) * TAU + 2.2 * (1.0 - own));
                let at = (dx + from * turn.cos() - ease_out_cubic(off) * (0.8 + 2.6 * r(4)), dy + from * turn.sin() * 0.7 - off * (0.9 * r(5) - 0.25) + 0.1 * off * (off * 9.0 + k as f32).sin());
                let color = self.ctx.theme.tints[k % 4].lerp(self.ctx.theme.active, if go > 0.0 { 1.0 - off } else { own * own });
                let seen = alpha * clamp01f(come * 4.0) * (1.0 - off).powf(1.2) * if go > 0.0 { 1.0 } else { 1.0 - there };
                self.bit((x + at.0 * size, y + at.1 * size), size * lerp(0.022, 0.05, r(6)), color.with_alpha(seen));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_on_the_wall_keep_clear_of_the_one_before() {
        let wide = [1.2, 3.4, 0.6, 2.2, 5.0, 1.0, 2.8, 0.5, 4.1, 1.9];
        for seed in 0..200 {
            let places = wall(&wide, seed);
            // How far each reaches to every side of its middle.
            let half = |i: usize| {
                let (long, high) = (wide[i] * places[i].size / 2.0, places[i].size * 0.36);
                if (places[i].angle / 90.0).round() as i32 % 2 == 0 { (long, high) } else { (high, long) }
            };
            for i in 1..wide.len() {
                let (a, b, p, q) = (half(i - 1), half(i), &places[i - 1], &places[i]);
                let (x, y) = ((p.x - q.x).abs() - a.0 - b.0, (p.y - q.y).abs() - a.1 - b.1);
                assert!(x.max(y) > -0.02, "seed {seed}, word {i}: {x} {y}");
                assert!(places[i].angle.abs() < 91.0);
            }
        }
    }
}
