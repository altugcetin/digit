//! Control Center's edit mode, which the pencil at its top opens: every button and every part of
//! the panel, to drag into another order and to hide or show with a click.

use super::*;
use kit::palette::Palette;

/// The row at the top with the pencil and the gear, and the space under it.
pub(super) const TOP: f64 = 34.0;
pub(super) const TOP_GAP: f64 = 12.0;
const ROW_H: f64 = 42.0;
const ROW_GAP: f64 = 6.0;
/// How dim what's hidden is.
const DIM: f64 = 0.42;
/// How far a press goes before it drags, and how near the panel's edge a drag scrolls it.
const SLACK: f64 = 6.0;
const EDGE: f64 = 44.0;

/// A part of the panel.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Section {
    Weather,
    Buttons,
    System,
    Batteries,
    Volume,
    Notes,
}

impl Section {
    const ALL: [Section; 6] = [Section::Weather, Section::Buttons, Section::System, Section::Batteries, Section::Volume, Section::Notes];

    /// Its name in the settings (see `kit::control`).
    pub(super) fn name(self) -> &'static str {
        kit::control::SECTIONS[Self::ALL.iter().position(|s| *s == self).unwrap_or(0)]
    }

    pub(super) fn of(name: &str) -> Option<Self> {
        kit::control::SECTIONS.iter().position(|s| *s == name).map(|i| Self::ALL[i])
    }

    fn look(self) -> (&'static str, &'static str) {
        match self {
            Section::Weather => ("partly_cloudy_day", "Weather"),
            Section::Buttons => ("toggle_on", "Buttons"),
            Section::System => ("memory", "System"),
            Section::Batteries => ("battery_full", "Batteries"),
            Section::Volume => ("volume_up", "Volume"),
            Section::Notes => ("notifications", "Notifications"),
        }
    }
}

impl Tile {
    const ALL: [Tile; 8] = [Tile::Network, Tile::Bluetooth, Tile::Quiet, Tile::Awake, Tile::Night, Tile::Keyboard, Tile::Power, Tile::Modes];

    pub(super) fn name(self) -> &'static str {
        kit::control::BUTTONS[Self::ALL.iter().position(|t| *t == self).unwrap_or(0)]
    }

    pub(super) fn of(name: &str) -> Option<Self> {
        kit::control::BUTTONS.iter().position(|b| *b == name).map(|i| Self::ALL[i])
    }
}

/// What can be moved.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Item {
    Tile(Tile),
    Section(Section),
}

pub(super) struct Drag {
    item: Item,
    /// Where in the item it's held, and where the pointer is on the surface.
    grab: (f64, f64),
    pointer: (f64, f64),
    /// It went far enough to be more than a click.
    moved: bool,
}

pub(super) struct Edit {
    pub on: bool,
    /// The panel's contents and the edit mode take each other's place.
    pub swap: Tween,
    /// Where each item is on its way to its place, from the top left of the panel's contents.
    slots: Vec<(Item, Tween, Tween)>,
    pub drag: Option<Drag>,
}

impl Default for Edit {
    fn default() -> Self {
        Self { on: false, swap: Tween::still(1.0), slots: Vec::new(), drag: None }
    }
}

impl Edit {
    pub fn busy(&self, now: i64) -> bool {
        self.drag.as_ref().is_some_and(|d| d.moved) || !self.swap.settled(now) || self.slots.iter().any(|(_, x, y)| !x.settled(now) || !y.settled(now))
    }
}

const TILE_W: f64 = (W - 2.0 * PAD - TILE_GAP) / 2.0;

/// Where the `i`th of the buttons goes, and the `i`th of the parts under `tiles` buttons.
fn tile_slot(i: usize) -> (f64, f64) {
    ((i % 2) as f64 * (TILE_W + TILE_GAP), TOP + TOP_GAP + (i / 2) as f64 * (TILE_H + TILE_GAP))
}

fn rows_top(tiles: usize) -> f64 {
    let rows = tiles.div_ceil(2) as f64;
    TOP + TOP_GAP + rows * TILE_H + (rows - 1.0).max(0.0) * TILE_GAP + 14.0 + HEAD
}

fn row_slot(i: usize, tiles: usize) -> (f64, f64) {
    (0.0, rows_top(tiles) + i as f64 * (ROW_H + ROW_GAP))
}

fn height(tiles: usize, sections: usize) -> f64 {
    row_slot(sections, tiles).1 - ROW_GAP
}

/// The place whose middle is nearest to `at`.
fn nearest(at: (f64, f64), n: usize, slot: impl Fn(usize) -> (f64, f64)) -> usize {
    let far = |i: usize| {
        let (x, y) = slot(i);
        (x - at.0).powi(2) + (y - at.1).powi(2)
    };
    (0..n).min_by(|a, b| far(*a).total_cmp(&far(*b))).unwrap_or(0)
}

impl State {
    /// What there is to arrange on this computer, in its order.
    fn movable(&self) -> (Vec<Tile>, Vec<Section>) {
        let tiles = self.layout.buttons.names().iter().filter_map(|n| Tile::of(n)).filter(|t| self.has(*t)).collect();
        let sections = self.layout.sections.names().iter().filter_map(|n| Section::of(n)).filter(|s| self.fills(*s)).collect();
        (tiles, sections)
    }

    fn visible(&self, item: Item) -> bool {
        match item {
            Item::Tile(t) => self.layout.buttons.shows(t.name()),
            Item::Section(s) => self.layout.sections.shows(s.name()),
        }
    }

    pub(super) fn edit_height(&self) -> f64 {
        let (tiles, sections) = self.movable();
        height(tiles.len(), sections.len())
    }

    /// The top left of the panel's contents on the surface.
    fn origin(&self, now: i64) -> (f64, f64) {
        let r = self.placement(now);
        (r.x + PAD, r.y + PAD - self.scroll.round())
    }

    /// Sends every item but the one that's dragged to its place; `at_once` without a way there.
    fn arrange(&mut self, now: i64, at_once: bool) {
        let (tiles, sections) = self.movable();
        let n = tiles.len();
        let places = tiles.iter().enumerate().map(|(i, t)| (Item::Tile(*t), tile_slot(i))).chain(sections.iter().enumerate().map(|(i, s)| (Item::Section(*s), row_slot(i, n))));
        let held = self.edit.drag.as_ref().filter(|d| d.moved).map(|d| d.item);
        let mut old = std::mem::take(&mut self.edit.slots);
        self.edit.slots = places
            .map(|(item, (x, y))| match old.iter().position(|o| o.0 == item).filter(|_| !at_once) {
                Some(i) => {
                    let (_, mut tx, mut ty) = old.swap_remove(i);
                    if held != Some(item) {
                        for (tween, to) in [(&mut tx, x), (&mut ty, y)] {
                            if tween.target() != to {
                                tween.go(to, now, 280, motion::SETTLE);
                            }
                        }
                    }
                    (item, tx, ty)
                }
                None => (item, Tween::still(x), Tween::still(y)),
            })
            .collect();
    }

    /// Where the dragged item is, from the top left of the contents.
    fn dragged(&self, now: i64) -> Option<(Item, f64, f64)> {
        let d = self.edit.drag.as_ref().filter(|d| d.moved)?;
        let (ox, oy) = self.origin(now);
        Some((d.item, d.pointer.0 - d.grab.0 - ox, d.pointer.1 - d.grab.1 - oy))
    }

    /// The dragged item takes the place it's over; the others make way.
    fn follow_drag(&mut self, now: i64) {
        let Some((item, x, y)) = self.dragged(now) else { return };
        let (tiles, sections) = self.movable();
        let was = self.layout.clone();
        match item {
            Item::Tile(t) => {
                let seen: Vec<&'static str> = tiles.iter().map(|t| t.name()).collect();
                self.layout.buttons.place(t.name(), nearest((x, y), tiles.len(), tile_slot), &seen);
            }
            Item::Section(s) => {
                let seen: Vec<&'static str> = sections.iter().map(|s| s.name()).collect();
                self.layout.sections.place(s.name(), nearest((0.0, y), sections.len(), |i| row_slot(i, tiles.len())), &seen);
            }
        }
        if self.layout != was {
            self.arrange(now, false);
        }
    }

    /// While something is dragged near the top or the bottom of a panel that scrolls, it scrolls.
    pub(super) fn edit_step(&mut self, now: i64) {
        let Some(y) = self.edit.drag.as_ref().filter(|d| d.moved).map(|d| d.pointer.1) else { return };
        let r = self.placement(now);
        let up = (r.y + EDGE - y).clamp(0.0, EDGE);
        let down = (y - (r.y + r.h - EDGE)).clamp(0.0, EDGE);
        if up > 0.0 || down > 0.0 {
            self.scroll_by((down - up) / EDGE * 7.0);
        }
        self.follow_drag(now);
    }

    /// A round button at the panel's top.
    #[allow(clippy::too_many_arguments)]
    fn round_button(&self, s: &gtk::Snapshot, pal: &Palette, key: Hit, icon: &'static str, cx: f64, cy: f64, now: i64) {
        feel::scaled(s, self.feel.scale(key, feel::SMALL, now), cx, cy, || {
            fill(s, &rounded(cx - 16.0, cy - 16.0, 32.0, 32.0, 16.0), pal.tile(0.06 + 0.06 * self.feel.glow(key, now)));
            draw::icon(s, &self.canvas, &self.app.cfg, icon, 18.0, false, pal.ink_sec, cx, cy);
        });
    }

    /// The pencil and the gear, their middle at `mid`. `right`: the end of the row.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_buttons(&self, s: &gtk::Snapshot, pal: &Palette, right: f64, mid: f64, shift: f64, now: i64, hits: &mut Vec<(Hit, f64, f64, f64, f64)>) {
        for (key, icon, cx) in [(Hit::Gear, "settings", right - 16.0), (Hit::Edit, "edit", right - 16.0 - 40.0)] {
            self.round_button(s, pal, key, icon, cx, mid, now);
            hits.push((key, cx - 18.0, mid - 18.0 + shift, 36.0, 36.0));
        }
    }

    /// The edit mode, its top left at (`x0`, `y`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_edit(&mut self, s: &gtk::Snapshot, pal: &Palette, x0: f64, y: f64, shift: f64, now: i64, hits: &mut Vec<(Hit, f64, f64, f64, f64)>) {
        if self.edit.slots.is_empty() {
            self.arrange(now, true);
        }
        let (canvas, app) = (self.canvas.clone(), self.app.clone());
        let cfg = &app.cfg;
        let inner = W - 2.0 * PAD;
        let mid = y + TOP / 2.0;
        let done = draw::width(&canvas, cfg, "Done", 13.0, Face::Text(560)).ceil() + 28.0;
        let reset = draw::width(&canvas, cfg, "Reset", 13.0, Face::Text(500)).ceil() + 24.0;
        let own = self.feel.on(Hit::Reset, self.layout != kit::control::Layout::default(), now);
        draw::text(s, &canvas, cfg, "Edit Control Center", 14.0, Face::Text(600), pal.ink_main, x0, mid - 8.0, inner - done - reset - 16.0, pango::Alignment::Left);
        draw::text(s, &canvas, cfg, "Drag to move, click to hide", 12.5, Face::Text(420), pal.ink_meta, x0, mid + 10.0, inner - done - reset - 16.0, pango::Alignment::Left);
        let dx = x0 + inner - done;
        feel::scaled(s, self.feel.scale(Hit::Done, feel::PILL, now), dx + done / 2.0, mid, || {
            let shape = rounded(dx, mid - 15.0, done, 30.0, 15.0);
            fill(s, &shape, pal.accent);
            fill(s, &shape, pal.on_accent.alpha(0.12 * self.feel.glow(Hit::Done, now)));
            draw::centered(s, &canvas, cfg, "Done", 13.0, Face::Text(560), pal.on_accent, dx + done / 2.0, mid);
        });
        hits.push((Hit::Done, dx, mid - 15.0 + shift, done, 30.0));
        if own > 0.01 {
            let rx = dx - 8.0 - reset;
            s.push_opacity(own);
            feel::scaled(s, self.feel.scale(Hit::Reset, feel::PILL, now), rx + reset / 2.0, mid, || {
                fill(s, &rounded(rx, mid - 15.0, reset, 30.0, 15.0), pal.tile(0.08 + 0.06 * self.feel.glow(Hit::Reset, now)));
                draw::centered(s, &canvas, cfg, "Reset", 13.0, Face::Text(500), pal.ink_meta, rx + reset / 2.0, mid);
            });
            s.pop();
            if own > 0.5 {
                hits.push((Hit::Reset, rx, mid - 15.0 + shift, reset, 30.0));
            }
        }
        let tiles = self.edit.slots.iter().filter(|s| matches!(s.0, Item::Tile(_))).count();
        draw::text(s, &canvas, cfg, "Sections", 14.0, Face::Text(600), pal.ink_main, x0, y + rows_top(tiles) - HEAD / 2.0, 220.0, pango::Alignment::Left);
        let dragged = self.dragged(now);
        let mut places: Vec<(Item, f64, f64)> = self.edit.slots.iter().map(|(item, x, y)| (*item, x.value(now), y.value(now))).filter(|p| dragged.is_none_or(|d| d.0 != p.0)).collect();
        // One on its way to its place, or in the hand, is over the others.
        places.sort_by_key(|p| self.edit.slots.iter().any(|(item, x, y)| *item == p.0 && !(x.settled(now) && y.settled(now))));
        for (item, x, at) in places.into_iter().chain(dragged) {
            let (x, at) = (x0 + x.round(), y + at.round());
            let (w, h) = match item {
                Item::Tile(tile) => {
                    self.draw_edit_tile(s, pal, tile, x, at, now);
                    (TILE_W, TILE_H)
                }
                Item::Section(section) => {
                    self.draw_edit_row(s, pal, section, x, at, inner, now);
                    (inner, ROW_H)
                }
            };
            hits.push((Hit::Item(item), x, at + shift, w, h));
        }
    }

    /// How much larger an item is: a little while it's in the hand.
    fn held(&self, item: Item, now: i64) -> f64 {
        let key = Hit::Held(item);
        1.0 + 0.04 * self.feel.on(key, self.edit.drag.as_ref().is_some_and(|d| d.moved && d.item == item), now)
    }

    fn draw_edit_tile(&self, s: &gtk::Snapshot, pal: &Palette, tile: Tile, x: f64, y: f64, now: i64) {
        let (item, key) = (Item::Tile(tile), Hit::Item(Item::Tile(tile)));
        let shown = self.feel.on(key, self.visible(item), now);
        let scale = self.held(item, now) * self.feel.scale(key, feel::TILE, now);
        feel::scaled(s, scale, x + TILE_W / 2.0, y + TILE_H / 2.0, || {
            let shape = rounded(x, y, TILE_W, TILE_H, (18.0 * self.app.round()).min(TILE_H / 2.0));
            // Opaque, for the ones it's dragged over.
            fill(s, &shape, pal.body);
            s.push_opacity(DIM + (1.0 - DIM) * shown);
            self.draw_tile(s, pal, tile, key, (x, y, TILE_W), false, now);
            s.pop();
            // What a click does, on its corner.
            let (cx, cy) = (x + 3.0, y + 3.0);
            fill(s, &rounded(cx - 10.0, cy - 10.0, 20.0, 20.0, 10.0), pal.accent.mix(pal.ink_main, 1.0 - shown));
            draw::icon(s, &self.canvas, &self.app.cfg, if self.visible(item) { "remove" } else { "add" }, 15.0, true, pal.on_accent.mix(pal.body, 1.0 - shown), cx, cy);
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_edit_row(&self, s: &gtk::Snapshot, pal: &Palette, section: Section, x: f64, y: f64, w: f64, now: i64) {
        let (canvas, cfg) = (&self.canvas, &self.app.cfg);
        let (item, key) = (Item::Section(section), Hit::Item(Item::Section(section)));
        let visible = self.visible(item);
        let shown = self.feel.on(key, visible, now);
        let (glyph, name) = section.look();
        let mid = y + ROW_H / 2.0;
        feel::scaled(s, 1.0 + (self.held(item, now) - 1.0) * 0.5 + self.feel.scale(key, feel::ROW, now) - 1.0, x + w / 2.0, mid, || {
            let shape = rounded(x, y, w, ROW_H, (14.0 * self.app.round()).min(ROW_H / 2.0));
            fill(s, &shape, pal.body);
            fill(s, &shape, pal.tile(0.06 + 0.05 * self.feel.glow(key, now)));
            s.push_opacity(DIM + (1.0 - DIM) * shown);
            draw::icon(s, canvas, cfg, glyph, 20.0, visible, pal.ink_main, x + 24.0, mid);
            draw::text(s, canvas, cfg, name, 14.0, Face::Text(560), pal.ink_main, x + 46.0, mid, w - 46.0 - 80.0, pango::Alignment::Left);
            draw::icon(s, canvas, cfg, if visible { "visibility" } else { "visibility_off" }, 18.0, false, pal.ink_meta, x + w - 52.0, mid);
            s.pop();
            draw::icon(s, canvas, cfg, "drag_indicator", 18.0, false, pal.ink_faint, x + w - 20.0, mid);
        });
    }
}

impl Control {
    /// Turns the edit mode on or off, the panel's contents giving way to it.
    pub(super) fn set_edit(&self, on: bool) {
        {
            let mut s = self.0.borrow_mut();
            if s.edit.on == on {
                return;
            }
            let now = glib::monotonic_time();
            s.edit = Edit { on, swap: Tween::still(0.0), ..Edit::default() };
            s.edit.swap.go(1.0, now, 240, motion::STANDARD);
            s.scroll = 0.0;
            s.glide.stop();
            s.hover = None;
            s.feel.retain(|_| false);
            // What was unfolded is folded when the contents are back.
            s.fold();
        }
        self.stop_scan();
        self.resize_with(motion::PANEL_OPEN_MS, motion::SETTLE);
        self.kick();
    }

    pub(super) fn editing(&self) -> bool {
        self.0.borrow().edit.on
    }

    /// A press on an item may become a drag.
    pub(super) fn grab(&self, item: Item, x: f64, y: f64) {
        let mut s = self.0.borrow_mut();
        let now = glib::monotonic_time();
        let (ox, oy) = s.origin(now);
        let Some((ix, iy)) = s.edit.slots.iter().find(|slot| slot.0 == item).map(|(_, ix, iy)| (ix.value(now), iy.value(now))) else { return };
        s.edit.drag = Some(Drag { item, grab: (x - ox - ix, y - oy - iy), pointer: (x, y), moved: false });
    }

    /// The pointer moved by (`dx`, `dy`) since the press at (`x`, `y`).
    pub(super) fn drag_to(&self, (x, y): (f64, f64), (dx, dy): (f64, f64)) {
        {
            let mut s = self.0.borrow_mut();
            let Some(d) = s.edit.drag.as_mut() else { return };
            d.pointer = (x + dx, y + dy);
            d.moved |= dx.hypot(dy) > SLACK;
            s.follow_drag(glib::monotonic_time());
        }
        self.kick();
    }

    /// Lets go: what was dragged settles into its place. False when it was only a click.
    pub(super) fn drop_item(&self) -> bool {
        {
            let mut s = self.0.borrow_mut();
            let now = glib::monotonic_time();
            let at = s.dragged(now);
            s.edit.drag = None;
            let Some((item, x, y)) = at else { return false };
            if let Some(slot) = s.edit.slots.iter_mut().find(|slot| slot.0 == item) {
                (slot.1, slot.2) = (Tween::still(x), Tween::still(y));
            }
            s.arrange(now, false);
        }
        self.keep_layout();
        self.kick();
        true
    }

    /// A click on an item hides it, or shows it again.
    pub(super) fn toggle_item(&self, item: Item) {
        {
            let mut s = self.0.borrow_mut();
            match item {
                Item::Tile(t) => s.layout.buttons.toggle(t.name()),
                Item::Section(section) => s.layout.sections.toggle(section.name()),
            }
        }
        self.keep_layout();
        self.kick();
    }

    /// Back to how it comes.
    pub(super) fn reset_layout(&self) {
        {
            let mut s = self.0.borrow_mut();
            s.layout = kit::control::Layout::default();
            s.arrange(glib::monotonic_time(), false);
        }
        self.keep_layout();
        self.kick();
    }

    fn keep_layout(&self) {
        let (app, layout) = {
            let s = self.0.borrow();
            (s.app.clone(), s.layout.clone())
        };
        if let Err(text) = kit::control::save(&layout) {
            app.request(crate::app::Peek::Note { text });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_has_its_own_tile_and_section() {
        for name in kit::control::BUTTONS {
            assert_eq!(Tile::of(name).map(Tile::name), Some(name));
        }
        for name in kit::control::SECTIONS {
            assert_eq!(Section::of(name).map(Section::name), Some(name));
        }
        assert!(Tile::of("gone").is_none() && Section::of("gone").is_none());
    }

    #[test]
    fn what_is_dragged_takes_the_place_it_is_nearest_to() {
        assert_eq!(nearest((0.0, 0.0), 5, tile_slot), 0);
        assert_eq!(nearest((TILE_W, TOP + TOP_GAP + TILE_H), 5, tile_slot), 3);
        // Past the last one, whose row has room for another, it's the last.
        assert_eq!(nearest((TILE_W, 2000.0), 5, tile_slot), 4);
        assert_eq!(nearest((0.0, rows_top(5) + ROW_H), 6, |i| row_slot(i, 5)), 1);
        assert_eq!(nearest((0.0, -50.0), 6, |i| row_slot(i, 5)), 0);
    }

    #[test]
    fn the_edit_mode_fits_a_full_hd_screen() {
        assert!(2.0 * PAD + height(8, 6) <= max_height(1080.0));
    }
}
