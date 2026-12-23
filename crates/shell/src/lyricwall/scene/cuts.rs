//! How one line gives way to the next: the view goes through it, draws back from it, turns over
//! or is thrown to a side. Digit's own. And two styles that go from word to word like that.

use crate::lyricwall::geom::Transform;
use crate::lyricwall::lyrics::Line;

use super::presets::{Exit, Layout, Preset};
use super::wheel::filling;
use super::{Builder, WordSpec, clamp01f, ease_in_out, ease_out_cubic, ease_out_expo, exit_alpha, held_stretch, lerp, mix64, rand01, repeat_tilt};
use super::moves::step;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Cut {
    /// Closer until it's past, and the next one comes from far away.
    Through,
    /// The other way round.
    Back,
    /// Closer, and round.
    Roll,
    /// Away from it, and round.
    Drain,
    /// Off to the left.
    Whip,
}

/// Between the line `i` of a song and the one before.
pub(super) fn between(seed: u64, i: usize) -> Cut {
    // Never the same one twice in a row.
    const ORDER: [Cut; 7] = [Cut::Through, Cut::Whip, Cut::Back, Cut::Roll, Cut::Whip, Cut::Through, Cut::Drain];
    ORDER[((mix64(seed ^ 0xC07) % 7) as usize + i) % 7]
}

impl Cut {
    /// How far to the side it is, in words' sizes, how much closer (as a power of e) and how it's
    /// turned: `q` of the way there from where it rests, for a line that `comes` or goes.
    fn view(self, q: f32, comes: bool) -> (f32, f32, f32) {
        let way = if comes { -1.0 } else { 1.0 };
        match self {
            Cut::Through => (0.0, 1.55 * q * way, 0.0),
            Cut::Back => (0.0, -1.35 * q * way, 0.0),
            Cut::Roll => (0.0, 1.2 * q * way, 38.0 * q * way),
            Cut::Drain => (0.0, -1.3 * q * way, -52.0 * q * way),
            Cut::Whip => (-4.2 * q * way, -0.25 * q, 0.0),
        }
    }

    /// Where the line is that came `tau` seconds ago.
    pub fn come(self, tau: f32, base: f32, anchor: (f32, f32)) -> Transform {
        self.at(1.0 - ease_out_expo(clamp01f(tau / 0.55)), true, base, anchor)
    }

    /// Where it is when it's `exit` of the way gone.
    pub fn go(self, exit: f32, base: f32, anchor: (f32, f32)) -> Transform {
        self.at(exit.powf(1.25), false, base, anchor)
    }

    fn at(self, q: f32, comes: bool, base: f32, (ax, ay): (f32, f32)) -> Transform {
        if q <= 0.0 {
            return Transform::identity();
        }
        let (x, near, turn) = self.view(q, comes);
        Transform::from_translate(ax + x * base, ay).pre_rotate(turn).pre_scale(near.exp(), near.exp()).pre_translate(-ax, -ay)
    }
}

/// Whether lines of the style come in by a cut, and leave by one. Some have a way of their own.
pub(super) fn cuts(p: &Preset) -> (bool, bool) {
    if p.runs() || matches!(p.layout, Layout::Solo | Layout::Message) {
        return (false, false);
    }
    let own = matches!(p.layout, Layout::Camera | Layout::Tunnel | Layout::Dust | Layout::Ribbon | Layout::Marquee | Layout::Wide | Layout::Dive | Layout::Warp);
    (!own, matches!(p.exit, Exit::Up | Exit::Zoom | Exit::Explode))
}

/// Where in a word `wide` ems wide, with `n` letters, the next one is.
fn inside(wide: f32, n: usize, seed: u64) -> f32 {
    let k = (rand01(seed, 5) * n as f32) as usize;
    ((k as f32 + 0.5) / n.max(1) as f32 - 0.5) * wide
}

impl Builder<'_, '_> {
    // -----------------------------------------------------------------------
    // Dive: each word is in one of the letters of the one before, and the view falls into it.

    pub(super) fn dive(&mut self, pr: &Preset, line: &Line, seed: u64, exit: f32) {
        /// How much smaller each is than the one it's in, as a power of e.
        const DEEP: f32 = 2.3;
        let (t, words) = (self.ctx.t, &line.words);
        let Some(a) = words.iter().rposition(|w| w.start <= t) else { return };
        let alpha = exit_alpha(exit) * self.opacity();
        let size = |b: &mut Self, i: usize| {
            let adv = b.measure(&words[i].text, pr.weight, 1.0).max(0.1);
            ((b.ctx.base * 2.1 * pr.size).min(b.ctx.w * 0.76 / adv), adv)
        };
        let q = if a == 0 { ease_out_expo(clamp01f((t - words[0].start) as f32 / 0.5)) } else { step(&words[a], t) };
        // Each time it turns a little on the way in, to one side and then the other.
        let side = |i: usize| if i % 2 == 0 { 24.0 } else { -24.0 };
        let mut at = (0.0, 0.0);
        if a > 0 {
            let (z, adv) = size(self, a - 1);
            let w = &words[a - 1];
            let (k, turn) = ((DEEP * q).exp(), side(a) * q);
            let x = inside(adv, w.text.chars().count(), seed ^ a as u64) * z * k;
            let (sin, cos) = turn.to_radians().sin_cos();
            // The letter it falls into comes to the middle well before it's there.
            let there = ease_out_cubic(q);
            at = (x * cos * (1.0 - there), x * sin * (1.0 - there));
            let seen = alpha * (1.0 - q).powf(0.9);
            if seen > 0.004 {
                let mut spec = WordSpec::new(&w.text, pr.weight, z * k * 1.06, self.ctx.anchor.0 - x * cos * there, self.ctx.anchor.1 - x * sin * there, self.ctx.theme.active.lerp(self.ctx.theme.passive, q).with_alpha(seen));
                (spec.rot, spec.clamp) = (turn, false);
                self.word(spec);
            }
        }
        let w = &words[a];
        let (z, _) = size(self, a);
        let on = 1.0 + 0.06 * clamp01f((t - w.start) as f32 / 2.5);
        let mut spec = WordSpec::new(&w.text, pr.weight, z * (-DEEP * (1.0 - q)).exp() * on, self.ctx.anchor.0 + at.0, self.ctx.anchor.1 + at.1, self.ctx.theme.active.with_alpha(alpha * clamp01f(q * 5.0)));
        spec.rot = -side(a) * (1.0 - q) + repeat_tilt(w, t);
        spec.stretch = held_stretch(w, self.ctx.t_sing);
        spec.sing = filling(w, self.ctx.t_sing);
        spec.clamp = false;
        self.word(spec);
    }

    // -----------------------------------------------------------------------
    // Warp: a word is pulled out into a streak, and the next one snaps together out of it.

    pub(super) fn warp(&mut self, pr: &Preset, line: &Line, exit: f32) {
        let (t, words) = (self.ctx.t, &line.words);
        let Some(a) = words.iter().rposition(|w| w.start <= t) else { return };
        let alpha = exit_alpha(exit) * self.opacity();
        // One after the other, to the sides or up and down.
        let pulled = |i: usize, long: f32, thin: f32| if i % 3 == 2 { (thin, long) } else { (long, thin) };
        for i in a.saturating_sub(1)..=a {
            let w = &words[i];
            // The one before is out of the way by the time this one is one to read.
            let gone = if i < a { clamp01f((t - words[a].start) as f32 / 0.2) } else { 0.0 };
            let tau = (t - w.start) as f32 - if i > 0 { 0.06 } else { 0.0 };
            let come = 1.0 - ease_out_expo(clamp01f(tau / 0.5));
            let seen = alpha * clamp01f(tau / 0.07) * (1.0 - gone);
            if seen <= 0.004 {
                continue;
            }
            let adv = self.measure(&w.text, pr.weight, 1.0).max(0.1) * held_stretch(w, self.ctx.t_sing);
            let size = (self.ctx.base * 2.1 * pr.size).min(self.ctx.w * 0.78 / adv) * (1.0 + 0.07 * clamp01f(tau / 2.5));
            let mut spec = WordSpec::new(&w.text, pr.weight, size, self.ctx.anchor.0, self.ctx.anchor.1, self.ctx.theme.active.with_alpha(seen));
            let (out, inn) = (pulled(i + 1, (1.9 * gone).exp(), (-2.1 * gone).exp()), pulled(i, (1.7 * come).exp(), (-2.3 * come).exp()));
            (spec.sx, spec.sy) = (out.0 * inn.0, out.1 * inn.1);
            spec.skew = lerp(0.0, 0.5, come) * if i % 2 == 0 { 1.0 } else { -1.0 };
            spec.rot = repeat_tilt(w, t);
            spec.stretch = held_stretch(w, self.ctx.t_sing);
            spec.sing = filling(w, self.ctx.t_sing);
            spec.clamp = false;
            self.word(spec);
        }
        // The light that's left of it for a moment.
        let tau = (t - words[a].start) as f32;
        let q = clamp01f(tau / 0.42);
        if q < 1.0 && a > 0 {
            let (long, thin) = pulled(a, 1.0, 0.012);
            let far = self.ctx.w * lerp(0.35, 0.95, ease_in_out(q));
            let color = self.ctx.theme.tints[a % 4].with_alpha(alpha * 0.8 * (1.0 - q).powi(2));
            self.streak((far * long, far * thin), color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_cut_comes_twice_in_a_row_and_each_ends_at_rest() {
        for seed in 0..60 {
            assert!((1..40).all(|i| between(seed, i) != between(seed, i - 1)));
            assert_eq!((0..7).map(|i| between(seed, i)).collect::<std::collections::HashSet<_>>().len(), 5);
        }
        for cut in [Cut::Through, Cut::Back, Cut::Roll, Cut::Drain, Cut::Whip] {
            assert_eq!(cut.come(0.6, 100.0, (500.0, 300.0)), Transform::identity());
            assert_eq!(cut.go(0.0, 100.0, (500.0, 300.0)), Transform::identity());
            assert_ne!(cut.go(0.5, 100.0, (500.0, 300.0)), Transform::identity());
        }
    }
}
