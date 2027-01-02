//! Snowfall: soft flakes drift down over the wallpaper, under the widgets and the icons. Far ones
//! are small, faint and slow, near ones larger and faster, and one wind leans on them all.
//! Where a flake is follows from the time alone, so nothing is kept for it between frames.

use crate::app::App;
use crate::paint::Paint;
use gtk::{gdk, glib, graphene, prelude::*};
use kit::motion::{self, Tween};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const COME_MS: i64 = 1800;
const GO_MS: i64 = 900;
/// Screen per flake, in square pixels.
const ROOM: f32 = 6_500.0;
/// How far past the edges flakes come and go.
const PAST: f32 = 24.0;
/// Flakes this slow gain nothing from more than about 60 frames a second, in microseconds each.
const FRAME: i64 = 16_667;

/// How far away flakes are: their radius, how fast they fall in pixels a second, how much is seen
/// of them, and the share that is at least this near.
struct Depth {
    r: f32,
    fall: f32,
    seen: f32,
    share: f32,
}

const DEPTHS: [Depth; 4] = [
    Depth { r: 2.0, fall: 26.0, seen: 0.62, share: 1.0 },
    Depth { r: 3.1, fall: 38.0, seen: 0.8, share: 0.58 },
    Depth { r: 4.6, fall: 54.0, seen: 0.88, share: 0.26 },
    Depth { r: 7.4, fall: 76.0, seen: 0.72, share: 0.07 },
];

struct Fall {
    /// It's turned on; else it goes once the last of it has faded.
    on: Cell<bool>,
    /// A fullscreen app hides it.
    covered: Cell<bool>,
    view: Cell<Tween>,
    ticking: Cell<bool>,
}

struct Snow {
    output: String,
    layer: gtk::Overlay,
    paint: Paint,
    fall: Rc<Fall>,
}

thread_local! {
    static SNOWS: RefCell<Vec<Snow>> = const { RefCell::new(Vec::new()) };
}

/// Whether anything may move changed.
pub fn changed() {
    let all: Vec<_> = SNOWS.with_borrow(|s| s.iter().map(|s| (s.paint.clone(), s.fall.clone())).collect());
    all.iter().for_each(|(p, f)| wake(p, f));
}

/// The snow on the screen `output`, if there is any.
pub fn on(output: &str) -> Option<Paint> {
    SNOWS.with_borrow(|s| s.iter().find(|s| s.output == output && s.fall.view.get().target() > 0.0).map(|s| s.paint.clone()))
}

/// What draws the snow on the screen `output`, whether any falls or not.
pub fn paint(output: &str) -> Option<Paint> {
    SNOWS.with_borrow(|s| s.iter().find(|s| s.output == output).map(|s| s.paint.clone()))
}

/// Lets it snow on the screens there are, or stop.
pub fn apply(app: &Rc<App>) {
    let on = {
        let prefs = app.prefs.borrow();
        prefs.desktop_snow && (!prefs.desktop_snow_weather || app.weather.borrow().as_ref().is_some_and(|w| crate::weather::snows(w.code)))
    };
    let layers = app.wallpapers.layers();
    let (mut snows, gone) = SNOWS.take().into_iter().partition::<Vec<_>, _>(|s| layers.iter().any(|(_, l)| *l == s.layer));
    gone.iter().for_each(|s| s.layer.remove_overlay(&s.paint));
    if on {
        for (output, layer) in layers {
            if !snows.iter().any(|s| s.layer == layer) {
                let (paint, fall) = build(&output);
                layer.add_overlay(&paint);
                snows.push(Snow { output, layer, paint, fall });
            }
        }
    }
    for s in &snows {
        s.fall.on.set(on);
        s.fall.covered.set(app.covered(&s.output));
    }
    SNOWS.set(snows);
    changed();
}

/// A number from 0 to 1 that's always the same for `seed`.
fn chance(seed: u64) -> f32 {
    let mut z = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

/// How far away the flake `i` is, one of [`DEPTHS`].
fn depth(i: u64) -> usize {
    let at = chance(i * 8 + 1);
    DEPTHS.iter().rposition(|d| at < d.share).unwrap_or(0)
}

/// Where the flake `i` is at `t`, in seconds, on a screen `w` by `h`, and how large.
fn place(i: u64, t: f64, (w, h): (f32, f32)) -> (f32, f32, f32) {
    let (d, own) = (&DEPTHS[depth(i)], chance(i * 8 + 2));
    let (wide, high) = (w + 2.0 * PAST, h + 2.0 * PAST);
    let went = chance(i * 8 + 3) as f64 + t * (d.fall * (0.85 + 0.3 * own)) as f64 / high as f64;
    let (turn, down) = (went.floor(), went.fract() as f32);
    // Each time it falls somewhere else.
    let from = chance((i * 8 + 4) ^ (turn as u64) << 24);
    let wave = |every: f64, off: f32| (t / every * std::f64::consts::TAU + off as f64).sin() as f32;
    // What's near moves more in the same wind.
    let wind = d.fall / 76.0 * (46.0 * wave(41.0, 0.0) + 22.0 * wave(17.0, 1.3));
    let sway = (5.0 + 1.4 * d.r) * wave(5.0 + 4.0 * own as f64, own * 40.0);
    let x = (from * wide + 0.1 * down * high + wind + sway).rem_euclid(wide) - PAST;
    (x, down * high - PAST, d.r * (0.85 + 0.3 * chance(i * 8 + 5)))
}

/// A flake at `far`, as large as it's seen twice over: white, soft at its edge, with a trace of
/// shade around it to be seen by on a light wallpaper.
fn flake(far: &Depth) -> gdk::Texture {
    let half = (far.r * 4.0).ceil();
    let side = half as usize * 2;
    let ease = |x: f32| { let x = x.clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) };
    let mut data = Vec::with_capacity(side * side * 4);
    for i in 0..side * side {
        let (x, y) = ((i % side) as f32 + 0.5 - half, (i / side) as f32 + 0.5 - half);
        let out = x.hypot(y) / half;
        let (white, shade) = (far.seen * ease((0.72 - out) / 0.6), 0.12 * far.seen * ease(1.0 - out));
        let c = (white * 255.0).round() as u8;
        data.extend([c, c, c, ((white + shade * (1.0 - white)) * 255.0).round() as u8]);
    }
    gdk::MemoryTexture::new(side as i32, side as i32, gdk::MemoryFormat::R8g8b8a8Premultiplied, &glib::Bytes::from_owned(data), side * 4).upcast()
}

fn draw(s: &gtk::Snapshot, flakes: &[gdk::Texture], salt: u64, (w, h): (f32, f32), t: f64) {
    let count = (w * h / ROOM) as u64;
    for i in (0..count).map(|i| i + salt) {
        let (x, y, r) = place(i, t, (w, h));
        s.append_texture(&flakes[depth(i)], &graphene::Rect::new(x - 2.0 * r, y - 2.0 * r, 4.0 * r, 4.0 * r));
    }
}

fn build(output: &str) -> (Paint, Rc<Fall>) {
    let paint = Paint::new(-1, -1);
    paint.set_can_target(false);
    let fall = Rc::new(Fall { on: Cell::new(true), covered: Cell::new(false), view: Cell::new(Tween::still(0.0)), ticking: Cell::new(false) });
    // Not the same snow on every screen.
    let salt = output.bytes().fold(7u64, |a, b| (a * 31 + b as u64) % 1_000_003) * 1000;
    let (weak, f, flakes) = (paint.downgrade(), fall.clone(), DEPTHS.each_ref().map(flake));
    paint.on_draw(move |s| {
        let Some(p) = weak.upgrade() else { return };
        let now = p.frame_clock().map(|c| c.frame_time()).filter(|t| *t > 0).unwrap_or_else(glib::monotonic_time);
        let seen = f.view.get().value(now).clamp(0.0, 1.0);
        if seen <= 0.001 {
            return;
        }
        if seen < 1.0 {
            s.push_opacity(seen);
        }
        draw(s, &flakes, salt, (p.width() as f32, p.height() as f32), now as f64 / 1e6);
        if seen < 1.0 {
            s.pop();
        }
    });
    (paint, fall)
}

/// Turns `fall` to whether it's to snow now.
fn turn(fall: &Fall, now: i64) {
    let to = if fall.on.get() && !fall.covered.get() && !motion::reduced() && !kit::effects::reduced() { 1.0 } else { 0.0 };
    let mut v = fall.view.get();
    if v.target() != to {
        v.go(to, now, if to > 0.0 { COME_MS } else { GO_MS }, motion::STANDARD);
        fall.view.set(v);
    }
}

/// Draws `paint` for as long as there's snow.
fn wake(paint: &Paint, fall: &Rc<Fall>) {
    turn(fall, App::now());
    if fall.ticking.replace(true) {
        return;
    }
    let (fall, ticks) = (fall.clone(), Cell::new(0));
    paint.add_tick_callback(move |p, clock| {
        let now = clock.frame_time();
        turn(&fall, now);
        let v = fall.view.get();
        if v.target() == 0.0 && v.settled(now) {
            fall.ticking.set(false);
            p.queue_draw();
            if !fall.on.get() {
                let p = p.clone();
                glib::idle_add_local_once(move || drop_off(&p));
            }
            return glib::ControlFlow::Break;
        }
        // Every so many of the screen's frames, evenly.
        let screen = clock.refresh_info(now).0.max(1);
        let every = ((FRAME + screen / 2) / screen).max(1);
        ticks.set(ticks.get() + 1);
        if ticks.get() >= every {
            ticks.set(0);
            p.queue_draw();
        }
        glib::ControlFlow::Continue
    });
}

/// Takes `paint` off its screen, unless it's to snow there again.
fn drop_off(paint: &Paint) {
    let gone = SNOWS.with_borrow_mut(|s| s.iter().position(|s| s.paint == *paint && !s.fall.on.get()).map(|i| s.remove(i)));
    if let Some(s) = gone {
        s.layer.remove_overlay(&s.paint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f32, f32) = (1920.0, 1080.0);

    #[test]
    fn flakes_never_jump_where_they_are_seen() {
        for i in 0..150 {
            let mut had = place(i, 90_000.0, SCREEN);
            for step in 1..6000 {
                let at = place(i, 90_000.0 + step as f64 / 60.0, SCREEN);
                let inside = |p: (f32, f32, f32)| p.0 > -8.0 && p.0 < SCREEN.0 + 8.0 && p.1 > -8.0 && p.1 < SCREEN.1 + 8.0;
                if inside(had) && inside(at) {
                    assert!((at.0 - had.0).abs() < 2.0 && at.1 > had.1 && at.1 - had.1 < 2.0, "flake {i}: {had:?} to {at:?}");
                }
                had = at;
            }
        }
    }

    #[test]
    fn it_snows_evenly_with_few_flakes_near() {
        let all: Vec<_> = (0..4000).map(|i| place(i, 12_345.6, SCREEN)).collect();
        for part in 0..4 {
            let n = all.iter().filter(|p| (p.0 / SCREEN.0 * 4.0) as i32 == part).count();
            assert!((800..1200).contains(&n), "{n} in part {part}");
        }
        let near = (0..4000).filter(|i| depth(*i) == 3).count();
        assert!((200..360).contains(&near), "{near} near");
    }
}
