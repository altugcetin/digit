//! Layout engines. Each draws one preset for a line (or a flowing group of
//! lines) at the current song time.

use std::f32::consts::PI;

use crate::lyricwall::geom::{PathBuilder, Transform};

use crate::lyricwall::color::Rgba;
use crate::lyricwall::lyrics::{Line, Word};
use crate::lyricwall::text::{W_BLACK, W_BOLD, W_HEAVY};

use super::presets::{Align, Enter, Exit, Layout, Letter, Preset};
use super::{
    Builder, Deco, ENTER, Item, Pose, WordSpec, clamp01, clamp01f, ease_in_out, ease_out_back, ease_out_bounce,
    ease_out_cubic, ease_out_elastic, ease_out_expo, ease_out_quart, held_stretch, lerp, rand01, repeat_tilt,
    rock_angle, sing, stroke_fill, tape_path, wobble, word_key,
};

/// Entrance pose of a word: offsets in em, rotation in degrees.
#[derive(Clone, Copy)]
struct EnterPose {
    dx: f32,
    dy: f32,
    rot: f32,
    scale: f32,
    sx: f32,
    sy: f32,
    skew: f32,
    alpha: f32,
    pivot_y: f32,
}

impl EnterPose {
    const REST: EnterPose =
        EnterPose { dx: 0.0, dy: 0.0, rot: 0.0, scale: 1.0, sx: 1.0, sy: 1.0, skew: 0.0, alpha: 1.0, pivot_y: 0.0 };
}

/// `e` is the 0..1 progress over `ENTER`, `tau` the seconds since the word began.
fn enter_pose(kind: Enter, e: f32, tau: f64, key: u64) -> EnterPose {
    let q = ease_out_quart(e);
    let fade = clamp01f(e * 3.0);
    let mut p = EnterPose::REST;
    match kind {
        Enter::Rise => {
            p.dy = (1.0 - q) * 0.6;
            p.alpha = q;
        }
        Enter::Fade => p.alpha = q,
        Enter::Drop => {
            p.dy = -(1.0 - q) * 0.9;
            p.alpha = q;
        }
        Enter::ZoomBig => {
            p.scale = lerp(2.0, 1.0, q);
            p.alpha = q;
        }
        Enter::ZoomSmall => {
            p.scale = lerp(0.25, 1.0, ease_out_back(e).max(0.0));
            p.alpha = fade;
        }
        Enter::SlideLeft => {
            p.dx = -(1.0 - q) * 3.0;
            p.alpha = q;
        }
        Enter::SlideRight => {
            p.dx = (1.0 - q) * 3.0;
            p.alpha = q;
        }
        Enter::SlideAlt => {
            p.dx = (1.0 - q) * 3.0 * if key % 2 == 0 { -1.0 } else { 1.0 };
            p.alpha = q;
        }
        Enter::Spin => {
            p.rot = -(1.0 - q) * 200.0;
            p.scale = lerp(0.4, 1.0, q);
            p.alpha = q;
        }
        Enter::Flip => {
            p.sx = ease_out_back(e).max(0.02);
            p.alpha = clamp01f(e * 4.0);
        }
        Enter::Elastic => {
            let el = ease_out_elastic(e).max(0.05);
            p.sy = el;
            p.sx = (1.0 / el.sqrt()).clamp(0.7, 1.4);
            p.alpha = clamp01f(e * 4.0);
        }
        Enter::Bounce => {
            let b = ease_out_bounce(e);
            p.dy = -(1.0 - b) * 2.4;
            // Squash on each impact.
            let impact = (1.0 - (e * PI * 3.0).sin().abs()) * (1.0 - e);
            p.sy = 1.0 - 0.22 * impact;
            p.sx = 1.0 + 0.16 * impact;
            p.alpha = clamp01f(e * 5.0);
        }
        Enter::Stamp => {
            let s = ease_out_expo(e);
            p.scale = lerp(2.6, 1.0, s);
            p.rot = lerp(-14.0, -4.0 + rand01(key, 3) * 8.0, s);
            p.alpha = clamp01f(e * 4.0);
            if e >= 1.0 && tau < 0.5 {
                // Little shake after the slam.
                let k = (1.0 - (tau as f32 - ENTER as f32).max(0.0) / 0.18).max(0.0);
                p.dx = wobble(tau, 1.0) * 0.05 * k;
                p.dy = wobble(tau, 7.0) * 0.04 * k;
            }
        }
        Enter::Swing => {
            p.pivot_y = -1.35;
            let tau = tau as f32;
            p.rot = 38.0 * (-2.0 * tau).exp() * (7.5 * tau).cos();
            p.alpha = clamp01f(tau * 6.0);
        }
        Enter::Curtain => {
            p.sy = ease_out_cubic(e).max(0.02);
            p.alpha = fade;
        }
        Enter::Skew => {
            p.skew = (1.0 - q) * 0.9;
            p.dx = -(1.0 - q) * 1.2;
            p.alpha = q;
        }
        Enter::Neon => {
            // Flicker on like a neon tube.
            const PATTERN: [f32; 10] = [1.0, 0.0, 0.9, 0.1, 0.0, 1.0, 0.3, 1.0, 0.6, 1.0];
            let i = (tau * 22.0) as usize;
            p.alpha = if i < PATTERN.len() { PATTERN[i] } else { 1.0 };
        }
        Enter::Glitch | Enter::Punch | Enter::Ticker => p.alpha = fade,
        Enter::Flash => {
            p.scale = lerp(1.25, 1.0, ease_out_expo(e));
            p.alpha = clamp01f(e * 6.0);
        }
        Enter::Burst => {
            p.scale = lerp(0.35, 1.0, ease_out_back(e).max(0.0));
            p.alpha = fade;
        }
        Enter::Heartbeat => {
            // "lub-dub": a strong beat, a softer echo, then rest.
            let phase = (tau as f32).rem_euclid(0.62) / 0.62;
            let pulse = if phase < 0.16 {
                (phase / 0.16 * PI).sin()
            } else if (0.24..0.38).contains(&phase) {
                0.6 * ((phase - 0.24) / 0.14 * PI).sin()
            } else {
                0.0
            };
            p.scale = lerp(0.6, 1.0, ease_out_back(e).max(0.0)) * (1.0 + 0.13 * pulse);
            p.alpha = fade;
        }
    }
    p
}

impl Builder<'_, '_> {
    fn apply_enter(&self, spec: &mut WordSpec, p: EnterPose) {
        spec.cx += p.dx * spec.size;
        spec.cy += p.dy * spec.size;
        spec.rot += p.rot;
        spec.size *= p.scale;
        spec.sx *= p.sx;
        spec.sy *= p.sy;
        spec.skew += p.skew;
        spec.pivot_y = p.pivot_y;
        spec.color = spec.color.mul_alpha(p.alpha);
    }

    // -----------------------------------------------------------------------
    // Column & path family: every started word pushes all older words along
    // the path by its own eased progress, so motion stays continuous no matter
    // how fast words follow each other.

    pub(super) fn column(&mut self, pr: &Preset, lines: &[Line], seed: u64, exit: f32) {
        let t = self.ctx.t;
        let tsg = self.ctx.t_sing;
        let words: Vec<(&Word, usize, bool)> = lines
            .iter()
            .enumerate()
            .flat_map(|(li, l)| l.words.iter().enumerate().map(move |(i, w)| (w, li, i == 0)))
            .collect();
        let Some(last) = words.iter().rposition(|(w, _, _)| w.start <= t) else { return };

        let e: Vec<f32> = words[..=last].iter().map(|(w, _, _)| clamp01((t - w.start) / ENTER)).collect();
        let q: Vec<f32> = e.iter().map(|x| ease_out_quart(*x)).collect();
        let mut slot = vec![0.0f32; last + 1];
        let mut acc = 0.0;
        for j in (0..=last).rev() {
            slot[j] = acc - (1.0 - q[j]);
            acc += q[j];
            if words[j].2 && j > 0 && pr.layout == Layout::Column {
                acc += 0.45 * q[j]; // a little air between lines
            }
        }

        let p = pr.col;
        let size = self.ctx.base * p.size * pr.size;
        let (ax, mut ay) = self.ctx.anchor;
        if pr.layout == Layout::Column {
            // Keep the column's top inside the screen.
            ay = ay.max(self.ctx.h * 0.06 + size * 2.6);
        }
        let base_y = ay + size * p.drop;
        let alpha_k = super::exit_alpha(exit) * self.opacity();

        if pr.rock != 0.0 {
            let ws: Vec<&Word> = words.iter().map(|w| w.0).collect();
            let ang = rock_angle(&ws, t, pr.rock);
            self.group = Transform::from_rotate_at(ang, ax, ay).post_concat(self.group);
        }

        // Cumulative y for integer slots -1..=5 from the per-slot row heights.
        let row = |s: f32| size * p.sample(s).0 * 0.95 * p.leading;
        let mut ys = [0.0f32; 7];
        ys[0] = (row(0.0) + row(-1.0)) / 2.0;
        for k in 1..6 {
            ys[k + 1] = ys[k] - (row(k as f32 - 1.0) + row(k as f32)) / 2.0;
        }
        let slot_y = |s: f32| {
            let s = s.clamp(-1.0, 5.0);
            let i = (s.floor() as i32 + 1).clamp(0, 6) as usize;
            let j = (i + 1).min(6);
            lerp(ys[i], ys[j], s - s.floor())
        };
        let wall = self.ctx.wall as f32;

        let draw = |b: &mut Self, w: &Word, li: usize, s: f32, e: f32, extra_alpha: f32| {
            if s > p.max_slot + 1.0 {
                return;
            }
            let (scale, alpha) = p.sample(s);
            let alpha = alpha * extra_alpha * alpha_k;
            if alpha <= 0.003 {
                return;
            }
            let key = word_key(w);
            let ws = size * scale;
            // Position along the layout's path.
            let (mut x, y, mut rot) = match pr.layout {
                Layout::Arc => {
                    let r = size * 3.6;
                    let phi = -s * 0.42;
                    (ax + r * phi.sin(), ay + r - r * phi.cos(), phi.to_degrees())
                }
                Layout::Spiral => {
                    let phi = s * 1.15 + wall * 0.12;
                    let r = size * 1.25 * s.max(0.0).powf(0.9);
                    (ax + r * phi.cos(), ay + r * phi.sin(), phi.sin() * 18.0)
                }
                Layout::Diagonal => (ax - s * size * 1.15, ay + size * 0.9 - s * size * 0.85, 0.0),
                _ => (ax, base_y + slot_y(s), 0.0),
            };
            match pr.align {
                Align::Center => {}
                Align::Left => {
                    let wpx = b.measure(&w.text, pr.weight, ws);
                    x = ax - size * 2.4 + wpx / 2.0;
                }
                Align::Zigzag => x += if key % 2 == 0 { -1.0 } else { 1.0 } * size * 0.9,
                Align::Chat => {
                    let wpx = b.measure(&w.text, pr.weight, ws);
                    let side = if li % 2 == 0 { -1.0 } else { 1.0 };
                    x = ax + side * (size * 2.6 - wpx / 2.0);
                }
            }
            if p.jitter > 0.0 && pr.align == Align::Center {
                x += (rand01(seed, key) - 0.5) * p.jitter * size;
            }
            if pr.tilt != 0.0 {
                rot += match pr.align {
                    Align::Zigzag => pr.tilt * if key % 2 == 0 { -1.0 } else { 1.0 },
                    _ if pr.layout == Layout::Diagonal => pr.tilt,
                    _ => pr.tilt * (rand01(seed, key + 11) * 2.0 - 1.0),
                };
            }
            rot += repeat_tilt(w, t);
            let deco = if p.box_prob > 0.0 && rand01(seed, key + 977) < p.box_prob { Deco::Tag } else { pr.deco };
            let boxed = matches!(deco, Deco::Tag | Deco::Pill | Deco::Card);
            let color = if boxed {
                b.ctx.theme.box_text
            } else {
                b.ctx.theme.active.lerp(b.ctx.theme.passive, s.clamp(0.0, 1.0))
            };
            let mut spec = WordSpec::new(&w.text, if s < 0.5 { pr.weight } else { p.w_passive }, ws, x, y, color.with_alpha(alpha));
            spec.rot = rot;
            spec.deco = deco;
            spec.icon = b.icon_for(&w.text).map(|i| (i, ease_out_cubic(e)));
            spec.sing = sing(w, tsg);
            spec.stretch = held_stretch(w, tsg);
            spec.extrude = pr.extrude;
            spec.glow = pr.glow;
            if pr.ghosts && e < 1.0 {
                spec.ghosts = Some((0.0, 0.22 * (1.0 - e), 3));
            }
            // Entrance of the words still settling (the slot already moves them).
            // Rise/zoom entrances come from the slot table; others are layered on.
            let own_enter = !matches!(pr.enter, Enter::Rise | Enter::ZoomSmall | Enter::ZoomBig);
            if own_enter && e < 1.0 {
                let mut pose = enter_pose(pr.enter, e, t - w.start, key);
                if pr.enter != Enter::Neon {
                    pose.alpha = 1.0;
                }
                b.apply_enter(&mut spec, pose);
            }
            b.word(spec);
        };

        for j in 0..=last {
            draw(self, words[j].0, words[j].1, slot[j].max(-1.0), e[j], 1.0);
        }
        // Thin/rock styles preview the upcoming word, tiny, under the current one.
        if p.preview > 0.0 && exit == 0.0 {
            if let Some((next, li, _)) = words.get(last + 1) {
                let lead = next.start - t;
                if lead <= p.preview && q[last] >= 0.98 {
                    draw(self, next, *li, -1.0, 1.0, clamp01((p.preview - lead) / 0.15));
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Rows family: the line wrapped into centered rows (or a justified poster,
    // or vertical words); per-letter animations follow the singer.

    pub(super) fn rows(&mut self, pr: &Preset, line: &Line, seed: u64, exit: f32) {
        let t = self.ctx.t;
        let tsg = self.ctx.t_sing;
        let words = &line.words;
        if !words.iter().any(|w| w.start <= t) {
            return;
        }
        let weight = pr.weight;
        let alpha_k = super::exit_alpha(exit) * self.opacity();
        let wall = self.ctx.wall;
        let (ax, ay) = self.ctx.anchor;
        let explode = if pr.exit == Exit::Explode { ease_in_out(exit) } else { 0.0 };

        if pr.layout == Layout::Vertical {
            let size = self.ctx.base * 0.95 * pr.size;
            let n_words = words.len() as f32;
            let col_w = size * 1.25;
            let longest = words.iter().map(|w| w.text.chars().count()).max().unwrap_or(1) as f32;
            let size = size.min(self.ctx.h * 0.86 / (longest * 1.05)).min(self.ctx.w * 0.86 / (n_words * 1.25));
            let col_w = col_w.min(size * 1.25);
            let x0 = ax - col_w * (n_words - 1.0) / 2.0;
            let (_, x0, ay) = self.fit(size, x0 + col_w * (n_words - 1.0) / 2.0, ay, col_w * n_words / 2.0, col_w * n_words / 2.0, longest * size * 0.55);
            let x0 = x0 - col_w * (n_words - 1.0) / 2.0;
            for (i, w) in words.iter().enumerate() {
                if w.start > t {
                    continue;
                }
                let active = line.whole || t < w.end || words.get(i + 1).is_none_or(|n| n.start > t);
                let color = if active { self.ctx.theme.active } else { self.ctx.theme.passive };
                let mut spec = WordSpec::new(&w.text, weight, size, x0 + col_w * i as f32, ay, color.with_alpha(alpha_k));
                spec.clamp = false;
                spec.sing = sing(w, tsg).filter(|_| !line.whole);
                let pr_p = w.progress(tsg);
                let seed_i = seed ^ i as u64;
                let pose = move |k: usize, n: usize, gcx: f32| {
                    let reveal = clamp01f(pr_p * n as f32 - k as f32 + 0.65);
                    let e = ease_out_back(reveal).max(0.0);
                    let mut p = Pose::REST;
                    p.dx = -gcx;
                    p.dy = (k as f32 - (n as f32 - 1.0) / 2.0) * 1.0 - (1.0 - e) * 0.6;
                    p.rot = (1.0 - e) * 20.0 * if rand01(seed_i, k as u64) < 0.5 { -1.0 } else { 1.0 };
                    p.alpha = clamp01f(reveal * 2.0);
                    p
                };
                self.letters(spec, &pose);
            }
            return;
        }

        let mut size = self.ctx.base * if pr.letter == Letter::Wave { 1.0 } else { 1.1 } * pr.size;
        let max_w = self.ctx.w * 0.78;
        let space = 0.32;
        let widths: Vec<f32> = words.iter().map(|w| self.fonts.letters(&w.text, weight).advance).collect();
        let widest = widths.iter().copied().fold(0.0f32, f32::max);
        if widest * size > max_w {
            size = max_w / widest;
        }
        // Greedy wrap in em units.
        let max_em = max_w / size * if pr.layout == Layout::Poster { 0.62 } else { 1.0 };
        let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
        let mut row_w = 0.0;
        for (i, w) in widths.iter().enumerate() {
            let add = if rows.last().unwrap().is_empty() { *w } else { space + w };
            if row_w + add > max_em && !rows.last().unwrap().is_empty() {
                rows.push(Vec::new());
                row_w = *w;
            } else {
                row_w += add;
            }
            rows.last_mut().unwrap().push(i);
        }
        let row_em: Vec<f32> = rows
            .iter()
            .map(|r| r.iter().map(|i| widths[*i]).sum::<f32>() + space * r.len().saturating_sub(1) as f32)
            .collect();
        // Poster: every row scaled to the same width.
        let mut row_size: Vec<f32> = row_em
            .iter()
            .map(|em| if pr.layout == Layout::Poster { (max_w * 0.8 / (em * size)).clamp(0.55, 2.4) * size } else { size })
            .collect();
        if pr.layout == Layout::Poster {
            // A long line has more rows than there's room for at that width.
            let k = (self.ctx.h * 0.88 / (row_size.iter().sum::<f32>() * 1.05)).min(1.0);
            row_size.iter_mut().for_each(|s| *s *= k);
        }
        let row_h: Vec<f32> = row_size.iter().map(|s| s * if pr.layout == Layout::Poster { 1.05 } else { 1.28 }).collect();
        let total_h: f32 = row_h.iter().sum();
        let (_, ax, ay) = self.fit(size, ax, ay, max_w / 2.0, max_w / 2.0, total_h / 2.0);

        let mut y = ay - total_h / 2.0;
        for (r, row) in rows.iter().enumerate() {
            let rs = row_size[r];
            y += row_h[r] / 2.0;
            let mut x = ax - row_em[r] * rs / 2.0;
            for &i in row {
                let w = &words[i];
                let wpx = widths[i] * rs;
                let cx = x + wpx / 2.0;
                x += wpx + space * rs;
                if w.start > t {
                    continue;
                }
                let active = line.whole || t < w.end || words.get(i + 1).is_none_or(|n| n.start > t);
                let color = if active { self.ctx.theme.active } else { self.ctx.theme.passive };
                let mut spec = WordSpec::new(&w.text, weight, rs, cx, y, color.with_alpha(alpha_k));
                spec.clamp = false;
                spec.sing = sing(w, tsg).filter(|_| !line.whole);
                spec.outline = pr.outline;
                spec.rot = repeat_tilt(w, t);
                let tau = t - w.start;
                let e = clamp01(tau / ENTER);
                if active && !line.whole {
                    spec.deco = pr.deco;
                    spec.deco_k = ease_out_cubic(clamp01(tau / 0.35));
                }
                let progress = w.progress(tsg);
                let seed_i = seed ^ i as u64;
                if pr.layout == Layout::Poster {
                    let pose = enter_pose(pr.enter, e, tau, seed_i);
                    self.apply_enter(&mut spec, pose);
                    self.word(spec);
                    continue;
                }
                let wave_amp = if active { 0.2 } else { 0.07 };
                let letter = pr.letter;
                let pose = move |k: usize, n: usize, gcx: f32| -> Pose {
                    let reveal = clamp01f(progress * n as f32 - k as f32 + 0.65);
                    let mut p = Pose::REST;
                    match letter {
                        Letter::None => p.alpha = clamp01f(e * 3.0),
                        Letter::Drop => {
                            let e = ease_out_back(reveal).max(0.0);
                            let side = if rand01(seed_i, k as u64) < 0.5 { -1.0 } else { 1.0 };
                            p.dy = -(1.0 - e) * 0.7;
                            p.rot = (1.0 - e) * 22.0 * side;
                            p.sx = lerp(1.5, 1.0, e);
                            p.sy = p.sx;
                            p.alpha = clamp01f(reveal * 2.0);
                        }
                        Letter::Rise => {
                            let e = ease_out_cubic(reveal);
                            p.dy = (1.0 - e) * 0.8;
                            p.alpha = clamp01f(reveal * 2.0);
                        }
                        Letter::Rain => {
                            let e = ease_out_bounce(reveal);
                            p.dy = -(1.0 - e) * 3.0;
                            p.alpha = clamp01f(reveal * 3.0);
                        }
                        Letter::Typewriter => {
                            p.alpha = if progress * n as f32 > k as f32 || tau > 0.0 && k == 0 { 1.0 } else { 0.0 };
                        }
                        Letter::Scramble => {
                            if (k as f32) >= progress * n as f32 {
                                const POOL: &[char] = &['#', '%', '&', '@', 'X', 'Z', 'Q', 'K', '§', '?', '*', 'R'];
                                let tick = (wall * 18.0) as u64;
                                p.swap = Some(POOL[(rand01(seed_i ^ tick, k as u64) * POOL.len() as f32) as usize % POOL.len()]);
                                p.alpha = 0.55;
                            }
                        }
                        Letter::Spin => {
                            let e = ease_out_cubic(reveal);
                            p.rot = (1.0 - e) * 360.0;
                            p.sx = lerp(0.3, 1.0, e);
                            p.sy = p.sx;
                            p.alpha = clamp01f(reveal * 2.0);
                        }
                        Letter::Jelly => {
                            let sy = 1.0 + 0.12 * ((wall * 9.0) as f32 + k as f32 * 0.8).sin();
                            p.sy = sy;
                            p.sx = 1.0 / sy;
                            p.dy = (1.0 - sy) * 0.4;
                            p.alpha = clamp01f(reveal * 2.0);
                        }
                        Letter::Ripple => {
                            let d = (k as f32 - progress * n as f32).abs();
                            let amp = if active { 0.3 * (-d * 0.5).exp() } else { 0.03 };
                            p.dy = -amp * ((wall * 10.0) as f32 - k as f32 * 0.9).sin().abs();
                            p.alpha = clamp01f(reveal * 2.0).max(0.25);
                        }
                        Letter::Wave => {
                            let since = clamp01(tau / 0.2);
                            p.dy = ((wall * 4.2) as f32 - (cx / rs + gcx * 0.9)).sin() * wave_amp - (1.0 - since) * 0.4;
                            p.rot = ((wall * 4.2) as f32 - k as f32 * 0.55).cos() * if active { 6.0 } else { 2.0 };
                            p.alpha = since;
                        }
                        Letter::Assemble | Letter::Accordion => p.alpha = 1.0,
                    }
                    if explode > 0.0 {
                        let rx = rand01(seed_i, k as u64 + 50) - 0.5;
                        let ry = rand01(seed_i, k as u64 + 90) - 0.5;
                        p.dx += rx * 8.0 * explode;
                        p.dy += ry * 6.0 * explode + explode * 1.5;
                        p.rot += rx * 260.0 * explode;
                    }
                    p
                };
                if matches!(pr.letter, Letter::None) && !pr.outline {
                    let mut enter = Enter::Rise;
                    // A style of one word at a time, for all of a line.
                    if pr.layout == Layout::Focus {
                        enter = pr.enter;
                        (spec.glow, spec.mirror) = (pr.glow, pr.mirror && rows.len() == 1);
                        spec.ghosts = (pr.ghosts && e < 1.0).then(|| (0.0, 0.3 * (1.0 - e), 3));
                    }
                    let pose = enter_pose(enter, e, tau, seed_i);
                    self.apply_enter(&mut spec, pose);
                    self.word(spec);
                } else {
                    let typed_cursor = pr.letter == Letter::Typewriter && active;
                    let left = cx - wpx / 2.0;
                    self.letters(spec, &pose);
                    if typed_cursor {
                        // Blinking caret after the last typed letter.
                        if (wall * 2.4).fract() < 0.6 {
                            let caret_x = left + wpx * progress + rs * 0.06;
                            let h = rs * 0.95;
                            if let Some(path) = super::round_rect(0.0, 0.0, rs * 0.07, h, rs * 0.02) {
                                let ts = Transform::from_translate(caret_x + self.drift.0, y - h * 0.62 + self.drift.1);
                                self.shape(path, ts, self.ctx.theme.active.with_alpha(alpha_k));
                            }
                        }
                    }
                }
            }
            y += row_h[r] / 2.0;
        }
    }

    // -----------------------------------------------------------------------
    // Focus family: one big word at a time.

    pub(super) fn focus(&mut self, pr: &Preset, line: &Line, seed: u64, exit: f32) {
        let t = self.ctx.t;
        let tsg = self.ctx.t_sing;
        let words = &line.words;
        let Some(a) = words.iter().rposition(|w| w.start <= t) else { return };
        let (ax, ay) = self.ctx.anchor;
        let alpha_k = super::exit_alpha(exit) * self.opacity();
        let w = &words[a];
        let tau = t - w.start;
        let e = clamp01(tau / ENTER);
        let key = word_key(w);

        let mut size = self.ctx.base * 2.1 * pr.size;
        let adv = self.measure(&w.text, pr.weight, 1.0) * held_stretch(w, tsg);
        let pad = if matches!(pr.deco, Deco::Card | Deco::Tag | Deco::Stamp) { 1.1 } else { 0.0 };
        let max_w = self.ctx.w * 0.84;
        if (adv + pad) * size > max_w {
            size = max_w / (adv + pad);
        }

        match pr.enter {
            Enter::Punch => return self.punch(w, words.get(a.wrapping_sub(1)), size, alpha_k, pr),
            Enter::Glitch => return self.glitch(words, a, size, seed, alpha_k),
            _ => {}
        }

        // Context: the previous words, small, above.
        if pr.caption && a > 0 {
            let ctx_text = words[a.saturating_sub(3)..a].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            let mut spec = WordSpec::new(&ctx_text, W_BOLD, size * 0.28, ax, ay - size * 0.95, self.ctx.theme.passive.with_alpha(alpha_k * 0.9));
            spec.fx = false;
            self.word(spec);
        }

        // The previous word leaves.
        if a > 0 {
            let f = clamp01(tau / 0.22);
            if f < 1.0 {
                let pw = &words[a - 1];
                let mut ps = self.ctx.base * 2.1 * pr.size;
                let padv = self.measure(&pw.text, pr.weight, 1.0);
                if (padv + pad) * ps > max_w {
                    ps = max_w / (padv + pad);
                }
                let fe = ease_out_cubic(f);
                let mut spec = WordSpec::new(&pw.text, pr.weight, ps, ax, ay, self.ctx.theme.active.with_alpha(alpha_k * (1.0 - fe)));
                spec.deco = if pr.enter == Enter::Ticker { Deco::None } else { pr.deco };
                match (pr.enter, pr.exit) {
                    (Enter::Ticker, _) => spec.cy -= fe * ps * 1.1,
                    (_, Exit::Zoom) => spec.size *= 1.0 + 0.5 * fe,
                    (_, Exit::Fall) => {
                        spec.cy += fe * fe * ps * 1.2;
                        spec.rot = fe * 14.0;
                    }
                    (_, Exit::Left) => spec.cx -= fe * ps * 3.0,
                    (_, Exit::Explode) => {
                        spec.color = spec.color.with_alpha(alpha_k);
                        let pk = word_key(pw);
                        let pose = move |k: usize, _n: usize, _g: f32| {
                            let rx = rand01(pk, k as u64 + 50) - 0.5;
                            let ry = rand01(pk, k as u64 + 90) - 0.5;
                            Pose {
                                dx: rx * 7.0 * fe,
                                dy: ry * 5.0 * fe + fe * fe * 1.5,
                                rot: rx * 300.0 * fe,
                                sx: 1.0 - 0.4 * fe,
                                sy: 1.0 - 0.4 * fe,
                                alpha: 1.0 - fe,
                                swap: None,
                            }
                        };
                        spec.clamp = true;
                        self.letters(spec, &pose);
                        spec = WordSpec::new("", pr.weight, 0.0, 0.0, 0.0, Rgba::new(0.0, 0.0, 0.0, 0.0));
                    }
                    (_, Exit::Up) => spec.cy -= fe * ps * 0.6,
                }
                if !spec.text.is_empty() {
                    self.word(spec);
                }
            }
        }

        let mut spec = WordSpec::new(&w.text, pr.weight, size, ax, ay, self.ctx.theme.active.with_alpha(alpha_k));
        spec.sing = sing(w, tsg);
        spec.stretch = held_stretch(w, tsg);
        spec.deco = pr.deco;
        spec.deco_k = ease_out_cubic(e);
        spec.mirror = pr.mirror;
        spec.glow = pr.glow;
        spec.extrude = pr.extrude;
        spec.icon = self.icon_for(&w.text).map(|i| (i, ease_out_cubic(e)));
        spec.rot = repeat_tilt(w, t);
        if matches!(pr.deco, Deco::Card | Deco::Tag) {
            spec.color = self.ctx.theme.box_text.with_alpha(alpha_k);
        }
        if pr.ghosts && e < 1.0 {
            spec.ghosts = Some((0.0, 0.3 * (1.0 - e), 3));
        }
        if pr.enter == Enter::Ticker {
            let q = ease_out_cubic(e);
            spec.cy += (1.0 - q) * size * 1.1;
            spec.color = spec.color.mul_alpha(q);
            self.word(spec);
            return;
        }
        match pr.enter {
            Enter::Flash => {
                self.flash_burst(ax, ay, size, tau, alpha_k);
                // Overexposed white that settles into the text color.
                let settle = ease_out_cubic(clamp01(tau / 0.4));
                spec.color = Rgba::new(1.0, 1.0, 1.0, spec.color.a).lerp(spec.color, settle);
            }
            Enter::Burst => self.ring_burst(ax, ay, size, adv * size, tau, alpha_k, key),
            Enter::Heartbeat => {
                let pink = Rgba::from_u8(255, 77, 109).with_alpha(spec.color.a);
                spec.color = spec.color.lerp(pink, 0.45);
            }
            _ => {}
        }
        let pose = enter_pose(pr.enter, e, tau, key);
        self.apply_enter(&mut spec, pose);

        if pr.enter == Enter::Swing {
            self.hanging_string(&spec, adv);
        }

        match pr.letter {
            Letter::Assemble => {
                let wk = key;
                let q = ease_out_cubic(clamp01(tau / 0.5));
                let pose = move |k: usize, _n: usize, _g: f32| {
                    let rx = rand01(wk, k as u64 + 5) - 0.5;
                    let ry = rand01(wk, k as u64 + 9) - 0.5;
                    Pose {
                        dx: rx * 7.0 * (1.0 - q),
                        dy: ry * 5.0 * (1.0 - q),
                        rot: rx * 220.0 * (1.0 - q),
                        sx: 1.0,
                        sy: 1.0,
                        alpha: clamp01f(q * 1.5),
                        swap: None,
                    }
                };
                self.letters(spec, &pose);
            }
            Letter::Accordion => {
                let q = ease_out_quart(clamp01(tau / 0.55));
                let spread = 1.0 + 1.4 * (1.0 - q);
                let pose = move |_k: usize, _n: usize, gcx: f32| {
                    let mut p = Pose::REST;
                    p.dx = gcx * (spread - 1.0);
                    p.alpha = clamp01f(q * 2.0);
                    p
                };
                self.letters(spec, &pose);
            }
            _ => self.word(spec),
        }
    }

    /// Camera flash: a soft white bloom and light rays that fade out.
    fn flash_burst(&mut self, cx: f32, cy: f32, size: f32, tau: f64, alpha_k: f32) {
        let q = ease_out_cubic(clamp01(tau / 0.45));
        let fade = (1.0 - q).powi(2) * alpha_k;
        if fade <= 0.01 {
            return;
        }
        let (cx, cy) = (cx + self.drift.0, cy + self.drift.1);
        let white = Rgba::new(1.0, 1.0, 1.0, 1.0);
        for (k, a) in [(1.0, 0.16), (0.68, 0.24), (0.4, 0.36)] {
            if let Some(c) = PathBuilder::from_circle(0.0, 0.0, 1.0) {
                let r = size * (0.8 + 2.4 * q) * k;
                self.shape(c, Transform::from_translate(cx, cy).pre_scale(r, r), white.with_alpha(a * fade));
            }
        }
        // Eight rays shooting out: one, turned, which is far less to draw than all of them at once.
        let mut pb = PathBuilder::new();
        pb.move_to(size * (0.5 + 1.2 * q), 0.0);
        pb.line_to(size * (1.0 + 3.2 * q), 0.0);
        if let Some(ray) = pb.finish().and_then(|p| stroke_fill(p, size * 0.05 * (1.0 - q * 0.6))) {
            for i in 0..8 {
                let ts = Transform::from_translate(cx, cy).pre_rotate((i as f32 * PI / 4.0 + 0.3).to_degrees());
                self.shape(ray.clone(), ts, white.with_alpha(0.55 * fade));
            }
        }
    }

    /// Graduation-style rings shooting out from behind the word.
    #[allow(clippy::too_many_arguments)]
    fn ring_burst(&mut self, cx: f32, cy: f32, size: f32, width: f32, tau: f64, alpha_k: f32, key: u64) {
        const COLORS: [(u8, u8, u8); 4] = [(255, 79, 163), (255, 244, 190), (58, 73, 216), (232, 33, 138)];
        let (cx, cy) = (cx + self.drift.0, cy + self.drift.1);
        let big = (width * 0.62).max(size * 1.2);
        for k in 0..3 {
            let p = clamp01((tau - k as f64 * 0.08) / 0.7);
            if p <= 0.0 || p >= 1.0 {
                continue;
            }
            let e = ease_out_cubic(p);
            let r = big * (0.35 + 0.95 * e);
            let a = (1.0 - p).powf(1.3) * alpha_k;
            let (cr, cg, cb) = COLORS[((key as usize) + k) % COLORS.len()];
            let Some(oval) = crate::lyricwall::geom::Rect::from_ltrb(-r, -r * 0.45, r, r * 0.45) else { continue };
            let mut pb = PathBuilder::new();
            pb.push_oval(oval);
            let Some(path) = pb.finish() else { continue };
            let ts = Transform::from_translate(cx, cy).pre_rotate(-14.0 + k as f32 * 9.0);
            self.push(Item::Shape {
                path: std::sync::Arc::new(path),
                ts,
                color: Rgba::new(0.0, 0.0, 0.0, 0.0),
                shadow: None,
                gradient: None,
                glow: None,
                stroke: Some((Rgba::from_u8(cr, cg, cb).with_alpha(a), size * 0.11 * (1.0 - 0.5 * e))),
            });
        }
    }

    /// Two strings from a nail to the tag's top corners (pendulum preset).
    fn hanging_string(&mut self, spec: &WordSpec, adv: f32) {
        let s = spec.size;
        let pivot = (spec.cx + self.drift.0, spec.cy + self.drift.1 + spec.pivot_y * s);
        let rad = spec.rot.to_radians();
        let corner = |dx: f32| {
            // Tag top corners relative to the word center, rotated about the pivot.
            let (x, y) = (dx, -0.55 * s - spec.pivot_y * s);
            (pivot.0 + x * rad.cos() - y * rad.sin(), pivot.1 + x * rad.sin() + y * rad.cos())
        };
        let half = adv * s * spec.stretch / 2.0 + 0.16 * s;
        let (l, r) = (corner(-half * 0.8), corner(half * 0.8));
        let nail = (pivot.0, pivot.1 - s * 0.55);
        let mut pb = PathBuilder::new();
        pb.move_to(l.0, l.1);
        pb.line_to(nail.0, nail.1);
        pb.line_to(r.0, r.1);
        if let Some(path) = pb.finish() {
            let stroke = crate::lyricwall::geom::Stroke { width: s * 0.035, line_join: crate::lyricwall::geom::LineJoin::Round, ..Default::default() };
            if let Some(p) = path.stroke(&stroke, 1.0) {
                self.shape(p, Transform::identity(), self.ctx.theme.passive.with_alpha(spec.color.a));
            }
        }
        if let Some(circle) = PathBuilder::from_circle(nail.0, nail.1, s * 0.06) {
            self.shape(circle, Transform::identity(), self.ctx.theme.passive.with_alpha(spec.color.a));
        }
    }

    fn punch(&mut self, w: &Word, prev: Option<&Word>, size: f32, alpha_k: f32, pr: &Preset) {
        let t = self.ctx.t;
        let tsg = self.ctx.t_sing;
        let (ax, ay) = self.ctx.anchor;
        let e = ease_out_expo(clamp01((t - w.start) / 0.3));
        let fade = clamp01((t - w.start) / 0.08);
        if let Some(pw) = prev {
            let f = clamp01((t - w.start) / 0.2);
            if f < 1.0 {
                let mut ps = self.ctx.base * 2.1;
                let padv = self.measure(&pw.text, W_BLACK, 1.0).max(0.01);
                ps = ps.min(self.ctx.w * 0.84 / padv);
                let spec = WordSpec::new(&pw.text, W_BLACK, ps * (1.0 + 0.6 * f), ax, ay, self.ctx.theme.passive.with_alpha(alpha_k * (1.0 - f) * 0.8));
                self.word(spec);
            }
        }
        for k in (1..=3).rev() {
            let g = 1.0 - e;
            if g < 0.02 {
                break;
            }
            let mut spec = WordSpec::new(
                &w.text,
                W_BLACK,
                size * (1.0 + (0.9 + 0.25 * k as f32) * g),
                ax,
                ay,
                self.ctx.theme.active.with_alpha(alpha_k * fade * 0.22 / k as f32 * g),
            );
            spec.fx = false;
            self.word(spec);
        }
        let mut spec = WordSpec::new(&w.text, W_BLACK, size * lerp(1.9, 1.0, e), ax, ay, self.ctx.theme.active.with_alpha(alpha_k * fade));
        spec.extrude = pr.extrude;
        spec.sing = sing(w, tsg);
        spec.stretch = held_stretch(w, tsg);
        spec.rot = repeat_tilt(w, t);
        spec.icon = self.icon_for(&w.text).map(|i| (i, e));
        self.word(spec);
    }

    fn glitch(&mut self, words: &[Word], a: usize, size: f32, seed: u64, alpha_k: f32) {
        let t = self.ctx.t;
        let tsg = self.ctx.t_sing;
        let (ax, ay) = self.ctx.anchor;
        let w = &words[a];
        let e = ease_out_cubic(clamp01((t - w.start) / 0.25));
        let wall = self.ctx.wall;
        let size = size * 0.85;
        let spike = if wobble(wall * 0.45, (seed % 100) as f32) > 0.88 { 1.0 } else { 0.0 };
        let split = size * (0.07 * (1.0 - e) + 0.035 * spike + 0.008);
        let jx = spike * wobble(wall * 3.0, 3.0) * size * 0.05 + (1.0 - e) * wobble(wall * 2.0, 1.0) * size * 0.06;
        if a > 0 {
            let ctx_text = words[a.saturating_sub(3)..a].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            let mut spec = WordSpec::new(&ctx_text, W_BOLD, size * 0.3, ax, ay - size * 0.95, self.ctx.theme.passive.with_alpha(alpha_k * 0.9));
            spec.fx = false;
            self.word(spec);
        }
        for (c, dx, dy) in [(Rgba::from_u8(255, 30, 80), -split, split * 0.25), (Rgba::from_u8(30, 240, 255), split, -split * 0.25)] {
            let mut spec = WordSpec::new(&w.text, W_BLACK, size, ax + jx + dx, ay + dy, c.with_alpha(alpha_k * 0.7));
            spec.stretch = held_stretch(w, tsg);
            spec.fx = false;
            self.word(spec);
        }
        let mut spec = WordSpec::new(&w.text, W_BLACK, size, ax + jx, ay, self.ctx.theme.active.with_alpha(alpha_k * clamp01((t - w.start) / 0.06)));
        spec.sing = sing(w, tsg);
        spec.stretch = held_stretch(w, tsg);
        spec.rot = repeat_tilt(w, t);
        spec.icon = self.icon_for(&w.text).map(|i| (i, e));
        self.word(spec);
    }

    // -----------------------------------------------------------------------
    // Sticker: the tape stays put and morphs from word to word.

    fn tape(&mut self, cx: f32, cy: f32, text_w: f32, size: f32, rot: f32, alpha: f32) {
        let (pad_x, pad_top, pad_bottom, cap) = (0.42 * size, 0.34 * size, 0.4 * size, 0.72 * size);
        let (w, h) = (text_w + pad_x * 2.0, cap + pad_top + pad_bottom);
        let Some(path) = tape_path(w, h) else { return };
        let ts = Transform::from_translate(cx + self.drift.0, cy + self.drift.1)
            .pre_rotate(rot)
            .pre_translate(-w / 2.0, -cap / 2.0 - pad_top);
        self.push(Item::Shape {
            path: std::sync::Arc::new(path),
            ts,
            color: self.ctx.theme.box_fill.mul_alpha(alpha),
            shadow: Some((self.ctx.theme.shadow.mul_alpha(alpha * 0.9), size * 0.03, size * 0.09)),
            gradient: None,
            glow: None,
            stroke: None,
        });
    }

    pub(super) fn sticker(&mut self, line: &Line, seed: u64, exit: f32) {
        let t = self.ctx.t;
        let tsg = self.ctx.t_sing;
        let words = &line.words;
        let Some(a) = words.iter().rposition(|w| w.start <= t) else { return };
        let exit_e = ease_in_out(exit);
        let alpha = super::exit_alpha(exit) * self.opacity();

        let appear = ease_out_back(clamp01((t - words[0].start) / 0.4)).max(0.0);
        let e = ease_out_cubic(clamp01((t - words[a].start) / 0.24));
        let scale = lerp(0.8, 1.0, appear) * (1.0 - exit_e * 0.12);

        let mut s = self.ctx.base * 1.45 * scale;
        let widest = words.iter().map(|w| self.measure(&w.text, W_BLACK, 1.0)).fold(0.0f32, f32::max);
        let max_w = self.ctx.w * 0.86;
        if (widest + 1.0) * s > max_w {
            s = max_w / (widest + 1.0);
        }
        let width = |b: &mut Self, i: usize| b.measure(&words[i].text, W_BLACK, s) * held_stretch(&words[i], tsg);
        let wiggle = |i: usize| (rand01(seed, i as u64) - 0.5) * 2.5 + repeat_tilt(&words[i], t);
        let w_cur = width(self, a);
        let w_prev = if a > 0 { width(self, a - 1) } else { w_cur };
        let text_w = lerp(w_prev, w_cur, e);
        let rot = -4.0 + if a > 0 { lerp(wiggle(a - 1), wiggle(a), e) } else { wiggle(0) };

        let tape_half = text_w / 2.0 + 0.42 * s;
        let (_, ax, ay) = self.fit(s, self.ctx.anchor.0, self.ctx.anchor.1, tape_half, tape_half + s * 0.6, s * 1.4);
        let cy = ay + s * 0.1;
        self.tape(ax, cy, text_w, s, rot, alpha * appear.min(1.0));

        for (i, k, dy) in [(a, e, (1.0 - e) * s * 0.18), (a.wrapping_sub(1), 1.0 - e, -e * s * 0.18)] {
            if i >= words.len() || k <= 0.01 {
                continue;
            }
            let mut spec = WordSpec::new(&words[i].text, W_BLACK, s, ax, cy + dy, self.ctx.theme.box_text.with_alpha(alpha * k));
            spec.rot = rot;
            spec.clamp = false;
            spec.icon = self.icon_for(&words[i].text).map(|ic| (ic, k));
            spec.sing = if i == a { sing(&words[i], tsg) } else { None };
            spec.stretch = held_stretch(&words[i], tsg);
            self.word(spec);
        }

        let caption = |i: usize| -> Option<String> {
            (i > 0).then(|| words[i.saturating_sub(2)..i].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "))
        };
        let cs = s * 0.29;
        let left = ax - text_w / 2.0 - s * 0.3;
        for (i, k) in [(a, e), (a.wrapping_sub(1), 1.0 - e)] {
            let Some(text) = (i < words.len()).then(|| caption(i)).flatten() else { continue };
            if k <= 0.01 {
                continue;
            }
            let cw = self.measure(&text, W_BOLD, cs);
            let mut spec = WordSpec::new(&text, W_BOLD, cs, left + cw / 2.0, cy - s * 0.95, self.ctx.theme.passive.with_alpha(alpha * k));
            spec.rot = -3.0;
            spec.fx = false;
            self.word(spec);
        }

        let grow = ease_out_cubic(clamp01((t - words[0].start - 0.1) / 0.25));
        if grow > 0.0 {
            let bump = 1.0 + 0.25 * (1.0 - e);
            let rad = rot.to_radians();
            let (hx, hy) = (text_w / 2.0 + s * 0.55, -s * 0.62);
            let (x0, y0) = (ax + hx * rad.cos() - hy * rad.sin(), cy + hx * rad.sin() + hy * rad.cos());
            let mut pb = PathBuilder::new();
            for k in 0..2 {
                let ox = k as f32 * 0.17;
                pb.move_to(ox, 0.0);
                pb.line_to(ox + 0.12 * grow * bump, -0.2 * grow * bump);
            }
            if let Some(path) = pb.finish().and_then(|p| stroke_fill(p, 0.045)) {
                let ts = Transform::from_translate(x0 + self.drift.0, y0 + self.drift.1).pre_scale(s, s);
                self.shape(path, ts, self.ctx.theme.passive.with_alpha(alpha * 0.9));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Marquee: a row that glides left, one eased step per word.

    pub(super) fn marquee(&mut self, line: &Line, seed: u64, exit: f32) {
        let t = self.ctx.t;
        let tsg = self.ctx.t_sing;
        let words = &line.words;
        let Some(a) = words.iter().rposition(|w| w.start <= t) else { return };
        let base = self.ctx.base;
        let (ax, ay) = self.ctx.anchor;
        let gap = base * 0.38;

        #[derive(Clone, Copy, PartialEq)]
        enum Kind {
            Giant,
            Tag,
            Plain,
        }
        let mut layout: Vec<(Kind, f32, f32, f32)> = Vec::with_capacity(words.len());
        let mut x = 0.0;
        for (j, w) in words.iter().enumerate() {
            let r = rand01(seed, j as u64 + 31);
            let kind = if w.text.chars().count() <= 7 && r < 0.38 {
                Kind::Giant
            } else if r < 0.72 {
                Kind::Tag
            } else {
                Kind::Plain
            };
            let mut size = match kind {
                Kind::Giant => base * 1.9,
                Kind::Tag => base * 0.95,
                Kind::Plain => base * 1.05,
            };
            let weight = if kind == Kind::Giant { W_BLACK } else { W_HEAVY };
            let mut width = self.measure(&w.text, weight, size) + if kind == Kind::Tag { size * 0.32 } else { 0.0 };
            if width > self.ctx.w * 0.8 {
                size *= self.ctx.w * 0.8 / width;
                width = self.ctx.w * 0.8;
            }
            let icon_room = if self.icon_for(&w.text).is_some() { size * 0.85 } else { 0.0 };
            layout.push((kind, size, x + width / 2.0, width + icon_room));
            x += width + icon_room + gap;
        }

        let step = |w: &Word| ease_in_out(clamp01((t - w.start) / ((w.end - w.start).clamp(0.25, 0.5))));
        let mut cam = layout[0].2 - (1.0 - step(&words[0])) * base * 2.5;
        for k in 1..=a {
            cam += step(&words[k]) * (layout[k].2 - layout[k - 1].2);
        }
        let alpha_k = super::exit_alpha(exit) * self.opacity();
        let ax = ax.clamp(self.ctx.w * 0.3, self.ctx.w * 0.7);
        let (_, _, ca, wa) = layout[a];
        let margin = self.ctx.w * 0.035;
        let right = ax + (ca - cam) + wa / 2.0;
        if right > self.ctx.w - margin {
            cam += right - (self.ctx.w - margin);
        }
        let left = ax + (ca - cam) - wa / 2.0;
        if left < margin {
            cam -= margin - left;
        }

        for (j, word) in words.iter().enumerate().take(a + 1) {
            let (kind, size, c, _) = layout[j];
            let cx = ax + (c - cam);
            let edge = clamp01f(cx.min(self.ctx.w - cx) / (self.ctx.w * 0.14));
            if edge <= 0.0 {
                continue;
            }
            let pin = ease_out_cubic(clamp01((t - word.start) / 0.28));
            let fade = clamp01((t - word.start) / 0.14);
            let size = size * lerp(0.82, 1.0, pin);
            let (weight, deco, color, rot, extrude) = match kind {
                Kind::Giant => (W_BLACK, Deco::None, self.ctx.theme.active, 0.0, true),
                Kind::Tag => (W_HEAVY, Deco::Tag, self.ctx.theme.box_text, (rand01(seed, j as u64 + 7) - 0.5) * 6.0, false),
                Kind::Plain => (W_HEAVY, Deco::None, self.ctx.theme.passive, 0.0, false),
            };
            let mut spec = WordSpec::new(
                &word.text,
                weight,
                size,
                cx,
                ay + if kind == Kind::Giant { base * 0.1 } else { 0.0 },
                color.with_alpha(alpha_k * fade * edge),
            );
            spec.rot = rot + repeat_tilt(word, t);
            spec.extrude = extrude;
            spec.deco = deco;
            spec.clamp = false;
            spec.icon = self.icon_for(&word.text).map(|i| (i, pin));
            spec.sing = sing(word, tsg);
            self.word(spec);
        }
    }
}
