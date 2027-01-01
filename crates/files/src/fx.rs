//! Items in the file views gliding to where a change to the folder puts them: those that stay
//! move over, those gone shrink away and those new fade in. It follows Reduce motion and gives
//! way to a newer change. What moves is drawn as pictures on a canvas over the views, so a frame
//! of motion only draws again and never lays the window out.

use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, prelude::*};
use kit::motion::{Curve, STANDARD};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

/// A picture on the canvas: where its top left is, how large it's scaled about its middle,
/// how opaque, and what it's clipped to.
#[derive(Clone)]
struct Sprite {
    image: gdk::Paintable,
    rect: graphene::Rect,
    x: f32,
    y: f32,
    scale: f32,
    opacity: f64,
    clip: graphene::Rect,
}

impl Sprite {
    fn new(image: gdk::Paintable, rect: graphene::Rect, clip: graphene::Rect) -> Self {
        Self { image, rect, x: rect.x(), y: rect.y(), scale: 1.0, opacity: 1.0, clip }
    }

    fn draw(&self, s: &gtk::Snapshot) {
        if self.opacity <= 0.0 {
            return;
        }
        s.push_clip(&self.clip);
        s.save();
        let (w, h) = (self.rect.width(), self.rect.height());
        s.translate(&graphene::Point::new(self.x + w / 2.0, self.y + h / 2.0));
        s.scale(self.scale, self.scale);
        s.translate(&graphene::Point::new(-w / 2.0, -h / 2.0));
        s.push_opacity(self.opacity);
        self.image.snapshot(s, w as f64, h as f64);
        s.pop();
        s.restore();
        s.pop();
    }
}

mod imp {
    use super::Sprite;
    use gtk::glib;
    use gtk::subclass::prelude::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct Canvas {
        /// Items gliding, and those gone shrinking away.
        pub(super) glide: RefCell<Vec<Sprite>>,
        /// The folder left, going while the one opened comes.
        pub(super) page: RefCell<Option<Sprite>>,
        /// The views' own items hidden or fading in while the glide runs.
        pub(super) touched: RefCell<Vec<glib::WeakRef<gtk::Widget>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "DigitFilesMotion";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Canvas {}

    impl WidgetImpl for Canvas {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            for sprite in self.page.borrow().iter().chain(self.glide.borrow().iter()) {
                sprite.draw(snapshot);
            }
        }
    }
}

glib::wrapper! {
    /// Draws the motions over the views; it takes no clicks and asks for no room.
    pub struct Canvas(ObjectSubclass<imp::Canvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Canvas {
    pub fn new() -> Self {
        let c: Self = glib::Object::new();
        c.set_can_target(false);
        c
    }

    /// Whether anything is on its way.
    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.imp().page.borrow().is_some() || !self.imp().glide.borrow().is_empty()
    }
}

pub fn on() -> bool {
    !kit::motion::reduced() && gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

/// Where a folder opened is from the one left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    In,
    Out,
    /// Somewhere else altogether: nothing slides, it only fades over.
    Across,
}

impl Way {
    /// How far right of its place the folder opened starts, and as far left the one left ends.
    fn side(self) -> f64 {
        const FAR: f64 = 40.0;
        match self { Way::In => FAR, Way::Out => -FAR, Way::Across => 0.0 }
    }

    pub fn between(from: &gtk::gio::File, to: &gtk::gio::File) -> Self {
        if to.has_prefix(from) { Way::In } else if from.has_prefix(to) { Way::Out } else { Way::Across }
    }
}

/// Just before `stage` shows another folder: what it shows now slides away and fades, as a picture
/// that takes no clicks, and the new folder comes in with it. One still on its way is taken over
/// as it stands, so going on fast never waits for it.
pub fn turn(canvas: &Canvas, stage: &crate::moved::Moved, way: Way) {
    settle(canvas);
    let Some(rect) = stage.compute_bounds(canvas) else { return };
    let left = Sprite::new(gtk::WidgetPaintable::new(Some(stage)).current_image(), rect, rect);
    *canvas.imp().page.borrow_mut() = Some(left);
    let (c, s) = (canvas.downgrade(), stage.downgrade());
    let step = move |e: f64| {
        let (Some(c), Some(s)) = (c.upgrade(), s.upgrade()) else { return };
        if let Some(p) = c.imp().page.borrow_mut().as_mut() {
            p.x = p.rect.x() - (way.side() * e).round() as f32;
            p.opacity = (1.0 - e / 0.6).max(0.0);
        }
        s.set_dx(way.side() * (1.0 - e));
        s.set_opacity(((e - 0.3) / 0.7).clamp(0.0, 1.0));
        c.queue_draw();
    };
    step(0.0);
    let c = canvas.downgrade();
    run(canvas.upcast_ref(), "fx-page", 220, STANDARD, step, move || {
        if let Some(c) = c.upgrade() {
            c.imp().page.take();
        }
    });
}

/// Whether changing folders moves: its own setting, and Reduce motion over it.
pub fn folders() -> bool {
    on() && kit::motion::on(kit::motion::Part::Folders)
}

/// What's about to be taken out of a row drifts on to the right and fades, as pictures.
pub fn drop_off(canvas: &Canvas, going: &[gtk::Widget]) {
    settle(canvas);
    let clip = graphene::Rect::new(0.0, 0.0, canvas.width() as f32, canvas.height() as f32);
    let sprites: Vec<Sprite> = going.iter().filter_map(|w| Some(Sprite::new(gtk::WidgetPaintable::new(Some(w)).current_image(), w.compute_bounds(canvas)?, clip))).collect();
    if sprites.is_empty() {
        return;
    }
    *canvas.imp().glide.borrow_mut() = sprites;
    canvas.queue_draw();
    let (c, end) = (canvas.downgrade(), canvas.downgrade());
    run(canvas.upcast_ref(), "fx-glide", 180, STANDARD, move |e| {
        let Some(c) = c.upgrade() else { return };
        for s in c.imp().glide.borrow_mut().iter_mut() {
            s.x = s.rect.x() + (12.0 * e).round() as f32;
            s.opacity = 1.0 - e;
        }
        c.queue_draw();
    }, move || {
        if let Some(c) = end.upgrade() {
            settle(&c);
        }
    });
}

/// Runs `step` from 0 to 1 along `curve` over `ms`, from the next frame on, then `done`. A newer
/// motion on `widget` under the same `key` takes over, and this one stops where it is.
fn run(widget: &gtk::Widget, key: &'static str, ms: i64, curve: Curve, step: impl Fn(f64) + 'static, done: impl FnOnce() + 'static) {
    let generation = kit::tag::get::<u64>(widget, key).unwrap_or(0) + 1;
    kit::tag::set(widget, key, generation);
    let ms = kit::motion::paced(ms);
    let start = Cell::new(None::<i64>);
    let done = RefCell::new(Some(done));
    widget.add_tick_callback(move |w, clock| {
        if kit::tag::get::<u64>(w, key) != Some(generation) {
            return glib::ControlFlow::Break;
        }
        let now = clock.frame_time();
        let from = start.get().unwrap_or(now);
        start.set(Some(from));
        let x = ((now - from) as f64 / (ms * 1000) as f64).min(1.0);
        step(curve.at(x));
        if x < 1.0 {
            return glib::ControlFlow::Continue;
        }
        if let Some(done) = done.borrow_mut().take() {
            done();
        }
        glib::ControlFlow::Break
    });
}

/// Stops the motion under `key` on `widget`, wherever it is.
fn halt(widget: &gtk::Widget, key: &'static str) {
    let generation = kit::tag::get::<u64>(widget, key).unwrap_or(0) + 1;
    kit::tag::set(widget, key, generation);
}

/// What the items on screen looked like and where they were, just before a change.
pub struct Before {
    host: gtk::Widget,
    shots: Vec<(String, graphene::Rect, gdk::Paintable)>,
}

/// Takes in `units`, each item's key and the widget its view lays it out in.
pub fn capture(canvas: &Canvas, units: &[(String, gtk::Widget)]) -> Option<Before> {
    let host = units.first()?.1.parent()?;
    let shots = units
        .iter()
        .filter_map(|(key, unit)| {
            let rect = unit.compute_bounds(canvas)?;
            (rect.width() > 0.0 && rect.height() > 0.0).then(|| (key.clone(), rect, gtk::WidgetPaintable::new(Some(unit)).current_image()))
        })
        .collect();
    Some(Before { host, shots })
}

/// Ends the glide under way at once: everything where it belongs, as it is.
pub fn settle(canvas: &Canvas) {
    halt(canvas.upcast_ref(), "fx-glide");
    canvas.imp().glide.borrow_mut().clear();
    for w in canvas.imp().touched.take().iter().filter_map(|w| w.upgrade()) {
        w.set_opacity(1.0);
    }
    canvas.queue_draw();
}

/// After the change, with the views laid out anew: each item still on screen glides from where
/// it was to where it is; those gone from the folder shrink away where they were, and those
/// only pushed out of sight go on the way the rest went; those new fade in. `listed` tells
/// whether an item is still in the folder.
pub fn glide(canvas: &Canvas, before: Before, units: &[(String, gtk::Widget)], listed: impl Fn(&str) -> bool) {
    settle(canvas);
    let Some(clip) = before.host.compute_bounds(canvas) else { return };
    let after: HashMap<&str, (&gtk::Widget, graphene::Rect)> =
        units.iter().filter(|(_, u)| u.parent().is_some_and(|p| p == before.host)).filter_map(|(k, u)| Some((k.as_str(), (u, u.compute_bounds(canvas)?)))).collect();
    let mut moved = Vec::new();
    let mut leaving = Vec::new();
    // Each picture, the way it goes, and whether it shrinks away.
    let mut sprites = Vec::new();
    let mut touched = Vec::new();
    for (key, was, image) in &before.shots {
        match after.get(key.as_str()) {
            Some((unit, now)) if (now.x() - was.x()).abs() > 0.5 || (now.y() - was.y()).abs() > 0.5 => {
                unit.set_opacity(0.0);
                touched.push(unit.downgrade());
                let d = (now.x() - was.x(), now.y() - was.y());
                moved.push(d);
                sprites.push((Sprite::new(image.clone(), *was, clip), d, false));
            }
            Some(_) => {}
            None => leaving.push((Sprite::new(image.clone(), *was, clip), listed(key))),
        }
    }
    // Where the items that stay went, on the whole: the way those pushed out of sight go too.
    let n = moved.len().max(1) as f32;
    let way = (moved.iter().map(|m| m.0).sum::<f32>() / n, moved.iter().map(|m| m.1).sum::<f32>() / n);
    for (sprite, still_listed) in leaving {
        sprites.push((sprite, if still_listed { way } else { (0.0, 0.0) }, !still_listed));
    }
    let known: HashSet<&str> = before.shots.iter().map(|(k, _, _)| k.as_str()).collect();
    let mut coming = Vec::new();
    for (key, (unit, _)) in &after {
        if !known.contains(key) {
            unit.set_opacity(0.0);
            touched.push(unit.downgrade());
            coming.push(unit.downgrade());
        }
    }
    if sprites.is_empty() && coming.is_empty() {
        return;
    }
    let paths: Vec<((f32, f32), bool)> = sprites.iter().map(|(_, d, gone)| (*d, *gone)).collect();
    *canvas.imp().glide.borrow_mut() = sprites.into_iter().map(|(s, _, _)| s).collect();
    *canvas.imp().touched.borrow_mut() = touched;
    canvas.queue_draw();
    let c = canvas.downgrade();
    let back = c.clone();
    run(canvas.upcast_ref(), "fx-glide", 260, STANDARD, move |e| {
        let Some(c) = c.upgrade() else { return };
        let k = e as f32;
        for (s, ((dx, dy), gone)) in c.imp().glide.borrow_mut().iter_mut().zip(&paths) {
            s.x = s.rect.x() + dx * k;
            s.y = s.rect.y() + dy * k;
            if *gone {
                s.scale = 1.0 - 0.15 * k;
                s.opacity = (1.0 - e * 1.4).max(0.0);
            }
        }
        let shown = ((e - 0.2) / 0.8).clamp(0.0, 1.0);
        for w in coming.iter().filter_map(|w| w.upgrade()) {
            w.set_opacity(shown);
        }
        c.queue_draw();
    }, move || {
        if let Some(c) = back.upgrade() {
            settle(&c);
        }
    });
}

/// The widget a grid or list lays out for one item (its cell or row), around `inner`.
pub fn unit(inner: &gtk::Widget) -> Option<gtk::Widget> {
    let mut w = inner.clone();
    loop {
        let p = w.parent()?;
        if p.is::<gtk::GridView>() || p.is::<gtk::ListView>() {
            return Some(w);
        }
        w = p;
    }
}

#[cfg(test)]
mod tests {
    use super::Way;
    use gtk::gio::File;

    #[test]
    fn a_folder_is_in_out_of_or_across_from_another() {
        let way = |a: &str, b: &str| Way::between(&File::for_path(a), &File::for_path(b));
        assert_eq!(way("/home/a", "/home/a/b"), Way::In);
        assert_eq!(way("/home/a", "/home/a/b/c"), Way::In);
        assert_eq!(way("/home/a/b", "/home"), Way::Out);
        assert_eq!(way("/home/a", "/home/ab"), Way::Across);
        assert_eq!(way("/home/a", "/srv"), Way::Across);
    }
}
