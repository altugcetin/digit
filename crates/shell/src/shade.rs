//! The soft shade under the menu bar, right on the wallpaper: under the windows, and still
//! there while the bar itself is away on an empty desktop.

use crate::app::App;
use crate::paint::Paint;
use gtk::{glib, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static SHADES: RefCell<Vec<(String, gtk::Overlay, Paint)>> = const { RefCell::new(Vec::new()) };
}

/// Whether it's on the wallpaper of `output`. One that another program draws can't have it, and
/// the bar draws it there.
pub fn on(output: &str) -> bool {
    SHADES.with_borrow(|s| s.iter().any(|(o, ..)| o == output))
}

/// The bar moved or looks different, or the wallpaper is another one.
pub fn changed() {
    SHADES.with_borrow(|s| s.iter().for_each(|(.., p)| p.queue_draw()));
}

/// Puts it on the screens there are.
pub fn apply(app: &Rc<App>) {
    let layers = app.wallpapers.layers();
    let (keep, drop) = SHADES.take().into_iter().partition::<Vec<_>, _>(|(o, on, _)| layers.iter().any(|(output, l)| l == on && output == o));
    drop.iter().for_each(|(_, on, p)| on.remove_overlay(p));
    let mut shades = keep;
    for (output, layer) in layers {
        if !shades.iter().any(|(_, on, _)| *on == layer) {
            let paint = build(app, output.clone());
            layer.add_overlay(&paint);
            shades.push((output, layer, paint));
        }
    }
    SHADES.set(shades);
    changed();
    app.notches.borrow().iter().for_each(|n| n.redraw_strip());
}

/// Draws the shade of `output`, `w` wide and as strong as `k`.
pub fn draw(s: &gtk::Snapshot, app: &App, output: &str, w: f64, k: f64, now: i64) {
    if k > 0.0 {
        app.notches.borrow().iter().for_each(|n| n.draw_shade(s, output, w, k, now));
    }
}

fn build(app: &Rc<App>, output: String) -> Paint {
    let paint = Paint::new(-1, -1);
    paint.set_can_target(false);
    let (weak, a) = (paint.downgrade(), Rc::downgrade(app));
    paint.on_draw(move |s| {
        let (Some(p), Some(app)) = (weak.upgrade(), a.upgrade()) else { return };
        let now = p.frame_clock().map_or_else(glib::monotonic_time, |c| c.frame_time());
        draw(s, &app, &output, p.width() as f64, 1.0, now);
    });
    paint
}
