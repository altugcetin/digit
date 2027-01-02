//! The music glow: while something plays, light in the wallpaper's own colors wanders along the
//! edges of the screen. Each light follows a part of the sound, from the bass to what's highest.
//! It lies right on the wallpaper, under the widgets and the icons.

use crate::app::App;
use crate::lyricwall::{Beat, Rgba, Theme};
use crate::paint::Paint;
use gtk::{gdk, glib, graphene, gsk, prelude::*};
use kit::motion::{self, Tween};
use kit::palette::Rgb;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const COME_MS: i64 = 1400;
const GO_MS: i64 = 900;
/// Between two frames: as often as there's something new to hear.
const FRAME: Duration = Duration::from_millis(33);
/// How soon it has another wallpaper's colors, in microseconds.
const TURN: f32 = 450_000.0;

/// How strong a light is from its middle to its end: soft, without an edge anywhere.
const FALL: [(f32, f32); 6] = [(0.0, 1.0), (0.2, 0.85), (0.42, 0.52), (0.64, 0.21), (0.84, 0.05), (1.0, 0.0)];

thread_local! {
    static GLOWS: RefCell<Vec<(gtk::Overlay, Paint, String)>> = const { RefCell::new(Vec::new()) };
}

/// What's playing or how it's to look changed.
pub fn changed() {
    GLOWS.with_borrow(|g| g.iter().for_each(|(_, p, _)| p.queue_draw()));
}

/// The glow on the screen `output`, if there is to be any.
pub fn on(output: &str) -> Option<Paint> {
    GLOWS.with_borrow(|g| g.iter().find(|g| g.2 == output).map(|g| g.1.clone()))
}

/// Puts it on the screens there are, or takes it off them.
pub fn apply(app: &Rc<App>) {
    let layers = if app.prefs.borrow().desktop_glow { app.wallpapers.layers() } else { Vec::new() };
    let (keep, drop) = GLOWS.take().into_iter().partition::<Vec<_>, _>(|(on, ..)| layers.iter().any(|(_, l)| l == on));
    drop.iter().for_each(|(on, p, _)| on.remove_overlay(p));
    let mut glows = keep;
    for (output, layer) in layers {
        if !glows.iter().any(|(on, ..)| *on == layer) {
            let paint = build(app, output.clone());
            layer.add_overlay(&paint);
            glows.push((layer, paint, output));
        }
    }
    GLOWS.set(glows);
    changed();
}

/// Where the light `i` is on a screen that's one wide and high at `wall`, and how far it goes.
fn place(i: usize, wall: f64) -> (f32, f32, f32) {
    let (t, k) = (wall as f32, i as f32);
    let turn = (45.0 + 90.0 * k).to_radians() + 0.55 * (t * 0.11 + k * 2.1).sin() + 0.25 * (t * 0.27 + k).sin();
    // Along the edges, not around the middle in a circle.
    let (x, y) = (turn.cos(), turn.sin());
    let out = 0.56 / x.abs().max(y.abs());
    (0.5 + x * out, 0.5 + y * out, 0.34 + 0.05 * (t * 0.19 + k * 1.7).sin())
}

/// How strong the light `i` is, 0 to 1. Without anything that listens it's the same all the time.
fn strength(beat: &Beat, i: usize) -> f32 {
    if beat.on { (0.4 * beat.parts[0] + 0.6 * beat.parts[i] + 0.12 * beat.heft).clamp(0.0, 1.0) } else { 0.4 }
}

fn draw(s: &gtk::Snapshot, (w, h): (f32, f32), colors: &[Rgba; 4], beat: &Beat, wall: f64) {
    let all = graphene::Rect::new(0.0, 0.0, w, h);
    for (i, color) in colors.iter().enumerate() {
        let (x, y, far) = place(i, wall);
        let k = strength(beat, i);
        let far = far * (0.86 + 0.3 * k) * w;
        let (at, wide) = ((x * w, y * h), (far, far * 0.85));
        let Some(seen) = graphene::Rect::new(at.0 - wide.0, at.1 - wide.1, wide.0 * 2.0, wide.1 * 2.0).intersection(&all) else { continue };
        let stops = FALL.map(|(at, fall)| gsk::ColorStop::new(at, gdk::RGBA::new(color.r, color.g, color.b, fall * (0.2 + 0.58 * k))));
        s.append_radial_gradient(&seen, &graphene::Point::new(at.0, at.1), wide.0, wide.1, 0.0, 1.0, &stops);
    }
}

/// `color` as light has it: clearer and brighter than on what it's taken from.
fn lit(color: Rgba, dark: bool) -> Rgba {
    let mut c = color.to_hsl();
    (c.s, c.l) = (c.s.clamp(0.72, 0.95), if dark { c.l.clamp(0.58, 0.68) } else { c.l.clamp(0.48, 0.58) });
    c.to_rgba()
}

/// The colors of the lights on `output`: the wallpaper's, or for a grey one some like the accent.
fn colors(app: &App, output: &str, tints: &[Rgb]) -> [Rgba; 4] {
    let of = |c: Rgb| Rgba::new(c.r as f32, c.g as f32, c.b as f32, 1.0);
    let luma = app.wallpapers.top_luma(output, 1.0).unwrap_or(0.0);
    let behind = of(Rgb::new(luma, luma, luma));
    let theme = Theme::new(of(app.palette_at(App::now()).accent), None, behind, behind).with_tints(&tints.iter().map(|c| of(*c)).collect::<Vec<_>>(), behind);
    theme.tints.map(|c| lit(c, theme.dark))
}

fn build(app: &Rc<App>, output: String) -> Paint {
    let paint = Paint::new(-1, -1);
    paint.set_can_target(false);
    let (weak, a) = (paint.downgrade(), Rc::downgrade(app));
    let (view, waits) = (Cell::new(Tween::still(0.0)), Rc::new(Cell::new(false)));
    // The colors it has right now, and since when.
    let had = Cell::new(None::<([Rgba; 4], i64)>);
    paint.on_draw(move |s| {
        let (Some(p), Some(app)) = (weak.upgrade(), a.upgrade()) else { return };
        let now = App::now();
        let to = if app.media.borrow().playing && !app.covered(&output) && !motion::reduced() && !kit::effects::reduced() { 1.0 } else { 0.0 };
        let mut v = view.get();
        if v.target() != to {
            v.go(to, now, if to > 0.0 { COME_MS } else { GO_MS }, motion::STANDARD);
            view.set(v);
        }
        let seen = v.value(now).clamp(0.0, 1.0);
        if seen > 0.001 {
            let to = colors(&app, &output, &app.wallpapers.tints(&output));
            let own = match had.get() {
                Some((had, at)) => std::array::from_fn(|i| had[i].lerp(to[i], 1.0 - (-(now - at) as f32 / TURN).exp())),
                None => to,
            };
            had.set(Some((own, now)));
            s.push_opacity(seen);
            draw(s, (p.width() as f32, p.height() as f32), &own, &crate::spectrum::beat(&app, now), now as f64 / 1e6 % 100_000.0);
            s.pop();
        } else {
            had.set(None);
        }
        // The next one, once this one is out: behind a window that covers the screen none is.
        if (to > 0.0 || !v.settled(now)) && !waits.replace(true) {
            let (weak, waits) = (p.downgrade(), waits.clone());
            glib::timeout_add_local_once(FRAME, move || {
                waits.set(false);
                if let Some(p) = weak.upgrade() {
                    p.queue_draw();
                }
            });
        }
    });
    paint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_stays_along_the_edges() {
        for step in 0..4000 {
            for i in 0..4 {
                let (x, y, far) = place(i, step as f64 * 0.25);
                assert!((x - 0.5).abs().max((y - 0.5).abs()) > 0.55 && (x - 0.5).abs().max((y - 0.5).abs()) < 0.57);
                assert!(far > 0.28 && far < 0.4);
            }
        }
    }

    #[test]
    fn each_light_follows_its_part_of_the_sound() {
        let beat = Beat { on: true, parts: [0.0, 0.0, 1.0, 0.0], ..Beat::default() };
        assert!(strength(&beat, 2) > 0.5 && strength(&beat, 1) == 0.0);
        let bass = Beat { parts: [1.0, 0.0, 0.0, 0.0], ..beat };
        assert!((0..4).all(|i| strength(&bass, i) > 0.3) && strength(&bass, 0) > strength(&bass, 1));
        assert!(strength(&Beat::default(), 0) > 0.0, "it's there without cava too");
    }
}
