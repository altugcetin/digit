//! Where the workspaces over the whole screen go, in each style.

use crate::panel_corner::Rect;
use kit::overview::Size;

/// How they open (see `spaces_style` in the preferences).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    /// One in the middle with its windows side by side, and the others beside it.
    Spread,
    /// Spread from top to bottom. Windows in columns stay in their row, which goes on past the card,
    /// as in niri's own overview.
    Column,
    /// All of them at once.
    Grid,
    /// A row at the top, over the desktop as it is.
    Ribbon,
}

impl Style {
    /// None for the panel; Spread goes `down` or across. Elsewhere than on niri its own overview
    /// comes down to the default.
    pub fn read(name: &str, down: bool) -> Option<Self> {
        match name {
            "spread" | "niri" => Some(if down { Self::Column } else { Self::Spread }),
            "grid" => Some(Self::Grid),
            "ribbon" => Some(Self::Ribbon),
            _ => None,
        }
    }

    /// Whether one card is large, with the others beside it.
    pub fn single(self) -> bool {
        matches!(self, Self::Spread | Self::Column)
    }
}

/// The strip's gaps and how far it is from the edge, and the card from the strip and the dock.
const MINI_GAP: f64 = 14.0;
const STRIP_TOP: f64 = 16.0;
const CARD_TOP: f64 = 24.0;
const CARD_BOTTOM: f64 = 22.0;
/// Between the cards.
const GAP: f64 = 44.0;
/// How far apart the cards of a column are, as part of them: niri's own.
const BETWEEN: f64 = 0.1;
/// The grid's and the ribbon's gaps, and the room under a card for its number.
const GRID_GAP: f64 = 36.0;
const RIBBON_GAP: f64 = 14.0;
pub const CAPTION: f64 = 30.0;
/// How far the strip beside a column is from the edges of what it lies on: rows go on under it.
const STRIP_PAD: f64 = 10.0;
/// The ribbon's padding, how far it is from the bar, and how wide its cards are at most.
const PAD: f64 = 16.0;
const RIBBON_TOP: f64 = 10.0;
const RIBBON_CARD: f64 = 232.0;

pub fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

pub fn between(a: Rect, b: Rect, t: f64) -> Rect {
    Rect { x: mix(a.x, b.x, t), y: mix(a.y, b.y, t), w: mix(a.w, b.w, t), h: mix(a.h, b.h, t) }
}

/// How things stand at a moment.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// The card in the middle, which may be between two.
    pub at: f64,
    /// How far it's open.
    pub t: f64,
    /// Where the ring around the chosen card is, in the grid and the ribbon.
    pub ring: Rect,
}

/// Where everything goes on a screen `w` by `h`, with `room` kept free on the left, top, right
/// and bottom.
#[derive(Clone, Debug)]
pub struct Frame {
    pub(super) w: f64,
    pub(super) h: f64,
    pub(super) style: Style,
    /// The middle card once it's open.
    pub card: Rect,
    /// How far the strip is from the top, or from the left beside a column; None without one.
    pub(super) strip: Option<f64>,
    pub mini: (f64, f64),
    /// The grid's and the ribbon's cards, and how many are in a row.
    cells: Vec<Rect>,
    pub cols: usize,
    /// What the ribbon lies on, or the strip beside a column.
    pub slab: Rect,
}

impl Frame {
    pub fn new(style: Style, w: f64, h: f64, room: [f64; 4], n: usize, size: Size, strip: bool) -> Self {
        let n = n.max(1);
        let none = Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
        let mut frame = Self { w, h, style, card: none, strip: None, mini: (0.0, 0.0), cells: Vec::new(), cols: n, slab: none };
        match style {
            Style::Spread => frame.spread(room, n, size.share(), strip),
            Style::Column => frame.column(room, n, size.zoom(), strip),
            Style::Grid => frame.grid(room, n, size.share()),
            // Large is as much more here as small is less.
            Style::Ribbon => frame.ribbon(room, n, size.share() / Size::Medium.share()),
        }
        frame
    }

    fn spread(&mut self, [left, top, right, bottom]: [f64; 4], n: usize, share: f64, strip: bool) {
        let (w, h, n) = (self.w, self.h, n as f64);
        let fits = (w - left - right - 2.0 * GAP - (n - 1.0) * MINI_GAP) / n;
        let mw = (h * 0.082 * w / h).min(fits).max(1.0).round();
        self.mini = (mw, (mw * h / w).round());
        self.strip = strip.then_some((top + STRIP_TOP).round());
        let y = self.strip.map_or(top, |y| y + self.mini.1) + CARD_TOP;
        let ch = (h - bottom - CARD_BOTTOM - y).max(h * 0.2);
        // Room for the neighbours to peek in.
        let cw = ((ch * w / h).min((w - left - right) * 0.78) * share).round();
        let fit = (cw * h / w).round();
        self.card = Rect { x: (left + (w - left - right - cw) / 2.0).round(), y: (y + (ch - fit) / 2.0).round(), w: cw, h: fit };
    }

    fn column(&mut self, [left, top, right, bottom]: [f64; 4], n: usize, zoom: f64, strip: bool) {
        let (w, h) = (self.w, self.h);
        let fits = (h - top - bottom - 2.0 * (STRIP_TOP + STRIP_PAD) - (n - 1) as f64 * MINI_GAP) / n as f64;
        let mh = (h * 0.082).min(fits).max(1.0).round();
        self.mini = ((mh * w / h).round(), mh);
        self.strip = strip.then_some((left + STRIP_TOP + STRIP_PAD).round());
        // Room for those above and below to peek in.
        let ch = (h * zoom).min((h - top - bottom) * 0.76);
        let cw = (ch * w / h).round();
        let fit = (cw * h / w).round();
        self.card = Rect { x: (left + (w - left - right - cw) / 2.0).round(), y: (top + (h - top - bottom - fit) / 2.0).round(), w: cw, h: fit };
        if let (Some(a), Some(b)) = (self.mini(0, n), self.mini(n - 1, n)) {
            self.slab = Rect { x: a.x - STRIP_PAD, y: a.y - STRIP_PAD, w: a.w + 2.0 * STRIP_PAD, h: b.y + b.h - a.y + 2.0 * STRIP_PAD };
        }
    }

    /// How far it is from one card to the next.
    pub fn step(&self) -> f64 {
        if self.style == Style::Column { self.card.h * (1.0 + BETWEEN) } else { self.card.w }
    }

    /// The left and right edge of what can be seen beside the strip, from a card as large as the
    /// screen.
    pub fn sight(&self) -> (f64, f64) {
        let k = self.card.w / self.w;
        let left = self.strip.filter(|_| self.style == Style::Column).map_or(0.0, |_| self.slab.x + self.slab.w);
        ((left - self.card.x) / k, (self.w - self.card.x) / k)
    }

    /// Only in the vertical spread can columns continue past the screen.
    pub fn in_view(&self, slot: Rect, margin: f64) -> bool {
        if self.style != Style::Column { return true; }
        let (left, right) = self.sight();
        slot.x + slot.w > left - margin && slot.x < right + margin
    }

    /// As many in a row as lets the cards be largest, in the middle of what's free.
    fn grid(&mut self, [left, top, right, bottom]: [f64; 4], n: usize, share: f64) {
        let (w, h) = (self.w, self.h);
        let (aw, ah) = (w - left - right - 2.0 * GAP, h - top - bottom - 2.0 * CARD_BOTTOM);
        let wide = |cols: usize| {
            let rows = n.div_ceil(cols) as f64;
            let across = (aw - (cols - 1) as f64 * GRID_GAP) / cols as f64;
            let down = (ah - rows * CAPTION - (rows - 1.0) * (GRID_GAP * 0.5)) / rows * w / h;
            across.min(down).min(w * 0.6)
        };
        let cols = (1..=n).max_by(|&a, &b| wide(a).total_cmp(&wide(b)).then(b.cmp(&a))).unwrap_or(1);
        let cw = (wide(cols) * share).max(1.0).floor();
        // Just the screen's shape: it grows into that.
        let ch = cw * h / w;
        let rows = n.div_ceil(cols);
        let step = ch + CAPTION + GRID_GAP * 0.5;
        let y = top + CARD_BOTTOM + (ah - rows as f64 * step + GRID_GAP * 0.5) / 2.0;
        self.cols = cols;
        self.cells = (0..n)
            .map(|i| {
                let (row, col) = (i / cols, i % cols);
                // A last row that isn't full is in the middle too.
                let here = if row + 1 == rows { n - row * cols } else { cols };
                let x = left + GAP + (aw - here as f64 * cw - (here - 1) as f64 * GRID_GAP) / 2.0;
                Rect { x: (x + col as f64 * (cw + GRID_GAP)).round(), y: (y + row as f64 * step).round(), w: cw, h: ch }
            })
            .collect();
        self.card = self.cells[0];
    }

    fn ribbon(&mut self, [left, top, right, _]: [f64; 4], n: usize, share: f64) {
        let (w, h, gaps) = (self.w, self.h, (n - 1) as f64 * RIBBON_GAP);
        let cw = ((w - left - right - 2.0 * (PAD + GAP / 2.0) - gaps) / n as f64).clamp(1.0, RIBBON_CARD * share).floor();
        let ch = (cw * h / w).round();
        let wide = n as f64 * cw + gaps + 2.0 * PAD;
        self.slab = Rect { x: (left + (w - left - right - wide) / 2.0).round(), y: (top + RIBBON_TOP).round(), w: wide, h: PAD + ch + CAPTION };
        self.cells = (0..n).map(|i| Rect { x: self.slab.x + PAD + i as f64 * (cw + RIBBON_GAP), y: self.slab.y + PAD, w: cw, h: ch }).collect();
        self.card = self.cells[0];
    }

    /// The place of the card `at`, which may be between two.
    pub fn cell(&self, at: f64) -> Rect {
        if self.cells.is_empty() {
            return self.card;
        }
        let last = self.cells.len() - 1;
        let at = at.clamp(0.0, last as f64);
        between(self.cells[at.floor() as usize], self.cells[at.ceil() as usize], at.fract())
    }

    /// How far up the ribbon still is, `t` of the way open.
    pub fn up(&self, t: f64) -> f64 {
        (1.0 - t) * (self.slab.y + self.slab.h + 30.0)
    }

    /// The card `i`, on the way from the screen's size to its own.
    pub fn card(&self, i: usize, Look { at, t, ring }: Look) -> Rect {
        match self.style {
            Style::Spread => {}
            Style::Column => {
                let off = i as f64 - at;
                let full = Rect { x: 0.0, y: off * self.h * (1.0 + BETWEEN), w: self.w, h: self.h };
                return between(full, Rect { y: self.card.y + off * self.step(), ..self.card }, t);
            }
            // All of them grow with the one that becomes the screen, which goes there straight.
            Style::Grid => {
                let to = self.cells[i];
                let k = mix(self.w / ring.w.max(1.0), 1.0, t);
                let (rx, ry) = (ring.x + ring.w / 2.0, ring.y + ring.h / 2.0);
                let (x, y) = (mix(self.w / 2.0, rx, t) + (to.x + to.w / 2.0 - rx) * k, mix(self.h / 2.0, ry, t) + (to.y + to.h / 2.0 - ry) * k);
                return Rect { x: x - to.w * k / 2.0, y: y - to.h * k / 2.0, w: to.w * k, h: to.h * k };
            }
            Style::Ribbon => return Rect { y: self.cells[i].y - self.up(t), ..self.cells[i] },
        }
        let off = i as f64 - at;
        let wide = self.w + GAP * self.w / self.card.w;
        let full = Rect { x: off * wide, y: 0.0, w: self.w, h: self.h };
        between(full, Rect { x: self.card.x + off * (self.card.w + GAP), ..self.card }, t)
    }

    /// Its place in the strip, where there is one.
    pub fn mini(&self, i: usize, n: usize) -> Option<Rect> {
        let from = self.strip?;
        if self.style == Style::Column {
            let all = n as f64 * self.mini.1 + n.saturating_sub(1) as f64 * MINI_GAP;
            let middle = self.card.y + self.card.h / 2.0;
            return Some(Rect { x: from, y: (middle - all / 2.0 + i as f64 * (self.mini.1 + MINI_GAP)).round(), w: self.mini.0, h: self.mini.1 });
        }
        let all = n as f64 * self.mini.0 + n.saturating_sub(1) as f64 * MINI_GAP;
        let middle = self.card.x + self.card.w / 2.0;
        Some(Rect { x: (middle - all / 2.0 + i as f64 * (self.mini.0 + MINI_GAP)).round(), y: from, w: self.mini.0, h: self.mini.1 })
    }

    /// The card an arrow key goes to from `at`, of `n`.
    pub fn arrow(&self, at: usize, n: usize, (dx, dy): (f64, f64)) -> usize {
        let to = at as i64 + dx as i64 + dy as i64 * self.cols as i64;
        if to >= 0 && (to as usize) < n {
            to as usize
        } else if dy > 0.0 && at / self.cols < n.saturating_sub(1) / self.cols {
            n - 1
        } else {
            at
        }
    }

}

/// How far the windows at `rects` are to be moved across for what's from `a` to `b` of them to be
/// between `left` and `right`, from `now`; with all of them in sight, not at all.
pub fn pan(rects: &[Rect], (left, right): (f64, f64), now: f64, show: Option<(f64, f64)>) -> f64 {
    let (from, to) = (rects.iter().map(|r| r.x).fold(f64::INFINITY, f64::min), rects.iter().map(|r| r.x + r.w).fold(f64::NEG_INFINITY, f64::max));
    if rects.is_empty() {
        return 0.0;
    }
    let to_show = show.map_or(now, |(a, b)| now.min(right - b).max(left - a));
    to_show.clamp((right - to).min(0.0), (left - from).max(0.0))
}

/// Windows that lie side by side already, as tiled ones do, all smaller where they are, `gap`
/// apart at least, and how much smaller. None if any lie over each other.
pub fn shrunk(at: &[Rect], w: f64, h: f64, (aw, ah): (f64, f64), gap: f64) -> Option<(f64, Vec<Rect>)> {
    let apart = |a: &Rect, b: &Rect| (b.x - a.x - a.w).max(a.x - b.x - b.w).max(b.y - a.y - a.h).max(a.y - b.y - b.h);
    let least = at.iter().enumerate().flat_map(|(i, a)| at[i + 1..].iter().map(move |b| apart(a, b))).fold(f64::INFINITY, f64::min);
    let (x, y) = (at.iter().map(|r| r.x).fold(f64::INFINITY, f64::min), at.iter().map(|r| r.y).fold(f64::INFINITY, f64::min));
    let (wide, tall) = (at.iter().map(|r| r.x + r.w).fold(f64::NEG_INFINITY, f64::max) - x, at.iter().map(|r| r.y + r.h).fold(f64::NEG_INFINITY, f64::max) - y);
    if at.is_empty() || least < -1.0 || wide <= 1.0 || tall <= 1.0 {
        return None;
    }
    let k = (aw / wide).min(ah / tall).min(1.0);
    let more = (gap - least.max(0.0) * k).max(0.0);
    let (ox, oy) = ((w - wide * k) / 2.0, (h - tall * k) / 2.0);
    let place = |r: &Rect| {
        let (rw, rh) = (r.w * k, r.h * k);
        let less = (1.0 - more / rw.min(rh)).max(0.5);
        Rect { x: ox + (r.x - x) * k + rw * (1.0 - less) / 2.0, y: oy + (r.y - y) * k + rh * (1.0 - less) / 2.0, w: rw * less, h: rh * less }
    };
    Some((k, at.iter().map(place).collect()))
}

/// Places windows that are at `at` on a screen `w` by `h` side by side on it, as large as they
/// can all be at one scale, near where they were.
pub fn spread(at: &[Rect], w: f64, h: f64) -> Vec<Rect> {
    let n = at.len();
    let (px, py, gap) = (w * 0.04, h * 0.055, w * 0.024);
    let (aw, ah) = (w - 2.0 * px, h - 2.0 * py);
    let mut lying = shrunk(at, w, h, (aw, ah), gap * 0.7);
    // The alternative can never win at this scale.
    if let Some((_, all)) = lying.take_if(|(k, _)| *k >= 0.85) {
        return all;
    }
    let size = |i: usize| (at[i].w.clamp(1.0, w), at[i].h.clamp(1.0, h));
    let mut order: Vec<usize> = (0..n).collect();
    // Columns that go on past the screen read from left to right, row after row.
    let along = |i: usize| if lying.is_some() { at[i].x + at[i].w / 2.0 } else { at[i].y + at[i].h / 2.0 };
    order.sort_by(|&a, &b| along(a).total_cmp(&along(b)));
    let mut best: Option<(f64, Vec<Vec<usize>>)> = None;
    let total = order.iter().map(|&i| size(i).0).sum::<f64>();
    for count in 1..=n {
        let share = total / count as f64;
        let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
        let mut filled = 0.0;
        for &i in &order {
            let wide = size(i).0;
            let last = rows.len() == count;
            if !last && !rows[rows.len() - 1].is_empty() && filled + wide / 2.0 > share {
                rows.push(Vec::new());
                filled = 0.0;
            }
            filled += wide;
            let end = rows.len() - 1;
            rows[end].push(i);
        }
        let tall: f64 = rows.iter().map(|r| r.iter().map(|&i| size(i).1).fold(0.0, f64::max)).sum();
        let scale = rows
            .iter()
            .map(|r| (aw - gap * (r.len() - 1) as f64) / r.iter().map(|&i| size(i).0).sum::<f64>())
            .fold((ah - gap * (rows.len() - 1) as f64) / tall, f64::min)
            .clamp(0.01, 1.0);
        if best.as_ref().is_none_or(|b| scale > b.0 + 1e-6) {
            best = Some((scale, rows));
        }
    }
    let mut out = vec![Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; n];
    let Some((scale, rows)) = best else { return out };
    // As they lie, unless they go on past the screen and come out larger in rows.
    if let Some((_, all)) = lying.filter(|l| l.0 >= scale.min(0.85)) {
        return all;
    }
    let heights: Vec<f64> = rows.iter().map(|r| r.iter().map(|&i| size(i).1 * scale).fold(0.0, f64::max)).collect();
    let mut y = (h - heights.iter().sum::<f64>() - gap * (rows.len() - 1) as f64) / 2.0;
    for (mut row, tall) in rows.into_iter().zip(heights) {
        row.sort_by(|&a, &b| (at[a].x + at[a].w / 2.0).total_cmp(&(at[b].x + at[b].w / 2.0)));
        let wide = row.iter().map(|&i| size(i).0 * scale).sum::<f64>() + gap * (row.len() - 1) as f64;
        let mut x = (w - wide) / 2.0;
        for i in row {
            let (ww, wh) = (size(i).0 * scale, size(i).1 * scale);
            out[i] = Rect { x, y: y + (tall - wh) / 2.0, w: ww, h: wh };
            x += ww + gap;
        }
        y += tall + gap;
    }
    out
}

/// The window of `of` an arrow key goes to from `from`: the nearest in that direction.
pub fn toward(from: Rect, of: &[(u64, Rect)], (dx, dy): (f64, f64)) -> Option<u64> {
    let middle = |r: Rect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let (fx, fy) = middle(from);
    of.iter()
        .filter_map(|&(id, r)| {
            let (x, y) = middle(r);
            let along = (x - fx) * dx + (y - fy) * dy;
            let aside = ((x - fx) * dy).abs() + ((y - fy) * dx).abs();
            (along > 1.0 && along >= aside * 0.35).then_some((id, along + aside * 2.0))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|f| f.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MOST: usize = 10;

    fn look(f: &Frame, at: f64, t: f64) -> Look {
        Look { at, t, ring: f.cell(at) }
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn the_middle_card_starts_as_the_screen_and_leaves_room_around_it() {
        for (w, h) in [(1920.0, 1080.0), (3440.0, 1440.0), (1080.0, 1920.0), (1280.0, 720.0)] {
            for n in 1..=MOST {
                let f = Frame::new(Style::Spread, w, h, [0.0, 34.0, 0.0, 90.0], n, Size::Large, true);
                assert_eq!(f.card(2, look(&f, 2.0, 0.0)), rect(0.0, 0.0, w, h));
                let c = f.card(2, look(&f, 2.0, 1.0));
                assert!((c.w / c.h - w / h).abs() < 0.02, "{w}x{h}: {c:?}");
                assert!(c.y >= f.strip.unwrap() + f.mini.1 && c.y + c.h <= h - 90.0 && c.x > GAP, "{w}x{h}: {c:?}");
                // Its neighbours are off the screen to begin with, and peek in at the end.
                assert!(f.card(3, look(&f, 2.0, 0.0)).x >= w && f.card(3, look(&f, 2.0, 1.0)).x < w);
                assert!(f.mini(0, n).unwrap().x >= 0.0 && f.mini(n - 1, n).unwrap().x + f.mini.0 <= w, "{w}x{h}, {n}");
            }
        }
    }

    #[test]
    fn a_column_starts_as_the_screen_with_the_others_above_and_below() {
        for (w, h, size) in [(1920.0, 1080.0, Size::Large), (3440.0, 1440.0, Size::Medium), (1080.0, 1920.0, Size::Small), (1280.0, 720.0, Size::Large)] {
            let f = Frame::new(Style::Column, w, h, [0.0, 38.0, 0.0, 76.0], 5, size, true);
            assert_eq!(f.card(2, look(&f, 2.0, 0.0)), rect(0.0, 0.0, w, h));
            assert!(f.card(3, look(&f, 2.0, 0.0)).y >= h && f.card(1, look(&f, 2.0, 0.0)).y + h <= 0.0);
            let [above, c, below] = [1, 2, 3].map(|i| f.card(i, look(&f, 2.0, 1.0)));
            assert!((c.w / c.h - w / h).abs() < 0.02 && c.x == above.x);
            assert!(above.y + above.h < c.y && above.y + above.h > 38.0 && below.y > c.y + c.h && below.y < h - 76.0, "{w}x{h}: {above:?} {below:?}");
            // The strip is beside it, all of it in sight, and windows aren't brought in under it.
            let (first, last) = (f.mini(0, 5).unwrap(), f.mini(4, 5).unwrap());
            assert!(first.x >= 0.0 && first.y >= 38.0 && last.y + last.h <= h - 76.0 && first.x + first.w < c.x, "{w}x{h}: {first:?} {last:?} {c:?}");
            assert!(f.slab.y >= 38.0 && f.slab.y + f.slab.h <= h - 76.0 && f.slab.x + f.slab.w < c.x);
            assert!((c.x + f.sight().0 * c.w / w - f.slab.x - f.slab.w).abs() < 1e-6);
        }
    }

    #[test]
    fn without_the_strip_there_is_more_room_across_and_the_same_down() {
        let of = |style, strip| Frame::new(style, 1920.0, 1080.0, [0.0, 38.0, 0.0, 76.0], 4, Size::Large, strip);
        for style in [Style::Spread, Style::Column] {
            assert!(of(style, true).mini(0, 4).is_some() && of(style, false).mini(0, 4).is_none());
        }
        assert!(of(Style::Spread, false).card.h > of(Style::Spread, true).card.h && of(Style::Spread, false).card.y > 38.0);
        assert_eq!(of(Style::Column, false).card, of(Style::Column, true).card);
    }

    #[test]
    fn a_row_moves_only_as_far_as_it_goes_on_past_the_screen() {
        let row = |n: usize| -> Vec<Rect> { (0..n).map(|i| rect(i as f64 * 1000.0, 0.0, 980.0, 900.0)).collect() };
        let sight = (-960.0, 2880.0);
        assert_eq!(pan(&row(2), sight, 500.0, None), 0.0, "all of it is in sight");
        assert_eq!(pan(&row(5), sight, 0.0, None), 0.0);
        assert_eq!(pan(&row(5), sight, -9000.0, None), 2880.0 - 4980.0, "to its end");
        assert_eq!(pan(&row(5), sight, 9000.0, None), 0.0, "to its start, already in sight");
        assert_eq!(pan(&row(5), sight, 0.0, Some((4000.0, 4980.0))), 2880.0 - 4980.0);
        assert_eq!(pan(&row(5), sight, 0.0, Some((1000.0, 1980.0))), 0.0);
        assert_eq!(pan(&[], sight, 50.0, None), 0.0);
    }

    #[test]
    fn windows_spread_inside_the_card_without_overlapping() {
        let (w, h) = (1920.0, 1080.0);
        let sets = [
            vec![rect(0.0, 0.0, w, h)],
            vec![rect(10.0, 44.0, 945.0, 1026.0), rect(965.0, 44.0, 945.0, 1026.0)],
            vec![rect(10.0, 44.0, 1180.0, 1026.0), rect(1200.0, 44.0, 710.0, 508.0), rect(1200.0, 562.0, 710.0, 508.0)],
            vec![rect(300.0, 200.0, 900.0, 700.0); 7],
            (0..14).map(|i| rect(i as f64 * 90.0, i as f64 * 40.0, 300.0 + i as f64 * 60.0, 260.0)).collect(),
        ];
        for set in sets {
            let out = spread(&set, w, h);
            for (i, a) in out.iter().enumerate() {
                assert!(a.x >= 0.0 && a.y >= 0.0 && a.x + a.w <= w + 0.01 && a.y + a.h <= h + 0.01, "{a:?}");
                assert!((a.w / a.h - set[i].w / set[i].h).abs() < 0.01 && a.w <= set[i].w + 0.01);
                for b in &out[i + 1..] {
                    assert!(a.x + a.w < b.x || b.x + b.w < a.x || a.y + a.h < b.y || b.y + b.h < a.y, "{a:?} {b:?}");
                }
            }
        }
        assert!(spread(&[], w, h).is_empty());
        let side = spread(&[rect(965.0, 44.0, 945.0, 1026.0), rect(10.0, 44.0, 945.0, 1026.0)], w, h);
        assert!(side[1].x < side[0].x, "the left one stays left");
        // Tiled windows stay as they lie, here two over each other beside a tall one.
        let tiled = spread(&[rect(10.0, 44.0, 1180.0, 1026.0), rect(1200.0, 44.0, 710.0, 508.0), rect(1200.0, 562.0, 710.0, 508.0)], w, h);
        assert!((tiled[1].x - tiled[2].x).abs() < 1.0 && tiled[2].y > tiled[1].y + tiled[1].h && tiled[0].w > 900.0);
    }

    #[test]
    fn columns_past_the_screen_come_in_and_go_in_rows_when_there_are_many() {
        let (w, h) = (1920.0, 1080.0);
        let columns = |n: usize| -> Vec<Rect> { (0..n).map(|i| rect(i as f64 * 954.0 - 944.0, 46.0, 946.0, 1024.0)).collect() };
        let three = spread(&columns(3), w, h);
        assert!(three.windows(2).all(|p| p[0].x + p[0].w < p[1].x && (p[0].y - p[1].y).abs() < 0.01), "{three:?}");
        let eight = spread(&columns(8), w, h);
        assert!(eight.iter().all(|r| r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= w && r.y + r.h <= h));
        assert!(eight[7].y > eight[0].y && eight[0].x < eight[1].x && eight[0].w > w / 8.0, "{eight:?}");
    }

    #[test]
    fn arrows_go_to_the_nearest_window_that_way() {
        let all = [(1, rect(0.0, 0.0, 600.0, 900.0)), (2, rect(620.0, 0.0, 400.0, 440.0)), (3, rect(620.0, 460.0, 400.0, 440.0))];
        let from = |id: u64, way| toward(all[id as usize - 1].1, &all, way);
        assert!(matches!(from(1, (1.0, 0.0)), Some(2 | 3)));
        assert_eq!(from(2, (0.0, 1.0)), Some(3));
        assert_eq!(from(3, (0.0, -1.0)), Some(2));
        assert_eq!(from(3, (-1.0, 0.0)), Some(1));
        assert_eq!(from(1, (-1.0, 0.0)), None);
    }

    #[test]
    fn the_grid_shows_all_cards_apart_and_grows_out_of_the_one_in_front() {
        for (w, h) in [(1920.0, 1080.0), (3440.0, 1440.0), (1080.0, 1920.0), (1280.0, 720.0)] {
            for n in 1..=MOST {
                let f = Frame::new(Style::Grid, w, h, [0.0, 34.0, 0.0, 90.0], n, Size::Large, true);
                let all: Vec<Rect> = (0..n).map(|i| f.card(i, look(&f, 0.0, 1.0))).collect();
                for (i, a) in all.iter().enumerate() {
                    assert!(a.x >= 0.0 && a.y >= 34.0 && a.x + a.w <= w && a.y + a.h + CAPTION <= h - 90.0, "{w}x{h}, {n}: {a:?}");
                    assert!((a.w / a.h - w / h).abs() < 0.03);
                    let full = f.card(i, look(&f, i as f64, 0.0));
                    assert!(full.x.abs() < 1e-6 && full.y.abs() < 1e-6 && (full.w - w).abs() < 1e-6 && (full.h - h).abs() < w * 0.01);
                    for b in &all[i + 1..] {
                        assert!(a.x + a.w < b.x || b.x + b.w < a.x || a.y + a.h + CAPTION < b.y, "{w}x{h}, {n}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_size_chosen_makes_every_style_smaller_or_larger() {
        for style in [Style::Spread, Style::Column, Style::Grid, Style::Ribbon] {
            let wide = [Size::Small, Size::Medium, Size::Large].map(|s| Frame::new(style, 1920.0, 1080.0, [0.0, 38.0, 0.0, 76.0], 4, s, true).card.w);
            assert!(wide[0] < wide[1] * 0.9 && wide[1] < wide[2] * 0.9, "{style:?}: {wide:?}");
        }
    }

    #[test]
    fn a_card_of_the_grid_grows_into_the_screen_straight() {
        let f = Frame::new(Style::Grid, 1920.0, 1080.0, [0.0, 38.0, 0.0, 76.0], 4, Size::Large, true);
        let middle = |t| { let r = f.card(1, look(&f, 1.0, t)); (r.x + r.w / 2.0, r.y + r.h / 2.0) };
        let (a, b) = (middle(1.0), middle(0.0));
        for t in [0.2, 0.5, 0.8] {
            let m = middle(t);
            assert!(((m.0 - a.0) / (b.0 - a.0) - (m.1 - a.1) / (b.1 - a.1)).abs() < 1e-6, "{m:?}");
        }
    }

    #[test]
    fn the_ribbon_fits_and_comes_from_above_the_screen() {
        for (w, h) in [(1920.0, 1080.0), (3440.0, 1440.0), (1080.0, 1920.0), (1280.0, 720.0)] {
            for n in 1..=MOST {
                let f = Frame::new(Style::Ribbon, w, h, [0.0, 34.0, 0.0, 0.0], n, Size::Large, true);
                let (s, last) = (f.slab, f.card(n - 1, look(&f, 0.0, 1.0)));
                assert!(s.x >= 0.0 && s.x + s.w <= w && last.x + last.w <= s.x + s.w - PAD + 0.01 && last.y + last.h < s.y + s.h);
                assert!(s.y + s.h - f.up(0.0) < 0.0);
            }
        }
    }

    #[test]
    fn arrows_go_through_the_grid_and_stop_at_its_edges() {
        let f = Frame { cols: 3, ..Frame::new(Style::Grid, 1920.0, 1080.0, [0.0; 4], 5, Size::Large, true) };
        let (left, right, up, down) = ((-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0));
        assert_eq!([f.arrow(0, 5, left), f.arrow(2, 5, right), f.arrow(1, 5, down), f.arrow(4, 5, up)], [0, 3, 4, 1]);
        assert_eq!(f.arrow(2, 5, down), 4, "a short last row takes it at its end");
        assert_eq!(f.arrow(4, 5, down), 4);
    }
}
