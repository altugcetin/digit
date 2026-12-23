//! Digit's own styles, where a line isn't on its own: letters that fly off to make the next line,
//! words drawn out of stars that stay in the sky, lines in the grooves of a record, two voices on
//! two sides, a word dropped on the empty screen, and what's left on it when the song is over.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use crate::lyricwall::geom::{Path, PathBuilder, Transform};
use crate::lyricwall::lyrics::{Line, Lyrics, Word};
use crate::lyricwall::text::W_BOLD;

use super::presets::Preset;
use super::{
    Builder, Item, Pose, WordSpec, clamp01, clamp01f, ease_in_out, ease_out_back, ease_out_cubic, ease_out_expo, ease_out_quart, exit_alpha, held_stretch, lerp, mix64, rand01, sing,
    spring, stroke_fill, word_key,
};

/// How long what's left of a song stays on the screen.
pub(crate) const FAREWELL: f64 = 17.0;

/// A line set in rows, all of its words the same size.
pub(super) struct Page {
    pub size: f32,
    /// The middle of each word.
    pub words: Vec<(f32, f32)>,
    pub high: f32,
}

/// A letter of a page.
struct Spot {
    letter: char,
    /// Which one of which word.
    of: (usize, usize),
    x: f32,
    y: f32,
}

/// The words' indexes in rows no wider than `most`, as even as so many rows can be.
fn rows(widths: &[f32], space: f32, most: f32) -> Vec<Vec<usize>> {
    let wrap = |most: f32| {
        let (mut rows, mut wide): (Vec<Vec<usize>>, f32) = (vec![Vec::new()], 0.0);
        for (i, w) in widths.iter().enumerate() {
            if !rows[rows.len() - 1].is_empty() && wide + space + w > most {
                rows.push(Vec::new());
                wide = 0.0;
            }
            wide += w + if rows[rows.len() - 1].is_empty() { 0.0 } else { space };
            let last = rows.len() - 1;
            rows[last].push(i);
        }
        rows
    };
    let mut out = wrap(most);
    let mut narrow = most;
    while narrow > most * 0.4 {
        narrow -= most * 0.04;
        let next = wrap(narrow);
        if next.len() > out.len() || widths.iter().any(|w| *w > narrow) {
            break;
        }
        out = next;
    }
    out
}

impl Builder<'_, '_> {
    fn started(&self, w: &Word) -> bool {
        w.start <= self.ctx.t
    }

    /// Whether `w`, the `i`th of `line`, is the one being sung, as all of them are where it isn't
    /// known which.
    fn current(&self, line: &Line, i: usize) -> bool {
        self.started(&line.words[i]) && (line.whole || line.words.get(i + 1).is_none_or(|n| !self.started(n)))
    }

    /// Sets `line` in rows at most `wide` wide around `cx`, or from there on to the right (`side`
    /// -1) or to the left (1).
    pub(super) fn page(&mut self, line: &Line, weight: u16, size: f32, wide: f32, (cx, cy): (f32, f32), side: f32) -> Page {
        const SPACE: f32 = 0.32;
        const HIGH: f32 = 1.26;
        let widths: Vec<f32> = line.words.iter().map(|w| self.fonts.letters(&w.text, weight).advance).collect();
        let mut size = size.min(wide / widths.iter().copied().fold(0.1, f32::max));
        let mut set = rows(&widths, SPACE, wide / size);
        while set.len() as f32 * HIGH * size > self.ctx.h * 0.84 && size > 4.0 {
            size *= 0.92;
            set = rows(&widths, SPACE, wide / size);
        }
        let mut words = vec![(0.0, 0.0); widths.len()];
        for (r, row) in set.iter().enumerate() {
            let own = (row.iter().map(|i| widths[*i]).sum::<f32>() + SPACE * (row.len() as f32 - 1.0)) * size;
            let mut x = cx - own / 2.0 - side * own / 2.0;
            let y = cy + (r as f32 - (set.len() as f32 - 1.0) / 2.0) * HIGH * size;
            for &i in row {
                words[i] = (x + widths[i] * size / 2.0, y);
                x += (widths[i] + SPACE) * size;
            }
        }
        Page { size, words, high: set.len() as f32 * HIGH * size }
    }

    fn spots(&mut self, line: &Line, page: &Page, weight: u16) -> Vec<Spot> {
        let mut out = Vec::new();
        for (i, w) in line.words.iter().enumerate() {
            let letters = self.fonts.letters(&w.text, weight);
            let text: Vec<char> = w.text.chars().collect();
            for (k, g) in letters.glyphs.iter().enumerate() {
                let letter = text.get(k).filter(|_| text.len() == letters.glyphs.len()).and_then(|c| c.to_lowercase().next()).unwrap_or('\0');
                out.push(Spot { letter, of: (i, k), x: page.words[i].0 + g.cx * page.size, y: page.words[i].1 });
            }
        }
        out
    }

    // -----------------------------------------------------------------------
    // Morph: the letters of a line go on to make the next one.

    pub(super) fn morph(&mut self, pr: &Preset, ly: &Lyrics, idx: usize, seed: u64, exit: f32) {
        const FLY: f32 = 0.6;
        let line = &ly.lines[idx];
        let (tau, alpha) = ((self.ctx.t - line.start) as f32, exit_alpha(exit) * self.opacity());
        let (at, size, wide) = (self.ctx.anchor, self.ctx.base * 1.15 * pr.size, self.ctx.w * 0.78);
        let page = self.page(line, pr.weight, size, wide, at, 0.0);
        let spots = self.spots(line, &page, pr.weight);
        // What's there to make it of. Once it's made, it no longer matters.
        let before = idx.checked_sub(1).filter(|i| tau < 1.2 && self.ctx.story.parts[*i].on).map(|i| &ly.lines[i]);
        let (mut left, mut old) = (Vec::new(), 1.0);
        if let Some(b) = before {
            let page = self.page(b, pr.weight, size, wide, at, 0.0);
            left = self.spots(b, &page, pr.weight);
            old = page.size;
        }
        let used = matched(&left, &spots);
        let n = spots.len().max(1) as f32;
        let mut first = 0;
        for (i, w) in line.words.iter().enumerate() {
            let count = self.fonts.letters(&w.text, pr.weight).glyphs.len();
            let color = if self.current(line, i) { self.ctx.theme.active } else { self.ctx.theme.passive };
            let mut spec = WordSpec::new(&w.text, pr.weight, page.size, page.words[i].0, page.words[i].1, color.with_alpha(alpha));
            spec.clamp = false;
            spec.sing = sing(w, self.ctx.t_sing).filter(|_| !line.whole);
            let (spots, used, left, key) = (&spots, &used, &left, seed ^ word_key(w));
            let pose = |k: usize, _n: usize, _cx: f32| -> Pose {
                let j = first + k;
                let q = ease_in_out(clamp01f((tau - 0.24 * j as f32 / n) / FLY));
                let side = if rand01(key, k as u64) < 0.5 { -1.0 } else { 1.0 };
                let bow = (q * PI).sin();
                match used[j].map(|o| &left[o]) {
                    Some(o) => {
                        // From where it was, in a bow, to where it's needed.
                        let (dx, dy) = ((o.x - spots[j].x) / page.size, (o.y - spots[j].y) / page.size);
                        let k = lerp(old / page.size, 1.0, q) * (1.0 + 0.12 * bow);
                        Pose { dx: dx * (1.0 - q) - dy * 0.2 * bow * side, dy: dy * (1.0 - q) + (dx * 0.2 * side - 0.25) * bow, rot: 24.0 * bow * side, sx: k, sy: k, alpha: lerp(3.0, 1.0, q), ..Pose::REST }
                    }
                    None => {
                        let e = ease_out_back(q).max(0.0);
                        let (rx, ry) = (rand01(key, k as u64 + 40) - 0.5, rand01(key, k as u64 + 80) - 0.5);
                        Pose { dx: rx * 5.0 * (1.0 - q), dy: ry * 4.0 * (1.0 - q), rot: rx * 200.0 * (1.0 - q), sx: lerp(0.2, 1.0, e), sy: lerp(0.2, 1.0, e), alpha: q, ..Pose::REST }
                    }
                }
            };
            self.letters(spec, &pose);
            first += count;
        }
        // Letters there's no use for go off on their own.
        let Some(b) = before else { return };
        let q = clamp01f(tau / 0.5);
        for (o, s) in left.iter().enumerate().filter(|(o, _)| q < 1.0 && !used.contains(&Some(*o))) {
            let letters = self.fonts.letters(&b.words[s.of.0].text, pr.weight);
            let Some(path) = letters.glyphs.get(s.of.1).and_then(|g| g.path.clone()) else { continue };
            let (rx, ry) = (rand01(seed, o as u64 + 7) - 0.5, rand01(seed, o as u64 + 57) - 0.5);
            let e = ease_out_cubic(q);
            let ts = Transform::from_translate(s.x + self.drift.0 + rx * 4.0 * old * e, s.y + self.drift.1 + ry * 3.0 * old * e).pre_rotate(rx * 160.0 * e).pre_scale(old * (1.0 - 0.6 * e), old * (1.0 - 0.6 * e));
            self.push(Item::Shape { path, ts, color: self.ctx.theme.passive.with_alpha(alpha * (1.0 - q)), shadow: None, gradient: None, glow: None, stroke: None });
        }
    }

    // -----------------------------------------------------------------------
    // Constellation: words made out of stars.

    pub(super) fn stars(&mut self, pr: &Preset, ly: &Lyrics, idx: usize, exit: f32) {
        let line = &ly.lines[idx];
        let (tau, alpha) = (self.ctx.t - line.start, exit_alpha(exit) * self.opacity());
        let from_sky = idx > 0 && self.ctx.story.parts[idx - 1].on;
        self.sky(line.start, alpha * if from_sky { 1.0 } else { clamp01(tau / 0.8) } * 0.55, None);
        let (at, size, wide) = (self.ctx.anchor, self.ctx.base * 1.3 * pr.size, self.ctx.w * 0.8);
        // The line before rises into it.
        let gone = clamp01(tau / 0.55);
        if from_sky && gone < 1.0 {
            let (b, e) = (&ly.lines[idx - 1], ease_out_cubic(gone));
            let page = self.page(b, pr.weight, size, wide, (at.0, at.1 - e * size * 0.9), 0.0);
            for (w, spot) in b.words.iter().zip(&page.words) {
                self.star_word(w, pr.weight, page.size * (1.0 - 0.25 * e), *spot, false, alpha * (1.0 - gone));
            }
        }
        let page = self.page(line, pr.weight, size, wide, at, 0.0);
        for (i, w) in line.words.iter().enumerate().filter(|(_, w)| w.start <= self.ctx.t) {
            self.star_word(w, pr.weight, page.size, page.words[i], self.current(line, i), alpha);
        }
    }

    fn star_word(&mut self, w: &Word, weight: u16, size: f32, (cx, cy): (f32, f32), current: bool, alpha: f32) {
        let stars = self.fonts.stars(&w.text, weight);
        let tau = self.ctx.t - w.start;
        let q = ease_out_quart(clamp01(tau / 0.75));
        let theme = self.ctx.theme;
        let lit = clamp01(tau / 0.3) * if current { 1.0 } else { 0.8 };
        let color = if current { theme.active } else { theme.passive };
        // A faint cloud in the shape of the word, for it to be read by, more so where it's small.
        let mut spec = WordSpec::new(&w.text, weight, size, cx, cy, color.with_alpha(alpha * lerp(0.5, 0.18, clamp01f((size - 30.0) / 60.0)) * clamp01((tau - 0.2) / 0.5)));
        spec.clamp = false;
        self.word(spec);
        let key = word_key(w);
        for (k, l) in stars.iter().enumerate() {
            let to = Transform::from_translate(cx + l.cx * size + self.drift.0, cy + self.drift.1);
            if let Some(lines) = &l.lines {
                let c = color.with_alpha(alpha * 0.5 * clamp01((tau - 0.35) / 0.45));
                self.push(Item::Shape { path: lines.clone(), ts: to.pre_scale(size, size), color: c, shadow: None, gradient: None, glow: None, stroke: None });
            }
            for (g, group) in l.stars.iter().enumerate() {
                let Some(path) = group else { continue };
                let r = rand01(key ^ g as u64, k as u64);
                // They come from all over, and twinkle each at its own pace.
                let far = 1.0 + (0.8 + 2.4 * r) * (1.0 - q);
                let (dx, dy) = ((rand01(key ^ g as u64, k as u64 + 60) - 0.5) * 5.0, (rand01(key ^ g as u64, k as u64 + 90) - 0.5) * 5.0);
                let twinkle = 0.72 + 0.28 * ((self.ctx.wall * (1.6 + 1.9 * r as f64) + 40.0 * r as f64).sin() as f32);
                let ts = to.pre_translate(dx * size * (1.0 - q), dy * size * (1.0 - q)).pre_scale(size * far, size * far);
                self.push(Item::Shape { path: path.clone(), ts, color: color.lerp(theme.passive, 0.35).with_alpha(alpha * lit * twinkle), shadow: None, gradient: None, glow: None, stroke: None });
            }
        }
    }

    /// The words sung before `until`, small and far away. With the song `over` for so long, all of
    /// the sky is theirs, and lines join them.
    fn sky(&mut self, until: f64, alpha: f32, over: Option<f32>) {
        let story = self.ctx.story;
        let n = story.sky.len();
        if n == 0 || alpha <= 0.003 {
            return;
        }
        let (w, h) = (self.ctx.w * 0.94, self.ctx.h * 0.9);
        let cols = ((n as f32 * w / h * 0.5).sqrt().ceil() as usize).max(1);
        let lanes = n.div_ceil(cols);
        let (cw, ch) = (w / cols as f32, h / lanes as f32);
        let mut cells: Vec<usize> = (0..cols * lanes).collect();
        cells.sort_by_key(|c| mix64(story.seed ^ (*c as u64 + 1).wrapping_mul(0x9E37_79B9)));
        let mut spots = Vec::with_capacity(n);
        for (i, star) in story.sky.iter().enumerate() {
            let r = |salt: u64| rand01(story.seed ^ salt, i as u64);
            let (col, lane) = ((cells[i] % cols) as f32, (cells[i] / cols) as f32);
            let size = (self.ctx.base * lerp(0.2, 0.34, r(3))).min(cw * 0.86 / self.measure(&star.text, W_BOLD, 1.0).max(0.1)).min(ch * 0.7);
            let x = self.ctx.w * 0.03 + (col + 0.5 + (r(1) - 0.5) * 0.12) * cw;
            let y = self.ctx.h * 0.05 + (lane + 0.5 + (r(2) - 0.5) * 0.4) * ch;
            spots.push((x, y, size));
        }
        if let Some(tau) = over {
            let mut pb = PathBuilder::new();
            for (a, b) in spots.iter().zip(spots.iter().skip(1)) {
                let far = (a.0 - b.0).hypot(a.1 - b.1);
                if far < self.ctx.w * 0.3 {
                    // From star to star, and not through their words.
                    pb.move_to(a.0, a.1 - a.2 * 0.85);
                    pb.line_to(b.0, b.1 - b.2 * 0.85);
                }
            }
            if let Some(path) = pb.finish().and_then(|p| stroke_fill(p, (self.ctx.base * 0.014).max(0.8))) {
                let c = self.ctx.theme.passive.with_alpha(alpha * 0.22 * clamp01f((tau - 1.2) / 1.6));
                self.shape(path, Transform::from_translate(self.drift.0, self.drift.1), c);
            }
        }
        for (i, star) in story.sky.iter().enumerate().filter(|(_, s)| s.at < until) {
            let (x, y, size) = spots[i];
            let r = rand01(story.seed ^ 5, i as u64);
            let twinkle = 0.75 + 0.25 * ((self.ctx.wall * (0.7 + r as f64) + 30.0 * r as f64).sin() as f32);
            let seen = match over {
                Some(tau) => clamp01f((tau - 1.4 * r) / 0.7),
                // Out of the way of what's being sung.
                None => clamp01f(((y - self.ctx.anchor.1).abs() / self.ctx.h - 0.14) * 7.0) * clamp01((until - star.at) / 0.2),
            };
            let a = alpha * seen * twinkle;
            if a <= 0.01 {
                continue;
            }
            let theme = self.ctx.theme;
            let mut spec = WordSpec::new(&star.text, W_BOLD, size, x, y, theme.passive.with_alpha(a * 0.85));
            (spec.clamp, spec.fx) = (false, over.is_some());
            self.word(spec);
            if let Some(dot) = PathBuilder::from_circle(0.0, 0.0, 0.085) {
                let ts = Transform::from_translate(x + self.drift.0, y - size * 0.85 + self.drift.1).pre_scale(size * (0.8 + r), size * (0.8 + r));
                self.shape(dot, ts, theme.active.with_alpha(a));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Vinyl: the record turns, and the word being sung is under the needle.

    pub(super) fn vinyl(&mut self, pr: &Preset, ly: &Lyrics, idx: usize, exit: f32) {
        let line = &ly.lines[idx];
        let parts = &self.ctx.story.parts;
        let tau = self.ctx.t - line.start;
        let on = idx > 0 && parts[idx - 1].on;
        let come = if on { 1.0 } else { ease_out_cubic(clamp01(tau / 0.55)) };
        let alpha = exit_alpha(exit) * self.opacity() * come;
        let (ax, ay) = self.ctx.anchor;
        // About half as high as the screen, and as large as fits in a corner.
        let big = (self.ctx.h.min(self.ctx.w) * 0.475).min(self.ctx.base * 3.2) * lerp(0.86, 1.0, come);
        let size = (self.ctx.base * 0.66 * pr.size).min(big * 0.16);
        let outer = big - size * 0.95;
        let q = if on { ease_in_out(clamp01(tau / 0.5)) } else { 1.0 };
        // How far each line's groove has run, in ems, and how much that turns the record.
        let turned = |b: &mut Self, line: &Line| b.run(line, pr.weight, size, outer);
        let (own, sung) = turned(self, line);
        let turn = sung * own.0 / outer;

        self.record(big, turn, alpha);
        for age in 0..3usize {
            let Some(i) = idx.checked_sub(age).filter(|i| (*i..idx).all(|j| parts[j].on)) else { break };
            let l = &ly.lines[i];
            let place = age as f32 - 1.0 + q;
            let (own, sung) = turned(self, l);
            // Lines before go on turning with the record.
            let at = if age == 0 { sung * own.0 / outer } else { sung * own.0 / outer + turn };
            let r = outer - size * 1.2 * place.max(-0.6);
            let seen = match age {
                0 => q,
                1 => lerp(1.0, 0.5, q),
                _ => 0.5 * (1.0 - q),
            };
            if seen <= 0.01 || r < size {
                continue;
            }
            for (k, w) in l.words.iter().enumerate() {
                let color = if age == 0 && self.current(l, k) { self.ctx.theme.active } else { self.ctx.theme.box_text };
                // A groove further in is shorter, and its words smaller.
                let size = own.0 * r / outer;
                // It's cut into the record as it's sung.
                let cut = if l.whole { 1.0 } else { clamp01((self.ctx.t - w.start) / 0.2) };
                let mut spec = WordSpec::new(&w.text, pr.weight, size, ax, ay, color.with_alpha(alpha * seen * cut));
                (spec.clamp, spec.flat) = (false, true);
                spec.sing = if age == 0 { sing(w, self.ctx.t_sing) } else { None };
                let x = own.1[k];
                let pose = |_: usize, _: usize, cx: f32| {
                    let a = (x + cx) * size / r - at;
                    let mut p = Pose::REST;
                    (p.dx, p.dy, p.rot) = (r / size * a.sin() - cx, -r / size * a.cos(), a.to_degrees());
                    // It ends before it meets itself.
                    p.alpha = clamp01f((PI * 0.97 - a.abs()) * 5.0);
                    p
                };
                self.letters(spec, &pose);
            }
        }
    }

    /// A line as it runs in a groove `r` wide: its size, where the middle of each word is, and how
    /// much of it has been sung. All but the size in ems.
    fn run(&mut self, line: &Line, weight: u16, size: f32, r: f32) -> ((f32, Vec<f32>), f32) {
        let (mut x, mut at, mut sung) = (0.0, Vec::new(), 0.0);
        let t = self.ctx.t_sing;
        for (i, w) in line.words.iter().enumerate() {
            let wide = self.fonts.letters(&w.text, weight).advance;
            at.push(x + wide / 2.0);
            let next = line.words.get(i + 1).map_or(w.end, |n| n.start.max(w.start + 0.05));
            if t >= w.start {
                sung = x + (wide + 0.4) * clamp01((t - w.start) / (next - w.start).max(0.05));
            }
            x += wide + 0.4;
        }
        ((size.min(r * TAU * 0.86 / x.max(1.0)), at), sung)
    }

    fn record(&mut self, big: f32, turn: f32, alpha: f32) {
        let theme = self.ctx.theme;
        let to = Transform::from_translate(self.ctx.anchor.0 + self.drift.0, self.ctx.anchor.1 + self.drift.1).pre_scale(big, big);
        let circle = |r: f32| PathBuilder::from_circle(0.0, 0.0, r);
        if let Some(disc) = circle(1.0) {
            let shadow = self.ctx.cfg.shadow.then(|| (theme.shadow.mul_alpha(alpha), 0.0, big * 0.03));
            self.push(Item::Shape { path: Arc::new(disc), ts: to, color: theme.box_fill.lerp(theme.extrude, 0.55).with_alpha(alpha * 0.94), shadow, gradient: None, glow: None, stroke: None });
        }
        let mut grooves = PathBuilder::new();
        (0..15).for_each(|i| grooves.push_circle(0.0, 0.0, 0.4 + 0.04 * i as f32));
        if let Some(path) = grooves.finish().and_then(|p| stroke_fill(p, 0.003)) {
            self.shape(path, to, theme.box_text.with_alpha(alpha * 0.13));
        }
        // The light on it stays where it is while it turns.
        let mut shine = PathBuilder::new();
        for a in [-0.95f32, -0.95 + PI] {
            shine.move_to(0.0, 0.0);
            (0..=6).map(|i| a + 0.055 * i as f32).for_each(|a| shine.line_to(0.99 * a.cos(), 0.99 * a.sin()));
            shine.close();
        }
        if let Some(path) = shine.finish() {
            self.shape(path, to, theme.box_text.with_alpha(alpha * 0.06));
        }
        let label = to.pre_rotate(-turn.to_degrees() - (self.ctx.wall * 24.0 % 360.0) as f32);
        if let Some(path) = circle(0.3) {
            self.shape(path, label, theme.active.with_alpha(alpha));
        }
        // Marks to see it turn by.
        let mut marks = PathBuilder::new();
        for (r, from) in [(0.24f32, 0.2f32), (0.19, 0.5), (0.24, 0.2 + PI)] {
            (0..=10).map(|i| from + 0.12 * i as f32).enumerate().for_each(|(i, a)| if i == 0 { marks.move_to(r * a.cos(), r * a.sin()) } else { marks.line_to(r * a.cos(), r * a.sin()) });
        }
        if let Some(path) = marks.finish().and_then(|p| stroke_fill(p, 0.014)) {
            self.shape(path, label, theme.box_fill.with_alpha(alpha * 0.55));
        }
        if let Some(path) = circle(0.028) {
            self.shape(path, to, theme.box_fill.with_alpha(alpha));
        }
    }

    // -----------------------------------------------------------------------
    // Duet: each voice has a side, and stays there while the other answers.

    pub(super) fn duet(&mut self, pr: &Preset, ly: &Lyrics, idx: usize, exit: f32) {
        let alpha = exit_alpha(exit) * self.opacity();
        let e = ease_out_cubic(clamp01((self.ctx.t - ly.lines[idx].start) / 0.4));
        for age in (0..3usize).rev() {
            let Some(i) = idx.checked_sub(age).filter(|i| (*i..idx).all(|j| self.ctx.story.parts[j].on)) else { continue };
            let line = &ly.lines[i];
            // It stays until its own voice goes on, for one line of the other's.
            let answered = |j: usize| ly.lines[j].other != ly.lines[j + 1].other;
            let (seen, up) = match age {
                0 => (1.0, 0.0),
                1 if answered(i) => (lerp(1.0, 0.4, e), 0.0),
                1 => (1.0 - e, e),
                _ if answered(i) => (0.4 * (1.0 - e), if answered(i + 1) { e } else { 0.0 }),
                _ => continue,
            };
            if seen <= 0.01 {
                continue;
            }
            let side = if line.other { 1.0f32 } else { -1.0 };
            let size = self.ctx.base * 1.02 * pr.size;
            let at = (self.ctx.anchor.0 + side * self.ctx.w * 0.445, self.ctx.anchor.1 + side * self.ctx.h * 0.07 - up * size);
            let page = self.page(line, pr.weight, size, self.ctx.w * 0.41, at, side);
            for (k, w) in line.words.iter().enumerate().filter(|(_, w)| w.start <= self.ctx.t) {
                let q = ease_out_quart(clamp01((self.ctx.t - w.start) / 0.42));
                let color = if line.other { self.ctx.theme.passive } else { self.ctx.theme.active };
                let own = if age == 0 && !self.current(line, k) { 0.82 } else { 1.0 };
                let (x, y) = page.words[k];
                let mut spec = WordSpec::new(&w.text, pr.weight, page.size, x + side * (1.0 - q) * size * 2.4, y, color.with_alpha(alpha * seen * q * own));
                spec.skew = -side * 0.35 * (1.0 - q);
                spec.clamp = false;
                spec.sing = sing(w, self.ctx.t_sing).filter(|_| !line.whole);
                self.word(spec);
            }
            // A line down its side, for as long as it's the one that sings.
            if age == 0 {
                let (w, h) = (size * 0.07, page.high * 0.85 * e);
                if let Some(bar) = super::round_rect(-w / 2.0, -h / 2.0, w, h, w / 2.0) {
                    let ts = Transform::from_translate(at.0 + side * size * 0.32 + self.drift.0, at.1 + self.drift.1);
                    self.shape(bar, ts, self.ctx.theme.active.with_alpha(alpha * 0.8));
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Solo: one word, let go of from above.

    pub(super) fn solo(&mut self, pr: &Preset, line: &Line, exit: f32) {
        const FALL: f64 = 0.2;
        let Some(w) = line.words.first() else { return };
        let (ax, ay) = self.ctx.anchor;
        let tau = self.ctx.t - w.start;
        let alpha = exit_alpha(exit) * self.opacity();
        let adv = self.measure(&w.text, pr.weight, 1.0) * held_stretch(w, self.ctx.t_sing);
        let size = (self.ctx.base * 3.4).min(self.ctx.w * 0.86 / adv.max(0.1)).min(self.ctx.h * 0.6);
        let q = clamp01(tau / FALL);
        let landed = (tau - FALL).max(0.0);
        // It gives when it lands, and shakes a little.
        let give = if q >= 1.0 { 1.0 - spring(landed, 21.0, 0.2) } else { -0.22 };
        if q >= 1.0 {
            self.dust(ax, ay + size * 0.42, adv * size, size, landed as f32, alpha);
        }
        let mut spec = WordSpec::new(&w.text, pr.weight, size, ax, ay - (1.0 - q * q) * self.ctx.h * 0.62 + size * 0.1 * give.max(0.0), self.ctx.theme.active.with_alpha(alpha * clamp01f(q * 4.0)));
        (spec.sx, spec.sy) = (1.0 + 0.1 * give, 1.0 - 0.24 * give);
        spec.stretch = held_stretch(w, self.ctx.t_sing);
        spec.extrude = true;
        if q < 1.0 {
            spec.ghosts = Some((0.0, -0.26, 3));
        }
        self.word(spec);
    }

    /// What a word throws up on both sides when it lands.
    pub(super) fn dust(&mut self, cx: f32, y: f32, wide: f32, size: f32, tau: f32, alpha: f32) {
        let q = clamp01f(tau / 0.7);
        if q >= 1.0 {
            return;
        }
        let Some(dot) = PathBuilder::from_circle(0.0, 0.0, 1.0).map(Arc::new) else { return };
        for i in 0..22u64 {
            let r = |salt: u64| rand01(0xD5 ^ salt, i);
            let side = if i % 2 == 0 { -1.0 } else { 1.0 };
            let e = ease_out_expo(q);
            let x = cx + side * (wide * (0.2 + 0.3 * r(1)) + size * e * (0.3 + 1.3 * r(2)));
            let up = size * (e * (0.1 + 0.5 * r(3)) - 0.35 * q * q);
            let big = size * (0.018 + 0.035 * r(4)) * (1.0 - 0.5 * q);
            let ts = Transform::from_translate(x + self.drift.0, y - up + self.drift.1).pre_scale(big, big);
            self.push(Item::Shape { path: dot.clone(), ts, color: self.ctx.theme.passive.with_alpha(alpha * 0.7 * (1.0 - q)), shadow: None, gradient: None, glow: None, stroke: None });
        }
    }

    // -----------------------------------------------------------------------
    // After the last line.

    /// What's left of the song `tau` seconds after its last line. Whether anything is.
    pub(super) fn farewell(&mut self, tau: f32) -> bool {
        let alpha = self.opacity() * clamp01f(tau / 0.6) * clamp01f((FAREWELL as f32 - tau) / 0.9);
        if !self.ctx.story.sky.is_empty() {
            self.sky(f64::INFINITY, alpha, Some(tau));
            return true;
        }
        self.poster(tau, alpha)
    }

    /// The words the song keeps coming back to, set as a poster.
    fn poster(&mut self, tau: f32, alpha: f32) -> bool {
        let story = self.ctx.story;
        if story.most.len() < 4 {
            return false;
        }
        // One word, then two, and three in the rows below.
        let mut set: Vec<&[String]> = Vec::new();
        let mut rest = &story.most[..];
        while !rest.is_empty() {
            let n = (set.len() + 1).min(3).min(rest.len());
            // One left over goes along with those before.
            let n = if rest.len() - n == 1 && n < 3 { n + 1 } else { n };
            let (row, more) = rest.split_at(n);
            set.push(row);
            rest = more;
        }
        const SPACE: f32 = 0.28;
        let weight = crate::lyricwall::text::W_BLACK;
        let ems: Vec<f32> = set.iter().map(|r| r.iter().map(|w| self.measure(w, weight, 1.0)).sum::<f32>() + SPACE * (r.len() as f32 - 1.0)).collect();
        let high: f32 = ems.iter().map(|em| 1.0 / em).sum();
        let wide = (self.ctx.w * 0.62).min(self.ctx.h * 0.8 / high.max(0.01));
        let mut y = self.ctx.anchor.1 - wide * high / 2.0;
        let mut k = 0;
        for (r, row) in set.iter().enumerate() {
            let size = wide / ems[r];
            y += size / 2.0;
            let mut x = self.ctx.anchor.0 - wide / 2.0;
            // One word in each row is in the accent.
            let lit = if r == 0 { 0 } else { (mix64(story.seed ^ r as u64) % row.len() as u64) as usize };
            for (i, w) in row.iter().enumerate() {
                let own = self.measure(w, weight, size);
                let q = ease_out_quart(clamp01f((tau - 0.14 * k as f32) / 0.7));
                let side = if r % 2 == 0 { -1.0 } else { 1.0 };
                let color = if i == lit { self.ctx.theme.active } else { self.ctx.theme.passive };
                let mut spec = WordSpec::new(w, weight, size, x + own / 2.0 + side * (1.0 - q) * wide * 0.16, y, color.with_alpha(alpha * q));
                spec.clamp = false;
                self.word(spec);
                x += own + SPACE * size;
                k += 1;
            }
            y += size / 2.0;
        }
        true
    }
}

/// Which letter of `left` each of `spots` is made of: the nearest that's the same, once each.
fn matched(left: &[Spot], spots: &[Spot]) -> Vec<Option<usize>> {
    let mut taken = vec![false; left.len()];
    spots
        .iter()
        .map(|s| {
            let far = |o: &Spot| (o.x - s.x).hypot(o.y - s.y);
            let best = (0..left.len()).filter(|&i| !taken[i] && s.letter != '\0' && left[i].letter == s.letter).min_by(|a, b| far(&left[*a]).total_cmp(&far(&left[*b])))?;
            taken[best] = true;
            Some(best)
        })
        .collect()
}

/// A letter as stars: three lots of them, to twinkle apart, and the lines from one to the next.
#[derive(Debug)]
pub struct StarLetter {
    /// Its middle, from the word's.
    pub cx: f32,
    pub stars: [Option<Arc<Path>>; 3],
    pub lines: Option<Arc<Path>>,
}

impl StarLetter {
    pub fn new(path: Option<&Path>, cx: f32) -> Self {
        let outlines = path.map(|p| p.points(0.2)).unwrap_or_default();
        let mut stars = [PathBuilder::new(), PathBuilder::new(), PathBuilder::new()];
        let mut lines = PathBuilder::new();
        let mut n = 0u64;
        for o in &outlines {
            for (i, (x, y)) in o.iter().enumerate() {
                let big = rand01(cx.to_bits() as u64, n);
                stars[(n % 3) as usize].push_circle(*x, *y, 0.017 + 0.024 * big * big);
                if i == 0 { lines.move_to(*x, *y) } else { lines.line_to(*x, *y) }
                n += 1;
            }
            lines.close();
        }
        Self { cx, stars: stars.map(|s| s.finish().map(Arc::new)), lines: lines.finish().and_then(|p| stroke_fill(p, 0.012)).map(Arc::new) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spots(text: &str, y: f32) -> Vec<Spot> {
        text.chars().enumerate().map(|(i, letter)| Spot { letter, of: (0, i), x: i as f32, y }).collect()
    }

    #[test]
    fn letters_are_used_again_once_each() {
        let (left, next) = (spots("gece", 0.0), spots("gelene", 1.0));
        let used = matched(&left, &next);
        assert_eq!(used, [Some(0), Some(1), None, Some(3), None, None]);
    }

    #[test]
    fn rows_are_as_even_as_they_can_be() {
        assert_eq!(rows(&[3.0, 3.0, 3.0, 1.0], 0.3, 10.0), [vec![0, 1], vec![2, 3]]);
        assert_eq!(rows(&[3.0, 3.0], 0.3, 10.0), [vec![0, 1]]);
        assert_eq!(rows(&[12.0, 3.0], 0.3, 10.0), [vec![0], vec![1]]);
    }
}
