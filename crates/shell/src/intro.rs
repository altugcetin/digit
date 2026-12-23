use crate::app::App;
use crate::draw;
use crate::paint::Paint;
use gtk::{cairo, gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::Cell;
use std::rc::Rc;

mod scene;
mod sound;
pub use scene::Rest;

thread_local! {
    /// The screens it still covers.
    static COVERED: Cell<usize> = const { Cell::new(0) };
}

/// Whether it's on a screen right now.
pub fn playing() -> bool {
    COVERED.get() > 0
}

/// Covers every screen when the shell starts: a dot becomes the wordmark, then the backdrop
/// closes onto the notch.
pub fn play(app: &Rc<App>) {
    if !kit::motion::enabled(app.cfg.intro) {
        return;
    }
    // All screens count from the first frame any of them draws, so none misses the beginning.
    let start = Rc::new(Cell::new(None));
    let sound = Rc::new(Cell::new(app.cfg.intro_sound.then(sound::ready).flatten()));
    for monitor in kit::screens::all() {
        cover(app, &monitor, &start, &sound);
    }
}

fn cover(app: &Rc<App>, monitor: &gdk::Monitor, start: &Rc<Cell<Option<i64>>>, sound: &Rc<Cell<Option<std::path::PathBuf>>>) {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some("digit-intro"));
    for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(e, true);
    }
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_monitor(Some(monitor));
    window.add_css_class("digit");
    let paint = Paint::new(-1, -1);
    window.set_child(Some(&paint));
    let (a, p, begun) = (Rc::downgrade(app), paint.downgrade(), start.clone());
    let sound = sound.clone();
    let (mark, output) = (scene::Mark::new(), kit::screens::name(monitor));
    paint.on_draw(move |s| {
        let (Some(app), Some(paint)) = (a.upgrade(), p.upgrade()) else { return };
        let now = paint.frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
        if begun.get().is_none() {
            begun.set(Some(now));
            if let Some(path) = sound.take() { sound::play(&path); }
        }
        let pal = app.palette_at(now);
        let colors = scene::Colors { body: pal.body, ink: pal.ink_main, accent: pal.accent };
        let rest = app.notches.borrow().iter().find(|n| n.output() == output).and_then(|n| n.rest());
        scene::draw(s, &mark, elapsed(&begun, now), paint.width() as f64, paint.height() as f64, &colors, rest);
    });
    window.present();
    if let Some(surface) = window.surface() {
        surface.set_input_region(Some(&cairo::Region::create()));
    }
    COVERED.set(COVERED.get() + 1);
    let (win, start, a) = (window.clone(), start.clone(), Rc::downgrade(app));
    paint.add_tick_callback(move |w, clock| {
        w.queue_draw();
        if !kit::motion::reduced() && elapsed(&start, clock.frame_time()) < scene::END {
            return glib::ControlFlow::Continue;
        }
        let (win, a) = (win.clone(), a.clone());
        glib::idle_add_local_once(move || {
            draw::forget(&win);
            win.destroy();
            COVERED.set(COVERED.get().saturating_sub(1));
            if let Some(app) = a.upgrade().filter(|_| !playing()) {
                app.changed();
            }
            App::trim();
        });
        glib::ControlFlow::Break
    });
}

/// Milliseconds since the first frame.
fn elapsed(start: &Cell<Option<i64>>, now: i64) -> f64 {
    start.get().map_or(0.0, |s| (now - s).max(0) as f64 / 1000.0)
}
