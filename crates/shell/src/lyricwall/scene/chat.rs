//! A line that tells of a message is one: it's typed into a bubble that grows with each word, and
//! once it's all there it's sent (a tick), arrives (another) and is seen (both turn blue).

use std::sync::Arc;

use crate::lyricwall::color::Rgba;
use crate::lyricwall::geom::{LineCap, LineJoin, Path, PathBuilder, Stroke, Transform};
use crate::lyricwall::lyrics::{Line, Word};

use super::presets::Preset;
use super::{Builder, Item, WordSpec, clamp01, clamp01f, ease_out_back, ease_out_cubic, ease_out_quart, exit_alpha, lerp, round_rect, sing};

/// Blue as the ticks of a message that was read are.
const SEEN: Rgba = Rgba::new(0.33, 0.74, 0.95, 1.0);
/// How long before the line leaves the ticks start to come, and how long that takes them.
const LEFT: f64 = 1.5;

const WORDS: &[&str] = &["sms", "dm", "dms", "text", "texts", "texted", "texting", "whatsapp", "mensaje", "mensajes"];

fn bare(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Whether `line` tells of a message, and has a time for each word to type it by.
pub(super) fn tells(line: &Line) -> bool {
    let of = |w: &Word| {
        let w = bare(&w.text);
        w.starts_with("mesaj") || w.starts_with("messag") || WORDS.contains(&w.as_str())
    };
    !line.whole && line.words.len() > 1 && line.words.iter().any(of)
}

/// When the first tick comes.
fn sent(line: &Line) -> f64 {
    let (first, last) = (line.words.first().map_or(line.start, |w| w.start), line.words.last().map_or(line.start, |w| w.start));
    (last + 0.2).min(line.end - LEFT).max(first + 0.2)
}

/// The bubble, `w` by `h` ems from the origin, with its tail at the bottom right.
fn bubble(w: f32, h: f32) -> Option<Path> {
    let mut all = PathBuilder::new();
    all.push_path(&round_rect(0.0, 0.0, w, h, 0.42)?);
    let mut tail = PathBuilder::new();
    tail.move_to(w - 0.5, h - 0.02);
    tail.cubic_to(w - 0.2, h, w - 0.02, h - 0.2, w - 0.02, h - 0.45);
    tail.cubic_to(w, h - 0.15, w + 0.08, h + 0.02, w + 0.24, h + 0.1);
    tail.cubic_to(w, h + 0.14, w - 0.25, h + 0.1, w - 0.5, h - 0.02);
    tail.close();
    all.push_path(&tail.finish()?);
    all.finish()
}

fn tick() -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(-0.25, 0.02);
    pb.line_to(-0.07, 0.2);
    pb.line_to(0.27, -0.2);
    pb.finish()?.stroke(&Stroke { width: 0.085, line_cap: LineCap::Round, line_join: LineJoin::Round }, 1.0)
}

impl Builder<'_, '_> {
    pub(super) fn message(&mut self, pr: &Preset, line: &Line, exit: f32) {
        const PAD: (f32, f32) = (0.55, 0.42);
        const HIGH: f32 = 1.26;
        let t = self.ctx.t;
        let alpha = exit_alpha(exit) * self.opacity();
        let (ax, ay) = self.ctx.anchor;
        // Set from the origin on to the right; the first row is `page.high` from the last's end.
        let page = self.page(line, pr.weight, self.ctx.base * 0.92 * pr.size, self.ctx.w * 0.6, (0.0, 0.0), -1.0);
        let (z, top) = (page.size, -page.high / 2.0);
        // As large as what's typed: each word makes it so much larger.
        let (mut most, mut now) = ((0.0f32, 0.0f32), (0.0f32, 0.0f32));
        for (w, (x, y)) in line.words.iter().zip(&page.words).filter(|(w, _)| w.start <= t) {
            let q = ease_out_quart(clamp01((t - w.start) / 0.3));
            let to = (most.0.max(x + self.measure(&w.text, pr.weight, z) / 2.0), most.1.max(y - top + HIGH * z / 2.0));
            now = (now.0 + (to.0 - most.0) * q, now.1 + (to.1 - most.1) * q);
            most = to;
        }
        if now.0 <= 0.0 {
            return;
        }
        let since = t - sent(line);
        let ticked = ease_out_cubic(clamp01(since / 0.4));
        let size = ((now.0 / z).max(0.5) + 2.0 * PAD.0, (now.1 / z).max(HIGH) + 2.0 * PAD.1 - 0.26);
        // The ticks have their room beside it.
        let (x0, y0) = (ax - size.0 * z / 2.0 - 0.75 * z * ticked, ay - size.1 * z / 2.0);
        // It comes out of the corner its tail is at, and gives a little when it's sent.
        let come = clamp01((t - line.start) / 0.32);
        let give = 1.0 + 0.035 * (std::f32::consts::PI * clamp01(since / 0.25)).sin();
        let k = lerp(0.5, 1.0, ease_out_back(come)) * give;
        let corner = (x0 + size.0 * z, y0 + size.1 * z);
        self.group = Transform::from_translate(corner.0, corner.1).pre_scale(k, k).pre_translate(-corner.0, -corner.1).post_concat(self.group);

        let theme = self.ctx.theme;
        let seen = alpha * clamp01f(come * 3.0);
        let to = Transform::from_translate(x0 + self.drift.0, y0 + self.drift.1).pre_scale(z, z);
        // In whole steps, too small to see: one that no longer grows is drawn once.
        let even = |v: f32| (v * 100.0).round() / 100.0;
        if let Some(path) = bubble(even(size.0), even(size.1)) {
            let shadow = self.ctx.cfg.shadow.then(|| (theme.shadow.mul_alpha(seen), 0.0, z * 0.07));
            self.push(Item::Shape { path: Arc::new(path), ts: to, color: theme.box_fill.mul_alpha(seen), shadow, gradient: None, glow: None, stroke: None });
        }
        for (w, (x, y)) in line.words.iter().zip(&page.words).filter(|(w, _)| w.start <= t) {
            let q = ease_out_quart(clamp01((t - w.start) / 0.26));
            let at = (x0 + PAD.0 * z + x, y0 + (PAD.1 - 0.13) * z + y - top + (1.0 - q) * z * 0.3);
            let mut spec = WordSpec::new(&w.text, pr.weight, z, at.0, at.1, theme.box_text.with_alpha(seen * q));
            (spec.clamp, spec.flat) = (false, true);
            spec.sing = sing(w, self.ctx.t_sing);
            self.word(spec);
        }

        let Some(tick) = tick().map(Arc::new) else { return };
        let read = clamp01((since - 0.6) / 0.25);
        let color = theme.passive.with_alpha(0.6).lerp(SEEN, read);
        let (x, y) = (corner.0 + 0.72 * z, corner.1 - 0.34 * z);
        for (i, from) in [0.0, 0.28].into_iter().enumerate() {
            let q = clamp01((since - from) / 0.28);
            if q <= 0.0 {
                continue;
            }
            // They jump when it's read, one after the other.
            let hop = (std::f32::consts::PI * clamp01((since - 0.6 - 0.07 * i as f64) / 0.3)).sin();
            let big = z * 1.1 * ease_out_back(q).max(0.0) * (1.0 + 0.22 * hop);
            let ts = Transform::from_translate(x + (0.23 * i as f32) * z + self.drift.0, y - 0.1 * z * hop + self.drift.1).pre_scale(big, big);
            self.push(Item::Shape { path: tick.clone(), ts, color: color.mul_alpha(alpha * clamp01f(q * 3.0)), shadow: None, gradient: None, glow: None, stroke: None });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Line {
        crate::lyricwall::lrc::parse(text, None, 2.5).unwrap().lines.remove(0)
    }

    #[test]
    fn a_line_with_a_message_in_it_is_one_when_its_words_have_times() {
        assert!(tells(&line("[00:01]<00:01>bir <00:02>mesajın <00:03>geldi")));
        assert!(tells(&line("[00:01]<00:01>got <00:02>your <00:03>Message,")));
        assert!(!tells(&line("[00:01]bir mesajın geldi")), "nothing to type it by");
        assert!(!tells(&line("[00:01]<00:01>mesai <00:02>bitti <00:03>context")));
    }

    #[test]
    fn it_is_seen_before_the_line_leaves() {
        let next = line("[00:01]<00:01>bir <00:02>mesaj <00:04>geldi\n[00:04.5]sonra");
        assert!(next.end - sent(&next) >= LEFT - 1e-9);
        let alone = line("[00:01]<00:01>bir <00:02>mesaj <00:04>geldi");
        assert!((sent(&alone) - 4.2).abs() < 1e-9 && alone.end - sent(&alone) >= LEFT);
    }
}
