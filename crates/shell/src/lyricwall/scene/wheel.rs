//! Digit's styles in which the words come round one after the other, large while they're sung and
//! small before and after that: on a drum, through a lens, between their neighbors, turning round
//! a pole, and along a circle; and the one in which a word or two are as wide as the screen. Lines
//! in a row go on in the same one.

use crate::lyricwall::color::Rgba;
use crate::lyricwall::geom::Transform;
use crate::lyricwall::lyrics::{Line, Word};

use super::presets::{Layout, Preset};
use super::stunts::{Shape, shape};
use super::{
    Builder, Deco, Item, Pose, WordSpec, clamp01, clamp01f, ease_in_out, ease_out_back, ease_out_cubic, exit_alpha, lerp, rand01, repeat_tilt, sing, word_key,
};

/// A place on the way: how far down it is and how large, how high its letters are for that, and
/// how well it's seen.
type Slot = (f32, f32, f32, f32);

/// The places words go through: that of the one after the next, the next, the one being sung, and
/// three before it. All of it is in the size of a word being sung.
struct Wheel {
    slots: [Slot; 6],
    /// The longest a word takes to the next place, and how much of that is before it's sung.
    slow: f64,
    early: f32,
    /// How round it is: the words bend with it.
    round: f32,
    /// How far off the middle, how slanted and how turned those before and after are.
    aside: f32,
    slant: f32,
    turn: f32,
    /// Some of them have a label.
    labels: bool,
    /// Those it was behind are drawn too, as it goes.
    trail: usize,
}

const DRUM: Wheel = Wheel {
    slots: [(1.0, 0.5, 0.1, 0.0), (0.8, 0.72, 0.26, 0.0), (0.26, 1.0, 1.06, 1.0), (-0.62, 0.42, 0.74, 1.0), (-0.95, 0.27, 0.6, 0.85), (-1.1, 0.2, 0.2, 0.0)],
    slow: 0.36,
    early: 0.3,
    round: 1.0,
    aside: 0.0,
    slant: 0.0,
    turn: 0.0,
    labels: false,
    trail: 7,
};
const LENS: Wheel = Wheel {
    slots: [(0.86, 0.05, 1.0, 0.0), (0.66, 0.4, 1.0, 1.0), (0.0, 1.0, 1.0, 1.0), (-0.68, 0.16, 1.0, 1.0), (-0.82, 0.04, 1.0, 0.0), (-0.9, 0.02, 1.0, 0.0)],
    slow: 0.62,
    early: 0.55,
    round: 0.0,
    aside: 0.0,
    slant: 0.0,
    turn: 5.0,
    labels: false,
    trail: 0,
};
const TRIO: Wheel = Wheel {
    slots: [(1.1, 0.3, 1.0, 0.0), (0.76, 0.36, 1.0, 0.55), (0.0, 1.0, 1.0, 1.0), (-0.76, 0.36, 1.0, 0.55), (-1.1, 0.3, 1.0, 0.0), (-1.2, 0.3, 1.0, 0.0)],
    slow: 0.3,
    early: 0.45,
    round: 0.0,
    aside: 0.9,
    slant: 0.24,
    turn: 2.0,
    labels: true,
    trail: 3,
};

impl Wheel {
    /// The place `s` words after the one being sung, or before it.
    fn at(&self, s: f32) -> Slot {
        let x = (2.0 - s).clamp(0.0, 5.0);
        let i = (x as usize).min(4);
        let (a, b, k) = (self.slots[i], self.slots[i + 1], x - i as f32);
        (lerp(a.0, b.0, k), lerp(a.1, b.1, k), lerp(a.2, b.2, k), lerp(a.3, b.3, k))
    }
}

/// How far `w` has got to the middle at `t`, after `before`.
fn come(w: &Word, before: Option<&Word>, t: f64, slow: f64, early: f32) -> f32 {
    let gap = before.map_or(slow, |b| w.start - b.start);
    // In a slow song it doesn't jump there and wait.
    let long = (gap * 0.9).clamp(0.14, slow.max((gap * 0.45).min(0.6)));
    ease_in_out(clamp01((t - w.start + early as f64 * long) / long))
}

/// Which of the `words` is in the middle at `t`, and what's between two of them. It begins with
/// none, at -1.
fn turned(words: &[&Word], t: f64, slow: f64, early: f32) -> f32 {
    words.iter().enumerate().map(|(i, w)| come(w, i.checked_sub(1).map(|b| words[b]), t, slow, early)).sum::<f32>() - 1.0
}

/// What of a word is sung, when that takes long enough to see.
pub(super) fn filling(w: &Word, t: f64) -> Option<f32> {
    if w.end - w.start > 0.7 { sing(w, t) } else { None }
}

/// Whether a word is one of those that stand out.
fn strong(w: &Word) -> bool {
    w.end - w.start > 0.6 || (w.text.chars().filter(|c| c.is_alphanumeric()).count() >= 4 && rand01(word_key(w), 5) < 0.5)
}

impl Builder<'_, '_> {
    /// Words that come round, of the lines that go on in the same style and the one after them.
    pub(super) fn round(&mut self, pr: &Preset, words: &[&Word], exit: f32) {
        let first = words.first().map_or(0.0, |w| w.start);
        // Those that were to come before anything of this was there come in with it.
        let alpha = exit_alpha(exit) * self.opacity() * clamp01((self.ctx.t - first + 0.15) / 0.2);
        match pr.layout {
            Layout::Lens => self.wheel(pr, words, &LENS, alpha),
            Layout::Trio => self.wheel(pr, words, &TRIO, alpha),
            Layout::Torque => self.torque(pr, words, alpha),
            Layout::Orbit => self.orbit(pr, words, alpha),
            _ => self.wheel(pr, words, &DRUM, alpha),
        }
    }

    /// How large a word being sung is, in a style whose words are `high` of them high in all.
    fn large(&self, pr: &Preset, k: f32, high: f32) -> f32 {
        (self.ctx.base * k * pr.size).min(self.ctx.h * 0.86 / high)
    }

    fn wheel(&mut self, pr: &Preset, words: &[&Word], look: &Wheel, alpha: f32) {
        let t = self.ctx.t;
        let z = self.large(pr, 2.3, 2.5);
        let u = turned(words, t, look.slow, look.early);
        let near = (u.floor() as i32 - 2).max(0) as usize..((u.ceil() as i32 + 2).max(0) as usize).min(words.len());
        // Where it was a moment ago, the longest ago first.
        for k in (1..=look.trail).rev() {
            let was = turned(words, t - 0.014 * k as f64, look.slow, look.early);
            if u - was < 0.03 {
                continue;
            }
            let acts = std::mem::take(&mut self.acts);
            for i in near.clone() {
                self.on_wheel(pr, words[i], look, i as f32 - was, z, alpha * 0.26, true);
            }
            self.acts = acts;
        }
        for i in near {
            // What it does ends when it leaves the middle.
            let s = i as f32 - u;
            let acts = if s < -0.6 { std::mem::take(&mut self.acts) } else { Vec::new() };
            self.on_wheel(pr, words[i], look, s, z, alpha, false);
            if s < -0.6 {
                self.acts = acts;
            }
        }
    }

    /// A word `s` places from the middle.
    #[allow(clippy::too_many_arguments)]
    fn on_wheel(&mut self, pr: &Preset, w: &Word, look: &Wheel, s: f32, z: f32, alpha: f32, ghost: bool) {
        let (y, size, high, seen) = look.at(s);
        if seen * alpha <= 0.004 {
            return;
        }
        let (t, theme, key) = (self.ctx.t, self.ctx.theme, word_key(w));
        let adv = self.measure(&w.text, pr.weight, 1.0).max(0.1);
        let own = z.min(self.ctx.w * 0.84 / adv);
        let off = s.abs().min(1.0);
        // It comes closer for as long as it's there.
        let on = 1.0 + 0.05 * clamp01f((t - w.start) as f32 / 1.6) * (1.0 - off);
        let color = if look.labels || look.round > 0.0 { theme.active.lerp(theme.passive, off) } else { theme.active };
        let x = self.ctx.anchor.0 + look.aside * z * off * (rand01(key, 21) - 0.5) * 2.0;
        let mut spec = WordSpec::new(&w.text, pr.weight, own * size * on, x, self.ctx.anchor.1 + y * z, color.with_alpha(alpha * seen));
        spec.clamp = false;
        spec.fx = !ghost;
        spec.flat = ghost;
        spec.skew = look.slant * s.clamp(0.0, 1.0);
        spec.rot = look.turn * (rand01(key, 22) - 0.5) * 2.0 * (1.0 + off) + repeat_tilt(w, t) * (1.0 - off);
        if !ghost {
            spec.sing = filling(w, self.ctx.t_sing).filter(|_| s < 0.5);
            spec.icon = self.icon_for(&w.text).map(|i| (i, 1.0 - 0.3 * off));
        }
        if look.round == 0.0 {
            // Those on a label keep it on all of their way.
            if look.labels && strong(w) && rand01(key, 23) < 0.6 && !ghost {
                (spec.deco, spec.color) = (Deco::Tag, theme.box_text.with_alpha(alpha * seen));
            }
            self.word(spec);
            return;
        }
        // Below the middle it bends down and the letters open upward; above it's the other way.
        let half = adv / 2.0;
        let bend = look.round * (1.0 + 1.75 * s).clamp(-0.85, 1.5) * (half / 1.1).min(1.0);
        let drop = 0.13 * bend;
        let pose = move |_: usize, _: usize, cx: f32| {
            let x = cx / half;
            let slope = -2.0 * drop * x / half;
            Pose { dy: -drop * x * x + drop * 0.4, rot: slope.atan().to_degrees(), lean: 0.3 * bend * x - slope, sy: high, ..Pose::REST }
        };
        self.letters(spec, &pose);
    }

    // -----------------------------------------------------------------------
    // Torque: the words turn round a pole on their way down it, some of them thick and large.

    fn torque(&mut self, pr: &Preset, words: &[&Word], alpha: f32) {
        const SLOW: f64 = 0.4;
        let t = self.ctx.t;
        let z = self.large(pr, 1.25, 4.6);
        let sizes: Vec<f32> = words.iter().map(|w| if strong(w) { 1.7 } else { 1.0 }).collect();
        let come: Vec<f32> = words.iter().enumerate().map(|(i, w)| come(w, i.checked_sub(1).map(|b| words[b]), t, SLOW, 0.25)).collect();
        let Some(a) = come.iter().rposition(|q| *q > 0.0) else { return };
        let theme = self.ctx.theme;
        // From the last one it was to the one being sung: those further down are behind.
        for i in a.saturating_sub(5)..=a {
            let w = words[i];
            let (down, past) = (i + 1..=a).fold((0.0, 0.0), |(d, n), k| (d + come[k] * (sizes[k] + sizes[k - 1]) * 0.47, n + come[k]));
            let age = clamp01f((t - w.start) as f32 / 3.0);
            let yaw = 47.0 * past + 24.0 * age - 70.0 * (1.0 - come[i]) - 6.0;
            let seen = alpha * clamp01f(come[i] * 3.0) * clamp01f((215.0 - yaw) / 70.0);
            let (sin, cos) = yaw.to_radians().sin_cos();
            if seen <= 0.004 {
                continue;
            }
            // One that acts has its hands full.
            let big = strong(w) && !self.acts.iter().any(|(own, _)| std::ptr::eq(*own, w));
            let adv = self.measure(&w.text, pr.weight, 1.0).max(0.1);
            let size = (z * sizes[i]).min(self.ctx.w * 0.8 / adv) * lerp(0.6, 1.0, come[i]);
            let y = self.ctx.anchor.1 + z * (down - 1.35 + 0.5 * (sizes[a] - 1.0)) - z * 0.5 * (1.0 - come[i]);
            // Those that would be past the end of the space fade out before that.
            let seen = seen * clamp01f((self.ctx.h * 0.98 - y) / (z * 1.1));
            let color = if big { theme.active } else { theme.passive.with_alpha(1.0 - 0.3 * past.min(1.0)) };
            let mut spec = WordSpec::new(&w.text, pr.weight, size, self.ctx.anchor.0, y, color.mul_alpha(seen));
            spec.clamp = false;
            // It never quite has no width.
            spec.sx = if cos.abs() < 0.03 { 0.03 } else { cos };
            spec.rise = 0.1 + 0.26 * sin;
            spec.rot = repeat_tilt(w, t);
            spec.sing = filling(w, self.ctx.t_sing).filter(|_| !big);
            spec.flat = big;
            if big {
                // Its sides, as many times as it takes to be one.
                let shaped = self.fonts.shape(&w.text, pr.weight);
                let ts = self.word_ts(&spec, shaped.advance, shaped.cap);
                let deep = (size * 0.2 * sin - size * 0.05, -size * 0.13);
                let n = (deep.0.abs().max(deep.1.abs()) / 2.0).ceil().clamp(3.0, 12.0) as usize;
                let side = theme.tints[1].lerp(Rgba::new(0.0, 0.0, 0.0, 1.0), if theme.dark { 0.12 } else { 0.0 }).with_alpha(seen);
                for k in (1..=n).rev() {
                    let k = k as f32 / n as f32;
                    self.push(Item::Text { shaped: shaped.clone(), ts: ts.post_translate(deep.0 * k, deep.1 * k), color: side, extrude: None, shadow: None, gradient: None, glow: None, stroke: None });
                }
            }
            self.word(spec);
        }
    }

    // -----------------------------------------------------------------------
    // Orbit: the words swing in along a circle, and out again on its other side.

    fn orbit(&mut self, pr: &Preset, words: &[&Word], alpha: f32) {
        const SLOW: f64 = 0.55;
        let (t, theme) = (self.ctx.t, self.ctx.theme);
        let z = self.large(pr, 1.9, 2.9);
        let u = turned(words, t, SLOW, 0.5);
        let far = (self.ctx.w * 0.3).min(z * 2.6);
        // The circle itself, in parts that go along.
        if let Some(arc) = shape(Shape::Arc) {
            for k in 0..2 {
                let ts = Transform::from_translate(self.ctx.anchor.0, self.ctx.anchor.1).pre_scale(far * 1.16, z * 1.42).pre_rotate(-70.0 * u + 180.0 * k as f32 + t as f32 * 5.0);
                self.push(Item::Shape { path: arc.clone(), ts, color: theme.tints[k + 1].with_alpha(alpha * 0.55), shadow: None, gradient: None, glow: None, stroke: None });
            }
        }
        let near = (u.floor() as i32 - 1).max(0) as usize..((u.ceil() as i32 + 2).max(0) as usize).min(words.len());
        for k in (0..=5).rev() {
            let was = if k == 0 { u } else { turned(words, t - 0.016 * k as f64, SLOW, 0.5) };
            if k > 0 && u - was < 0.03 {
                continue;
            }
            for i in near.clone() {
                let w = words[i];
                let s = i as f32 - was;
                let off = s.abs().min(1.0);
                let side = if i % 2 == 0 { 1.0f32 } else { -1.0 };
                // It comes in from below on one side, and goes off over the top.
                let turn = if s > 0.0 { lerp(150.0, 42.0, off) } else { lerp(-150.0, -78.0, off) }.to_radians();
                let seen = alpha * lerp(1.0, 0.42, off) * clamp01f(2.0 - s.abs()) * if k > 0 { 0.2 } else { 1.0 };
                let adv = self.measure(&w.text, pr.weight, 1.0).max(0.1);
                let size = z.min(self.ctx.w * 0.5 / adv) * lerp(1.0, 0.5, off) * (1.0 + 0.05 * clamp01f((t - w.start) as f32 / 1.6) * (1.0 - off));
                let mut spec = WordSpec::new(&w.text, pr.weight, size, self.ctx.anchor.0 + side * turn.cos() * far * off, self.ctx.anchor.1 + turn.sin() * z * 1.22 * off, theme.active.lerp(theme.passive, off).with_alpha(seen));
                spec.rot = side * if s > 0.0 { 158.0 * s.min(1.0) } else { 14.0 * s } + repeat_tilt(w, t) * (1.0 - off);
                (spec.clamp, spec.fx, spec.flat) = (false, k == 0, k > 0);
                if k == 0 {
                    spec.sing = filling(w, self.ctx.t_sing).filter(|_| s < 0.5);
                    self.word(spec);
                } else {
                    let acts = std::mem::take(&mut self.acts);
                    self.word(spec);
                    self.acts = acts;
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Wide: a word or two from side to side, never still. A held one goes on with its last letter.

    pub(super) fn wide(&mut self, pr: &Preset, line: &Line, exit: f32) {
        const GAP: f32 = 0.3;
        let (t, words, theme) = (self.ctx.t, &line.words, self.ctx.theme);
        let alpha = exit_alpha(exit) * self.opacity();
        let come = |w: &Word| ease_out_cubic(clamp01((t - w.start) / 0.3));
        // The words, and the letters that come after a held one: what each says, how wide it is
        // and how much of it is there.
        let mut all: Vec<(&Word, String, f32, f32)> = Vec::new();
        for (n, w) in words.iter().enumerate().filter(|(_, w)| w.start <= t) {
            all.push((w, w.text.clone(), self.measure(&w.text, pr.weight, 1.0), come(w)));
            let Some(last) = w.text.chars().last().filter(|c| c.is_alphabetic()) else { continue };
            // When the last one of a line ends is often only a guess.
            let held = !w.sylls.is_empty() || n + 1 < words.len();
            let more = if held && rand01(word_key(w), 31) < 0.6 { (((w.end - w.start - 0.55) / 0.24) as usize).min(4) } else { 0 };
            for k in 0..more {
                let q = ease_out_cubic(clamp01((t - w.start - 0.45 - 0.24 * k as f64) / 0.22));
                if q > 0.0 {
                    let wide = self.measure(&last.to_string(), pr.weight, 1.0);
                    all.push((w, last.to_string(), wide, q));
                }
            }
        }
        let em: f32 = all.iter().enumerate().map(|(i, a)| (a.2 + if i > 0 { GAP } else { 0.0 }) * a.3).sum::<f32>().max(0.2);
        // As wide as there's room for, and as high.
        let on = 1.0 + 0.03 * clamp01f((t - line.start) as f32 / 2.0);
        let size = (self.ctx.w * 0.88 / em).min(self.ctx.h * 0.42).min(self.ctx.base * 5.2) * pr.size * on;
        // What color it has changes with each piece.
        let color = [theme.active, theme.tints[1], theme.tints[2], theme.active][(word_key(&words[0]) / 7 % 4) as usize];
        let wave = self.ctx.wall as f32 * 2.6;
        let mut x = -em / 2.0;
        for (i, (w, text, wide, q)) in all.iter().enumerate() {
            let gap = if i > 0 { GAP * q } else { 0.0 };
            let mid = x + gap + wide * q / 2.0;
            x += gap + wide * q;
            let mut spec = WordSpec::new(if text == &w.text { &w.text } else { text }, pr.weight, size, self.ctx.anchor.0 + (mid + (1.0 - q) * 0.9) * size, self.ctx.anchor.1, color.with_alpha(alpha * clamp01f(q * 2.5)));
            spec.clamp = false;
            spec.rot = repeat_tilt(w, t) * 0.5;
            let q = *q;
            let pose = |k: usize, _: usize, cx: f32| {
                // Each letter grows from its foot, one after the other.
                let high = 1.0 + 0.2 * (wave - (mid + cx) * 1.5).sin();
                let own = ease_out_back(clamp01f(q * 1.5 - 0.06 * k.min(8) as f32)).max(0.02);
                Pose { sy: high * own, sx: lerp(0.4, 1.0, q), dx: (lerp(0.4, 1.0, q) - 1.0) * cx, dy: 0.36 * (1.0 - high * own), ..Pose::REST }
            };
            self.letters(spec, &pose);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_goes_all_the_way_through_without_a_jump() {
        for look in [&DRUM, &LENS, &TRIO] {
            assert!(look.at(2.0).3 == 0.0 && look.at(-3.0).3 == 0.0 && look.at(9.0).3 == 0.0);
            assert_eq!(look.at(0.0).1, 1.0);
            let all: Vec<Slot> = (-300..=200).map(|s| look.at(s as f32 / 100.0)).collect();
            assert!(all.windows(2).all(|w| w[1].0 > w[0].0 && (w[1].1 - w[0].1).abs() < 0.02 && (w[1].3 - w[0].3).abs() < 0.03));
        }
    }

    #[test]
    fn the_word_thats_sung_is_the_one_in_the_middle() {
        let word = |i: usize, each: f64| Word::new("word".into(), 1.0 + each * i as f64, 1.0 + each * (i + 1) as f64);
        for each in [0.12, 0.3, 1.5] {
            let words: Vec<Word> = (0..8).map(|i| word(i, each)).collect();
            let all: Vec<&Word> = words.iter().collect();
            for (slow, early) in [(DRUM.slow, DRUM.early), (LENS.slow, LENS.early), (TRIO.slow, TRIO.early)] {
                assert_eq!(turned(&all, 0.0, slow, early), -1.0);
                for (i, w) in words.iter().enumerate() {
                    let u = turned(&all, w.start + (each * 0.9).min(slow), slow, early);
                    assert!((u - i as f32).abs() < 0.5, "{each} {i} {u}");
                }
            }
        }
    }
}
