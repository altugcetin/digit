//! The lists of the open sheet that scroll: the tray's files, the devices nearby and the phone's
//! notifications.

use super::*;
use crate::control::{FLING_TAU, Glide, WHEEL_TAU};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum List {
    Files,
    Devices,
    Notes,
}

#[derive(Default)]
pub(super) struct Scroll {
    at: f64,
    glide: Glide,
}

/// How far `n` items `pitch` apart scroll in `room`, with `pad` around them and `gap` between.
fn reach(n: usize, pitch: f64, gap: f64, pad: f64, room: f64) -> f64 {
    if n == 0 { 0.0 } else { (n as f64 * pitch - gap + 2.0 * pad - room).max(0.0) }
}

impl View {
    /// How far `list` can scroll.
    fn reach(&self, list: List) -> f64 {
        match list {
            List::Files => reach(crate::tray::len(), TILE, 6.0, 14.0, self.tiles_rect().w),
            List::Devices => reach(crate::share::devices().len(), DEVICE, 2.0, 0.0, self.devices_rect().h),
            List::Notes => reach(self.note_count(), NOTE, 2.0, 4.0, self.phone_section_rect().h),
        }
    }

    /// How far `list` is scrolled, which may have grown shorter since.
    pub(super) fn scrolled(&self, list: List) -> f64 {
        self.scrolls[list as usize].at.clamp(0.0, self.reach(list)).round()
    }

    /// The scrollable list under the pointer.
    fn list_at_pointer(&self) -> Option<List> {
        let (x, y) = self.pointer.filter(|_| self.open)?;
        let list = match self.tab {
            Tab::Tray if self.tiles_rect().contains(x, y) => List::Files,
            Tab::Tray if self.devices_rect().contains(x, y) => List::Devices,
            Tab::Phone if self.phone_section_rect().contains(x, y) => List::Notes,
            _ => return None,
        };
        (self.reach(list) > 0.0).then_some(list)
    }

    /// Moves `list` by `d`; false once it is at its end.
    fn scroll_by(&mut self, list: List, d: f64) -> bool {
        let end = self.reach(list);
        let s = &mut self.scrolls[list as usize];
        let to = (s.at.clamp(0.0, end) + d).clamp(0.0, end);
        let moved = to != s.at;
        s.at = to;
        moved
    }

    /// Takes the lists' glides on; whether any still moves.
    pub(super) fn scroll_step(&mut self, now: i64) -> bool {
        let mut busy = false;
        for list in [List::Files, List::Devices, List::Notes] {
            let glide = &mut self.scrolls[list as usize].glide;
            if glide.left == 0.0 {
                continue;
            }
            let part = glide.take(now);
            if !self.scroll_by(list, part) && part != 0.0 {
                self.scrolls[list as usize].glide.stop();
            }
            busy |= self.scrolls[list as usize].glide.left != 0.0;
            // Something else is under the pointer now.
            if self.aim(now) {
                self.canvas.set_cursor_from_name(self.hot.is_some_and(|h| h != Hot::Lights).then_some("pointer"));
                busy = true;
            }
        }
        busy
    }

    /// Finds what the pointer is on and lights it; whether it changed.
    pub(super) fn aim(&mut self, now: i64) -> bool {
        let hot = self.pointer.and_then(|(x, y)| self.hot_at(x, y, now));
        if hot == self.hot {
            return false;
        }
        self.hot = hot;
        for (i, glow) in self.glow.iter_mut().enumerate() {
            let on = hot.map(Hot::index) == Some(i);
            glow.go(if on { 1.0 } else { 0.0 }, now, if on { 160 } else { 280 }, motion::STANDARD);
        }
        // A tile stays lit under its own button.
        let tile = match hot {
            Some(Hot::Remove(i)) => Some(Hot::Tile(i)),
            _ => None,
        };
        let keys: Vec<Hot> = hot.into_iter().chain(tile).collect();
        self.feel.hover(&keys, now);
        true
    }

    /// The thin pill at the right of `room` that shows where `list` is, when it scrolls.
    pub(super) fn draw_scrollbar(&self, s: &gtk::Snapshot, list: List, room: &Rect) {
        let reach = self.reach(list);
        if reach <= 0.0 {
            return;
        }
        let track = room.h - 24.0;
        let h = (track * room.h / (room.h + reach)).max(16.0);
        let pill = graphene::Rect::new((room.x + room.w - 8.0) as f32, (room.y + 12.0 + (track - h) * self.scrolled(list) / reach) as f32, 4.0, h as f32);
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(pill, 2.0));
        s.append_color(&self.pal.get().ink_main.alpha(0.2).rgba(), &pill);
        s.pop();
    }
}

impl Notch {
    /// Scrolls the list under the pointer: a wheel notch by an item, gliding, a touchpad along with
    /// the fingers.
    pub(super) fn scroll_list(&self, dx: f64, dy: f64, wheel: bool) -> bool {
        {
            let mut v = self.0.borrow_mut();
            let Some(list) = v.list_at_pointer() else { return false };
            let (d, step) = match list {
                List::Files => (if dx.abs() > dy.abs() { dx } else { dy }, TILE),
                List::Devices => (dy, DEVICE),
                List::Notes => (dy, NOTE),
            };
            if wheel && kit::scroll::enabled() {
                v.scrolls[list as usize].glide.push(d * step, WHEEL_TAU, App::now());
            } else {
                v.scrolls[list as usize].glide.stop();
                v.scroll_by(list, if wheel { d * step } else { d });
            }
        }
        let at = self.0.borrow().pointer;
        self.point(at);
        self.0.borrow().canvas.queue_draw();
        self.kick();
        true
    }

    /// Fingers lifted mid-swipe: the list coasts on with the swipe's speed, slowing down.
    pub(super) fn fling_list(&self, vx: f64, vy: f64) {
        {
            let mut v = self.0.borrow_mut();
            let Some(list) = v.list_at_pointer().filter(|_| kit::scroll::enabled()) else { return };
            let speed = if list == List::Files && vx.abs() > vy.abs() { vx } else { vy };
            v.scrolls[list as usize].glide.push(speed * FLING_TAU / 1e6, FLING_TAU, App::now());
        }
        self.kick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_scrolls_only_as_far_as_what_does_not_fit() {
        // Three notifications fill their card, and so does what is around them.
        assert_eq!(reach(0, NOTE, 2.0, 4.0, 120.0), 0.0);
        assert_eq!(reach(3, NOTE, 2.0, 4.0, 120.0), 0.0);
        assert_eq!(reach(5, NOTE, 2.0, 4.0, 120.0), 2.0 * NOTE);
        assert_eq!(reach(4, TILE, 6.0, 14.0, FILES_W - FILES_END), 0.0);
        assert!(reach(5, TILE, 6.0, 14.0, FILES_W - FILES_END) > 0.0);
    }
}
