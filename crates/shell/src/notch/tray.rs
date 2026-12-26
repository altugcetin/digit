//! The open sheet's Tray tab: the dropped files, beside what they can be sent to.

use super::*;
use super::scroll::List;
use crate::feel;
use std::path::{Path, PathBuf};

/// The size of a file's picture.
const PREVIEW: f64 = 64.0;
/// How far below its place a new file comes in, and how long after the one before it.
const RISE: f64 = 18.0;
const STAGGER_MS: i64 = 40;
/// How long the other files have to make room first.
const ROOM_MS: i64 = 60;

struct Tile {
    path: PathBuf,
    /// How far beside its place it is.
    shift: Tween,
    show: Tween,
}

/// The files that aren't at rest: the new ones come up into place, and the others move aside.
#[derive(Default)]
pub(super) struct Tiles(Vec<Tile>);

impl Tiles {
    /// Takes the files from where they were in `before` to their places in `after`, with the list
    /// scrolled `slid` further back.
    fn follow(&mut self, before: &[PathBuf], after: &[PathBuf], slid: f64, now: i64) {
        let old = std::mem::take(&mut self.0);
        let mut fresh = 0;
        let wait = if before.is_empty() { 0 } else { ROOM_MS };
        for (i, path) in after.iter().enumerate() {
            let (mut shift, mut show) = old.iter().find(|t| t.path == *path).map_or((Tween::still(0.0), Tween::still(1.0)), |t| (t.shift, t.show));
            if let Some(was) = before.iter().position(|p| p == path) {
                let by = (was as f64 - i as f64) * TILE - slid;
                if by != 0.0 {
                    shift = Tween::still(shift.value(now) + by);
                    shift.go(0.0, now, motion::PANEL_OPEN_MS, motion::SETTLE);
                }
            } else {
                show = Tween::still(0.0);
                show.after(1.0, now, wait + STAGGER_MS * fresh.min(5), motion::PANEL_OPEN_MS, motion::SETTLE);
                fresh += 1;
            }
            self.0.push(Tile { path: path.clone(), shift, show });
        }
        self.step(now);
    }

    /// Forgets the files that have come to rest; whether any still moves.
    pub(super) fn step(&mut self, now: i64) -> bool {
        self.0.retain(|t| !t.shift.settled(now) || !t.show.settled(now));
        !self.0.is_empty()
    }

    /// How far beside its place a file is, and how much of it shows.
    fn at(&self, path: &Path, now: i64) -> (f64, f64) {
        self.0.iter().find(|t| t.path == path).map_or((0.0, 1.0), |t| (t.shift.value(now), t.show.value(now).clamp(0.0, 1.0)))
    }
}

impl View {
    /// Outlines what the dragged files would land on; None once they've left or been dropped.
    pub(super) fn aim_drop(&mut self, at: Option<Landing>, now: i64) {
        self.landing = at;
        self.land.hover(&at.into_iter().collect::<Vec<_>>(), now);
    }

    /// The dashed line around where the dragged files would land, as far as `show`.
    pub(super) fn draw_target(&self, s: &gtk::Snapshot, r: &Rect, radius: f32, show: f64) {
        if show < 0.01 {
            return;
        }
        let line = graphene::Rect::new((r.x + 1.0) as f32, (r.y + 1.0) as f32, (r.w - 2.0) as f32, (r.h - 2.0) as f32);
        let outline = gsk::PathBuilder::new();
        outline.add_rounded_rect(&gsk::RoundedRect::from_rect(line, crate::metrics::nested(radius as f64, 1.0) as f32));
        let stroke = gsk::Stroke::new(1.5);
        stroke.set_dash(&[7.0, 6.0]);
        s.append_stroke(&outline.to_path(), &stroke, &self.pal.get().accent.alpha(show).rgba());
    }

    /// Changes the tray's files with `change`, and has them move to their new places.
    pub(super) fn rearrange(&mut self, now: i64, change: impl FnOnce(&mut Self)) {
        let (before, from) = (crate::tray::paths(), self.scrolled(List::Files));
        change(self);
        let to = self.scrolled(List::Files);
        self.tiles.follow(&before, &crate::tray::paths(), from - to, now);
    }

    pub(super) fn files_rect(&self) -> Rect {
        Rect { x: LEFT, y: self.body_top(), w: FILES_W, h: 120.0 }
    }

    /// The part of the files' card where they scroll.
    pub(super) fn tiles_rect(&self) -> Rect {
        let f = self.files_rect();
        Rect { w: f.w - FILES_END, ..f }
    }

    pub(super) fn clear_rect(&self) -> Rect {
        let f = self.files_rect();
        Rect { x: f.x + f.w - FILES_END + 6.0, y: f.y + f.h - 42.0, w: 30.0, h: 30.0 }
    }

    pub(super) fn tile_rect(&self, i: usize) -> Rect {
        let f = self.files_rect();
        Rect { x: f.x + 14.0 + i as f64 * TILE - self.scrolled(List::Files), y: f.y + 12.0, w: TILE - 6.0, h: 96.0 }
    }

    pub(super) fn remove_rect(&self, i: usize) -> Rect {
        let t = self.tile_rect(i);
        Rect { x: t.x + t.w - 22.0, y: t.y + 2.0, w: 20.0, h: 20.0 }
    }

    pub(super) fn draw_tray(&self, s: &gtk::Snapshot, now: i64) {
        let pal = self.pal.get();
        let start = pango::Alignment::Left;
        let center = pango::Alignment::Center;
        let f = self.files_rect();
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(f.graphene(), self.corner(CARD_RADIUS, f.h)));
        s.append_color(&pal.ink_main.alpha(0.04).rgba(), &f.graphene());
        s.pop();
        self.draw_target(s, &f, self.corner(CARD_RADIUS, f.h), self.land.glow(Landing::Files, now));
        let count = crate::tray::len();
        if count == 0 {
            self.icon(s, "inbox", 28.0, true, pal.accent, f.x + 38.0, f.y + 44.0);
            self.text(s, "Files Tray", 15.0, POINT, pal.accent, f.x + 24.0, f.y + 78.0, 200.0, start);
            self.text(s, "Drop files here to keep them close", 12.0, REST, pal.ink_faint, f.x + 24.0, f.y + 98.0, f.w - 48.0, start);
        } else {
            let room = self.tiles_rect();
            s.push_clip(&room.graphene());
            crate::tray::each(|i, item| {
                let t = self.tile_rect(i);
                let (shift, show) = self.tiles.at(&item.path, now);
                if t.x + shift + t.w < room.x || t.x + shift > room.x + room.w || show < 0.01 {
                    return;
                }
                s.save();
                s.translate(&graphene::Point::new(shift.round() as f32, (RISE * (1.0 - show)).round() as f32));
                s.push_opacity(show);
                let glow = self.feel.glow(Hot::Tile(i), now);
                if glow > 0.01 {
                    s.push_rounded_clip(&gsk::RoundedRect::from_rect(t.graphene(), self.corner(14.0, t.h)));
                    s.append_color(&pal.ink_main.alpha(0.08 * glow).rgba(), &t.graphene());
                    s.pop();
                }
                let (px, py) = (t.x + (t.w - PREVIEW) / 2.0, t.y + 6.0);
                let radius = self.corner(14.0, PREVIEW) as f64;
                match &item.icon {
                    Some(p) if item.picture => self.draw_paintable(s, p, px, py, PREVIEW, radius),
                    icon => {
                        draw::fill(s, &draw::round(px, py, PREVIEW, PREVIEW, radius), pal.ink_main.alpha(0.08));
                        match icon {
                            Some(p) => self.draw_paintable(s, p, px + 10.0, py + 10.0, PREVIEW - 20.0, 0.0),
                            None => self.icon(s, "draft", 30.0, true, pal.ink_sec, px + PREVIEW / 2.0, py + PREVIEW / 2.0),
                        }
                    }
                }
                self.text(s, &item.name, 11.0, REST, pal.ink_main, t.x + 4.0, t.y + 82.0, t.w - 8.0, center);
                if glow > 0.01 {
                    let x = self.remove_rect(i);
                    let (cx, cy) = (x.x + x.w / 2.0, x.y + x.h / 2.0);
                    s.push_opacity(glow);
                    feel::scaled(s, self.feel.scale(Hot::Remove(i), feel::SMALL, now), cx, cy, || {
                        s.push_rounded_clip(&gsk::RoundedRect::from_rect(x.graphene(), 10.0));
                        s.append_color(&pal.risk.mix(pal.ink_main.alpha(0.85), self.feel.glow(Hot::Remove(i), now)).rgba(), &x.graphene());
                        s.pop();
                        self.icon(s, "close", 13.0, false, pal.body.alpha(1.0), cx, cy);
                    });
                    s.pop();
                }
                s.pop();
                s.restore();
            });
            s.pop();
            let r = self.clear_rect();
            let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            self.text(s, &count.to_string(), 13.0, Face::Number(500), pal.ink_meta, r.x, f.y + 27.0, r.w, center);
            feel::scaled(s, self.feel.scale(Hot::Clear, feel::SMALL, now), cx, cy, || {
                s.push_rounded_clip(&gsk::RoundedRect::from_rect(r.graphene(), self.corner(15.0, r.h)));
                s.append_color(&pal.ink_main.alpha(0.07 + 0.10 * self.feel.glow(Hot::Clear, now)).rgba(), &r.graphene());
                s.pop();
                self.icon(s, "delete_sweep", 17.0, false, pal.ink_main.mix(pal.ink_meta, self.feel.glow(Hot::Clear, now)), cx, cy);
            });
        }
        if let Some(crate::share::Status::Failed(e)) = crate::share::status(&crate::share::To::Tray) {
            let w = self.text_width(&e, 12.0, REST).ceil() + 24.0;
            let r = Rect { x: f.x + (f.w - w) / 2.0, y: f.y + f.h - 34.0, w, h: 26.0 };
            draw::fill(s, &gsk::RoundedRect::from_rect(r.graphene(), 13.0), pal.raised.alpha(1.0));
            self.text(s, &e, 12.0, REST, pal.risk, r.x, r.y + r.h / 2.0, r.w, center);
        }
        self.draw_cards(s, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn a_new_file_comes_in_while_the_others_move_aside() {
        let mut tiles = Tiles::default();
        tiles.follow(&paths(&["a", "b"]), &paths(&["new", "a", "b"]), 0.0, 0);
        if motion::reduced() {
            return;
        }
        assert_eq!(tiles.at(Path::new("new"), 0), (0.0, 0.0));
        // They start from where they were.
        assert_eq!(tiles.at(Path::new("a"), 0), (-TILE, 1.0));
        assert_eq!(tiles.at(Path::new("b"), 0), (-TILE, 1.0));
        assert!(tiles.step(100_000));
        assert!(!tiles.step(10_000_000));
        assert_eq!(tiles.at(Path::new("new"), 10_000_000), (0.0, 1.0));
    }

    #[test]
    fn files_carry_on_from_where_they_are_when_more_come() {
        let mut tiles = Tiles::default();
        tiles.follow(&paths(&["a"]), &paths(&["b", "a"]), 0.0, 0);
        let half = tiles.at(Path::new("a"), 150_000).0;
        let showing = tiles.at(Path::new("b"), 150_000).1;
        tiles.follow(&paths(&["b", "a"]), &paths(&["c", "b", "a"]), 0.0, 150_000);
        if motion::reduced() {
            return;
        }
        assert!((tiles.at(Path::new("a"), 150_000).0 - (half - TILE)).abs() < 1e-9);
        assert_eq!(tiles.at(Path::new("b"), 150_000).1, showing);
    }

    #[test]
    fn only_the_files_after_a_removed_one_move() {
        let mut tiles = Tiles::default();
        tiles.follow(&paths(&["a", "b", "c"]), &paths(&["a", "c"]), 0.0, 0);
        if motion::reduced() {
            return;
        }
        assert_eq!(tiles.at(Path::new("a"), 0), (0.0, 1.0));
        assert_eq!(tiles.at(Path::new("c"), 0), (TILE, 1.0));
    }

    #[test]
    fn a_list_scrolled_back_leaves_the_files_where_they_were() {
        let mut tiles = Tiles::default();
        tiles.follow(&paths(&["a", "b"]), &paths(&["new", "a", "b"]), 50.0, 0);
        if motion::reduced() {
            return;
        }
        assert_eq!(tiles.at(Path::new("a"), 0).0, -TILE - 50.0);
    }
}
