//! The picker's looks other than a row and the grid: a fan of cards, a filmstrip and a deck.
use super::*;

/// How the pictures show: Settings > Desktop > Picker style.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Style {
    Rectangle,
    Slanted,
    Grid,
    Fan,
    Filmstrip,
    Deck,
}

impl Style {
    pub(super) fn read(table: &toml::Table) -> Self {
        match kit::prefs::picker_style(table).as_str() {
            "slanted" => Self::Slanted,
            "grid" => Self::Grid,
            "fan" => Self::Fan,
            "filmstrip" => Self::Filmstrip,
            "deck" => Self::Deck,
            _ => Self::Rectangle,
        }
    }
}

/// A card of the fan as it's drawn on a screen 1080 high, and as large as it's cut.
pub(super) const FAN_CARD: (f64, f64) = (288.0, 408.0);
const FAN_SHOWN: f64 = 240.0;
const FAN_TURN: f64 = 7.5;
const FAN_REACH: f64 = 1100.0;
const FAN_LIFT: f64 = 70.0;
pub(super) const DECK_CARD: (f64, f64) = (704.0, 396.0);
/// How many cards show behind the deck's first, and how far each looks out above the one before.
const DECK_BEHIND: f64 = 3.0;
const DECK_PEEK: f64 = 17.0;
/// How far a card's shadow reaches.
pub(super) const SHADE: f64 = 22.0;
const MARGIN: f64 = 28.0;

/// Where the fan's cards are: on a circle around a point far below the screen.
#[derive(Clone, Copy, Debug)]
pub(super) struct Fan {
    pivot: (f64, f64),
    card: (f64, f64),
    reach: f64,
    size: f64,
}

impl Fan {
    pub(super) fn new(sw: f64, sh: f64) -> Self {
        let size = (sh / 1080.0).clamp(0.7, 1.4);
        let reach = FAN_REACH * size;
        Self { pivot: (sw / 2.0, sh - 130.0 * size + reach), card: (FAN_SHOWN * size, FAN_SHOWN * size * FAN_CARD.1 / FAN_CARD.0), reach, size }
    }

    /// A card before it's turned, `lift` out of the fan.
    fn rect(&self, lift: f64) -> graphene::Rect {
        let ((px, py), (w, h)) = (self.pivot, self.card);
        graphene::Rect::new((px - w / 2.0) as f32, (py - self.reach - lift * self.size - h / 2.0) as f32, w as f32, h as f32)
    }

    /// Where the highest corner of a card turned by `turn` degrees is.
    fn highest(&self, turn: f64, lift: f64) -> f64 {
        let (sin, cos) = turn.abs().to_radians().sin_cos();
        self.pivot.1 - (self.reach + lift * self.size + self.card.1 / 2.0) * cos - self.card.0 / 2.0 * sin
    }

    /// The middle of the chosen card.
    fn chosen(&self) -> (f64, f64) {
        (self.pivot.0, self.pivot.1 - self.reach - FAN_LIFT * self.size)
    }

    /// The top of the chosen card.
    pub(super) fn top(&self) -> f64 {
        self.chosen().1 - self.card.1 / 2.0
    }

    /// Whether (x, y) is on the card turned by `turn` degrees.
    fn covers(&self, turn: f64, lift: f64, x: f64, y: f64) -> bool {
        let (sin, cos) = (-turn).to_radians().sin_cos();
        let (dx, dy) = (x - self.pivot.0, y - self.pivot.1);
        let back = graphene::Point::new((self.pivot.0 + dx * cos - dy * sin) as f32, (self.pivot.1 + dx * sin + dy * cos) as f32);
        self.rect(lift).contains_point(&back)
    }
}

/// The filmstrip's panel at the bottom of the screen, and the pictures in it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Strip {
    panel: (f64, f64, f64, f64),
    /// How many fit: an odd number, so one can be in the middle.
    fits: usize,
    cell: (f64, f64),
}

impl Strip {
    /// On a screen `sw` wide, its bottom at `sh`; the pictures have the screen's own `shape`.
    fn new(sw: f64, sh: f64, shape: f64) -> Self {
        let w = (sw - 80.0).min(1240.0).round();
        let inside = w - 2.0 * INSET;
        let fits = ((((inside + GRID_GAP) / (150.0 + GRID_GAP)).floor().max(3.0) as usize - 1) / 2) * 2 + 1;
        let cw = (inside + GRID_GAP) / fits as f64 - GRID_GAP;
        let ch = (cw * shape.clamp(0.4, 0.75)).round();
        let h = HEAD + ch + INSET;
        Self { panel: (((sw - w) / 2.0).round(), (sh - h - MARGIN).round(), w, h), fits, cell: (cw, ch) }
    }

    /// The left of picture `i` of `n` while `focus` is the chosen one: that one is in the middle,
    /// except near the ends, where the strip stays full.
    fn at(&self, i: f64, n: usize, focus: f64) -> f64 {
        let (last, half) = (n.saturating_sub(1) as f64, (self.fits - 1) as f64 / 2.0);
        let middle = if last <= 2.0 * half { last / 2.0 } else { focus.clamp(half, last - half) };
        self.panel.0 + self.panel.2 / 2.0 + (i - middle) * (self.cell.0 + GRID_GAP) - self.cell.0 / 2.0
    }

    fn top(&self) -> f64 {
        self.panel.1 + HEAD
    }

    /// The pictures to have at hand around `pointed`.
    pub(super) fn near(&self, n: usize, pointed: usize) -> std::ops::Range<usize> {
        pointed.saturating_sub(self.fits + 1)..(pointed + self.fits + 2).min(n)
    }
}

/// A soft shadow around a card `w` by `h`, reaching `rim` out of it.
pub(super) fn shade(cr: &cairo::Context, (w, h): (f64, f64), rim: f64, radius: f64) {
    for step in 0..rim as i32 {
        let far = rim - step as f64;
        cr.translate(-far, -far);
        shape(cr, w + 2.0 * far, h + 2.0 * far, 0.0, radius + far, 0.5523);
        cr.translate(far, far);
        cr.set_source_rgba(0.0, 0.0, 0.0, (0.004 + 0.0016 * SHADE * step as f64 / rim) * SHADE / rim);
        let _ = cr.fill();
    }
}

impl State {
    /// The filmstrip on this screen, above a dock that is always there.
    pub(super) fn strip(&self) -> Strip {
        Strip::new(self.size.0, self.size.1 - crate::dock::room(&self.output)[2].max(0) as f64, self.size.1 / self.size.0)
    }

    /// Where the chosen picture is, for the wallpaper to open from there.
    pub(super) fn opens_from(&self) -> Option<(f64, f64)> {
        let (sw, sh) = self.size;
        match self.cut.style {
            Style::Fan => Some(Fan::new(sw, sh).chosen()),
            Style::Filmstrip => {
                let strip = self.strip();
                let at = self.pointed as f64;
                Some((strip.at(at, self.items.len(), at) + strip.cell.0 / 2.0, strip.top() + strip.cell.1 / 2.0))
            }
            _ => None,
        }
    }

    /// The fan's card at (x, y).
    pub(super) fn fanned(&self, x: f64, y: f64) -> Option<usize> {
        let fan = Fan::new(self.size.0, self.size.1);
        self.fan.iter().rev().find(|(_, turn, lift)| fan.covers(*turn, *lift, x, y)).map(|(i, ..)| *i)
    }

    /// One card with its shadow, or its place while the picture is on its way. Drawn plainly: GTK
    /// puts a scaled texture that is turned into a picture of its own first, for every card in
    /// every frame.
    fn card(&self, s: &gtk::Snapshot, rect: &graphene::Rect, path: &str, kind: &str, now: i64) {
        let made = if kind == "big" { self.big.get(path) } else { self.side.get(path) };
        let there = if made.is_some() { self.arrived(kind, path, now) } else { 0.0 };
        if there < 1.0 && let Some((ghost, _)) = &self.ghosts {
            s.push_opacity(0.1 * (1.0 - there));
            s.append_texture(ghost, rect);
            s.pop();
        }
        if let Some(made) = made {
            if there < 1.0 { s.push_opacity(there); }
            let (w, h) = self.cut.size(kind);
            let (x, y) = (SHADE as f32 * rect.width() / w as f32, SHADE as f32 * rect.height() / h as f32);
            s.append_texture(made, &rect.inset_r(-x, -y));
            if there < 1.0 { s.pop(); }
        }
    }

    /// The cards held like a hand at the bottom of the screen. They spread as they come in.
    pub(super) fn draw_fan(&mut self, s: &gtk::Snapshot, now: i64, rise: f64) {
        let fan = Fan::new(self.size.0, self.size.1);
        let focus = self.focus.value(now);
        let items = self.items.clone();
        let (px, py) = (fan.pivot.0 as f32, fan.pivot.1 as f32);
        for i in by_distance(items.len(), focus, SIDE_NEIGHBORS) {
            let d = i as f64 - focus;
            let turn = d * FAN_TURN * (0.25 + 0.75 * rise);
            let near = (1.0 - d.abs()).max(0.0);
            let lift = (FAN_LIFT * near * near * (3.0 - 2.0 * near) + 14.0 * self.feel.glow(Hit::Card(i), now)) * rise - 260.0 * (1.0 - rise);
            let rect = fan.rect(lift);
            // The last ones have turned away under the screen's edge.
            if fan.highest(turn, lift) > self.size.1 { continue; }
            s.save();
            s.translate(&graphene::Point::new(px, py));
            s.rotate(turn as f32);
            s.translate(&graphene::Point::new(-px, -py));
            self.card(s, &rect, &items[i], "side", now);
            if near > 0.5 && let Some(ring) = &self.ring {
                s.push_opacity((near - 0.5) * 1.8);
                s.append_texture(ring, &rect);
                s.pop();
            }
            s.restore();
            self.fan.push((i, turn, lift));
        }
    }

    /// The chosen picture in front, the next ones behind it. Going on throws it off to the left.
    pub(super) fn draw_deck(&mut self, s: &gtk::Snapshot, now: i64, cy: f64, rise: f64) {
        let focus = self.focus.value(now);
        let items = self.items.clone();
        let (w, h) = DECK_CARD;
        // Under the bar, with room for the ones that look out above it.
        let (cx, cy) = (self.size.0 / 2.0, cy + (BIG_H - h) / 2.0 + (1.0 - rise) * 26.0);
        let (first, last) = (focus.floor().max(0.0) as usize, (focus + DECK_BEHIND + 1.0).floor() as usize);
        for i in (first..=last.min(items.len().saturating_sub(1))).rev() {
            let d = i as f64 - focus;
            if d < 0.0 {
                let gone = -d;
                s.save();
                s.translate(&graphene::Point::new((cx - gone * w * 0.95) as f32, (cy + gone * 46.0) as f32));
                s.rotate((-13.0 * gone) as f32);
                s.push_opacity(1.0 - gone * gone);
                self.card(s, &graphene::Rect::new((-w / 2.0) as f32, (-h / 2.0) as f32, w as f32, h as f32), &items[i], "big", now);
                s.pop();
                s.restore();
                continue;
            }
            let size = 1.0 - 0.06 * d * rise;
            let (cw, ch) = (w * size, h * size);
            let rect = graphene::Rect::new((cx - cw / 2.0) as f32, (cy - h / 2.0 - DECK_PEEK * d * rise) as f32, cw as f32, ch as f32);
            let seen = (DECK_BEHIND + 1.0 - d).clamp(0.0, 1.0);
            if seen < 1.0 { s.push_opacity(seen); }
            self.card(s, &rect, &items[i], "big", now);
            if seen < 1.0 { s.pop(); }
            self.hits.push((Hit::Card(i), rect));
        }
    }

    /// The small pictures in a panel at the bottom, the bar above them.
    pub(super) fn draw_strip(&mut self, s: &gtk::Snapshot, now: i64, rise: f64, pal: &kit::palette::Palette) {
        let sw = self.size.0;
        let strip = self.strip();
        let app = self.app.clone();
        let canvas = self.canvas.clone();
        let (x, y, w, h) = strip.panel;
        let down = ((1.0 - rise) * 40.0).round();
        let panel = rounded(x, y + down, w, h, PANEL_R * app.round());
        s.append_outset_shadow(&panel, &gdk::RGBA::new(0.0, 0.0, 0.0, 0.34), 0.0, 10.0, 0.0, 30.0);
        draw::fill(s, &panel, pal.body.alpha(1.0));
        self.hits.push((Hit::Bar, *panel.bounds()));
        let bar = self.draw_bar(s, now, sw / 2.0, y + down + INSET - 8.0, pal, false);
        let items = self.items.clone();
        let mid = y + down + INSET - 8.0 + BAR_H / 2.0;
        let (cw, ch) = strip.cell;
        let top = strip.top() + down;
        let Some(path) = items.get(self.pointed) else {
            let msg = self.nothing();
            draw::text(s, &canvas, &app.cfg, msg, 15.0, Face::Text(520), pal.ink_meta, 0.0, top + ch / 2.0, sw, pango::Alignment::Center);
            return;
        };
        // Its name and which one it is, beside the bar as far as there is room.
        let room = (w - bar) / 2.0 - INSET - 16.0;
        if room > 70.0 {
            draw::text(s, &canvas, &app.cfg, &name_of(path), 14.0, Face::Text(560), pal.ink_main, x + INSET, mid, room, pango::Alignment::Left);
            draw::text(s, &canvas, &app.cfg, &format!("{} / {}", self.pointed + 1, items.len()), 12.5, Face::Number(450), pal.ink_meta, x + w - INSET - room, mid, room, pango::Alignment::Right);
        }
        let focus = self.focus.value(now);
        let radius = 13.0 * app.round();
        let feel = self.feel.clone();
        // The ring lies a little outside its picture.
        s.push_clip(&graphene::Rect::new((x + INSET - 5.0) as f32, top as f32 - 5.0, (w - 2.0 * INSET + 10.0) as f32, ch as f32 + 10.0));
        for (i, path) in items.iter().enumerate() {
            let left = strip.at(i as f64, items.len(), focus);
            if left + cw < x || left > x + w { continue; }
            let card = rounded(left, top, cw, ch, radius);
            feel::scaled(s, feel.scale(Hit::Card(i), feel::TILE, now), left + cw / 2.0, top + ch / 2.0, || {
                draw::fill(s, &card, pal.ink_main.alpha(0.07));
                s.push_rounded_clip(&card);
                self.texture(s, path, left, top, cw, ch, now);
                s.pop();
            });
            let (from, to) = (left.max(x + INSET), (left + cw).min(x + w - INSET));
            if to > from { self.hits.push((Hit::Card(i), graphene::Rect::new(from as f32, top as f32, (to - from) as f32, ch as f32))); }
        }
        let ring = rounded(strip.at(focus, items.len(), focus) - 3.0, top - 3.0, cw + 6.0, ch + 6.0, radius + 3.0);
        s.append_border(&ring, &[2.0; 4], &[pal.ink_main.rgba(); 4]);
        s.pop();
    }
}

/// The pictures within `reach` of `focus`, the farthest first: nearer ones lie on them.
fn by_distance(n: usize, focus: f64, reach: usize) -> Vec<usize> {
    let lo = (focus - reach as f64).ceil().max(0.0) as usize;
    let hi = ((focus + reach as f64).floor().max(0.0) as usize + 1).min(n);
    let mut order: Vec<usize> = (lo..hi).collect();
    order.sort_by(|a, b| (*b as f64 - focus).abs().total_cmp(&(*a as f64 - focus).abs()));
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_on_the_fan_finds_the_turned_card() {
        let fan = Fan::new(1920.0, 1080.0);
        let (x, y) = fan.chosen();
        assert!(fan.covers(0.0, FAN_LIFT, x, y) && !fan.covers(0.0, FAN_LIFT, x + fan.card.0, y));
        assert!(fan.highest(0.0, 0.0) < 1080.0 && fan.highest(7.0 * FAN_TURN, 0.0) > 1080.0);
        // The middle of the card three places on, where turning it puts it.
        let turn = 3.0 * FAN_TURN;
        let (sin, cos) = turn.to_radians().sin_cos();
        let (x, y) = (fan.pivot.0 + fan.reach * sin, fan.pivot.1 - fan.reach * cos);
        assert!(fan.covers(turn, 0.0, x, y) && !fan.covers(0.0, 0.0, x, y) && !fan.covers(-turn, 0.0, x, y));
        for (w, h) in [(1280.0, 720.0), (1920.0, 1080.0), (3440.0, 1440.0), (1080.0, 1920.0)] {
            let fan = Fan::new(w, h);
            assert!(fan.top() > h * 0.4 && fan.chosen().1 + fan.card.1 / 2.0 <= h, "{w}x{h}: the chosen card is whole");
        }
    }

    #[test]
    fn the_filmstrip_stays_full_at_its_ends_and_keeps_the_chosen_one_in_view() {
        for (w, h) in [(1280.0, 720.0), (1920.0, 1080.0), (3440.0, 1440.0), (1080.0, 1920.0), (640.0, 480.0)] {
            let strip = Strip::new(w, h, h / w);
            let (from, to) = (strip.panel.0 + INSET, strip.panel.0 + strip.panel.2 - INSET);
            assert!(strip.fits % 2 == 1 && strip.panel.1 + strip.panel.3 < h);
            for n in [1, 2, strip.fits, 40] {
                for at in 0..n {
                    let left = strip.at(at as f64, n, at as f64);
                    assert!(left > from - 1.0 && left + strip.cell.0 < to + 1.0, "{w}x{h}: {at} of {n}");
                }
            }
            assert!((strip.at(0.0, 40, 0.0) - from).abs() < 1.0 && (strip.at(39.0, 40, 39.0) + strip.cell.0 - to).abs() < 1.0);
        }
    }

    #[test]
    fn nearer_cards_lie_on_farther_ones() {
        assert_eq!(by_distance(20, 10.0, 2).last(), Some(&10));
        assert_eq!(by_distance(20, 0.0, 2), [2, 1, 0]);
        assert!(by_distance(0, 0.0, 7).is_empty());
    }
}
