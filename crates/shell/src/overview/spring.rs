//! How the workspaces move: on springs that never bounce, take as long as the way is far, and go on
//! from the speed they have when they're sent elsewhere.

use crate::panel_corner::Rect;
use kit::motion;

/// How long a short way takes, in ms, and one across the screen: until 99% of it is behind.
const SHORT: f64 = 240.0;
const LONG: f64 = 350.0;
/// How far a critically damped spring of strength 1 takes to be 99% there.
const THERE: f64 = 6.638;
/// As good as there, as a part of what's counted in.
const CLOSE: f64 = 0.001;

/// How long `way` takes where `across` is a whole screen.
pub fn span(way: f64, across: f64) -> f64 {
    SHORT + (LONG - SHORT) * (way.abs() / across.max(1.0)).min(1.0)
}

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    from: f64,
    to: f64,
    /// A second, as it sets off.
    speed: f64,
    start: i64,
    /// 0 while it's still.
    pull: f64,
    /// What counts as there.
    close: f64,
}

impl Spring {
    pub fn still(v: f64) -> Self {
        Self { from: v, to: v, speed: 0.0, start: 0, pull: 0.0, close: CLOSE }
    }

    /// One that's counted in pixels.
    fn pixels(v: f64) -> Self {
        Self { close: 0.4, ..Self::still(v) }
    }

    pub fn set(&mut self, v: f64) {
        *self = Self { close: self.close, ..Self::still(v) };
    }

    pub fn target(&self) -> f64 {
        self.to
    }

    /// How far off it is, and how fast it goes.
    fn now(&self, now: i64) -> (f64, f64) {
        if self.pull <= 0.0 {
            return (0.0, 0.0);
        }
        let t = (now - self.start).max(0) as f64 / 1e6;
        let (off, w) = (self.from - self.to, self.pull);
        let push = self.speed + w * off;
        let left = (-w * t).exp();
        ((off + push * t) * left, (self.speed - w * push * t) * left)
    }

    pub fn value(&self, now: i64) -> f64 {
        self.to + self.now(now).0
    }

    pub fn speed(&self, now: i64) -> f64 {
        self.now(now).1
    }

    pub fn settled(&self, now: i64) -> bool {
        self.within(now, self.close)
    }

    /// Whether it's no further off than `close`, and won't be again.
    pub fn within(&self, now: i64, close: f64) -> bool {
        let (off, speed) = self.now(now);
        self.pull <= 0.0 || off.abs() <= close && speed.abs() <= close * self.pull
    }

    /// On to `to` from where it is, as fast as it goes now, to be there in `ms`.
    pub fn go(&mut self, to: f64, now: i64, ms: f64) {
        self.throw(to, now, ms, self.speed(now));
    }

    /// The same at a speed of its own.
    pub fn throw(&mut self, to: f64, now: i64, ms: f64, speed: f64) {
        if motion::reduced() {
            self.set(to);
            return;
        }
        let ms = motion::paced_us((ms * 1000.0) as i64) as f64 / 1000.0;
        *self = Self { from: self.value(now), to, speed, start: now, pull: THERE * 1000.0 / ms.max(1.0), close: self.close };
    }

    /// Goes on as it was, `by` further along: what it counts from moved.
    pub fn shift(&mut self, by: f64) {
        self.from += by;
        self.to += by;
    }

    /// The same way counted from `zero` and in units `k` as large.
    fn recount(&mut self, zero: f64, k: f64) {
        (self.from, self.to, self.speed) = ((self.from - zero) / k, (self.to - zero) / k, self.speed / k);
    }
}

/// Where something is, on its way to somewhere else.
#[derive(Clone, Copy, Debug)]
pub struct Place([Spring; 4]);

impl Place {
    pub fn still(r: Rect) -> Self {
        Self([r.x, r.y, r.w, r.h].map(Spring::pixels))
    }

    pub fn at(&self, now: i64) -> Rect {
        let [x, y, w, h] = self.0.map(|s| s.value(now));
        Rect { x, y, w, h }
    }

    pub fn target(&self) -> Rect {
        let [x, y, w, h] = self.0.map(|s| s.to);
        Rect { x, y, w, h }
    }

    pub fn settled(&self, now: i64) -> bool {
        self.0.iter().all(|s| s.settled(now))
    }

    /// On to `to`, on a screen `across` wide.
    pub fn go(&mut self, to: Rect, now: i64, across: f64) {
        if self.target() != to {
            self.send(to, now, across, None);
        }
    }

    /// The same, let go at a speed.
    pub fn throw(&mut self, to: Rect, now: i64, across: f64, speed: (f64, f64)) {
        self.send(to, now, across, Some(speed));
    }

    fn send(&mut self, to: Rect, now: i64, across: f64, speed: Option<(f64, f64)>) {
        let from = self.at(now);
        let (dx, dy) = (to.x + to.w / 2.0 - from.x - from.w / 2.0, to.y + to.h / 2.0 - from.y - from.h / 2.0);
        let ms = span(dx.hypot(dy).max((to.w - from.w).abs()), across);
        let [x, y, w, h] = &mut self.0;
        let (vx, vy) = speed.unwrap_or((x.speed(now), y.speed(now)));
        x.throw(to.x, now, ms, vx);
        y.throw(to.y, now, ms, vy);
        w.go(to.w, now, ms);
        h.go(to.h, now, ms);
    }

    /// The same place on something else: counted from its corner, in units `k` as large.
    pub fn recount(&mut self, (x, y): (f64, f64), k: f64) {
        for (s, zero) in self.0.iter_mut().zip([x, y, 0.0, 0.0]) {
            s.recount(zero, k);
        }
    }
}

/// How fast the hand moves, from where it was when.
#[derive(Clone, Copy, Debug, Default)]
pub struct Hand {
    speed: (f64, f64),
    last: i64,
}

impl Hand {
    /// It moved by `dx`, `dy`.
    pub fn moved(&mut self, (dx, dy): (f64, f64), now: i64) {
        let dt = (now - self.last) as f64 / 1e6;
        self.last = now;
        if dt > 0.1 {
            self.speed = (0.0, 0.0);
            return;
        }
        // What comes at one moment belongs to the next one.
        let (dt, k) = (dt.max(0.002), 0.45);
        self.speed = (self.speed.0 + (dx / dt - self.speed.0) * k, self.speed.1 + (dy / dt - self.speed.1) * k);
    }

    /// Its speed a second as it lets go; none if it rested before.
    pub fn let_go(&self, now: i64) -> (f64, f64) {
        if now - self.last > 60_000 { (0.0, 0.0) } else { self.speed }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1000;

    #[test]
    fn a_spring_is_there_in_its_time_and_never_past() {
        motion::apply(false);
        let mut s = Spring::still(0.0);
        s.go(1.0, 0, 300.0);
        let ms = motion::paced(300);
        assert!((s.value(ms * MS) - 0.99).abs() < 0.002, "{}", s.value(ms * MS));
        let mut before = 0.0;
        for t in 0..2000 {
            let v = s.value(t * MS);
            assert!(v >= before && v <= 1.0, "{t}: {v}");
            before = v;
        }
        assert!(s.settled(2000 * MS) && !s.settled(100 * MS));
    }

    #[test]
    fn one_sent_back_goes_on_at_its_speed_first() {
        motion::apply(false);
        let mut s = Spring::still(0.0);
        s.go(1.0, 0, 300.0);
        let (at, speed) = (s.value(60 * MS), s.speed(60 * MS));
        assert!(speed > 1.0);
        s.go(0.0, 60 * MS, 300.0);
        assert!((s.value(60 * MS) - at).abs() < 1e-9 && (s.speed(60 * MS) - speed).abs() < 1e-9);
        assert!(s.value(64 * MS) > at, "it turns, it doesn't jump");
        assert!(s.value(900 * MS).abs() < 0.01);
    }

    #[test]
    fn a_long_way_takes_longer_and_all_of_them_are_straight() {
        motion::apply(false);
        assert!(span(0.0, 1920.0) == SHORT && span(4000.0, 1920.0) == LONG && span(900.0, 1920.0) > span(200.0, 1920.0));
        let mut p = Place::still(Rect { x: 0.0, y: 0.0, w: 100.0, h: 100.0 });
        p.go(Rect { x: 800.0, y: 300.0, w: 300.0, h: 200.0 }, 0, 1920.0);
        for t in [30, 100, 200] {
            let r = p.at(t * MS);
            let way = r.x / 800.0;
            assert!(way > 0.0 && way < 1.0 && (r.y / 300.0 - way).abs() < 1e-6 && ((r.w - 100.0) / 200.0 - way).abs() < 1e-6, "{r:?}");
        }
        assert!(p.settled(3000 * MS) && p.at(3000 * MS).x.round() == 800.0);
    }

    #[test]
    fn a_place_counted_on_another_card_is_the_same_on_the_screen() {
        motion::apply(false);
        let mut p = Place::still(Rect { x: 10.0, y: 20.0, w: 300.0, h: 200.0 });
        p.go(Rect { x: 700.0, y: 90.0, w: 300.0, h: 200.0 }, 0, 1920.0);
        // From a card at 100, 50 and half as large to one at 800, 50 and a quarter as large.
        let on = |p: &Place, now, (x, y, k): (f64, f64, f64)| (x + p.at(now).x * k, y + p.at(now).y * k, p.at(now).w * k);
        let now = 80 * MS;
        let (before, speed) = (on(&p, now, (100.0, 50.0, 0.5)), p.0[0].speed(now) * 0.5);
        let (old, new) = ((100.0, 50.0, 0.5), (800.0, 50.0, 0.25));
        p.recount(((new.0 - old.0) / old.2, (new.1 - old.1) / old.2), new.2 / old.2);
        let after = on(&p, now, new);
        assert!((before.0 - after.0).abs() < 1e-6 && (before.1 - after.1).abs() < 1e-6 && (before.2 - after.2).abs() < 1e-6);
        assert!((p.0[0].speed(now) * 0.25 - speed).abs() < 1e-6);
    }

    #[test]
    fn a_hand_that_rested_throws_nothing() {
        let mut hand = Hand::default();
        for i in 1..10 {
            hand.moved((8.0, 0.0), 1_000_000 + i * 8 * MS);
        }
        let last = 1_000_000 + 9 * 8 * MS;
        assert!((hand.let_go(last + 5 * MS).0 - 1000.0).abs() < 60.0);
        assert_eq!(hand.let_go(last + 200 * MS), (0.0, 0.0));
    }
}
