//! Puts the scene's items on a snapshot.
//!
//! Each word, letter and shape is drawn once, by cairo, into a mask about as large as it's seen,
//! and kept: what moves, turns, grows and colors it from frame to frame is the GPU. GSK's own
//! fills are drawn anew at each size and at each fraction of a pixel, which here is every frame.

use super::color::Rgba;
use super::geom::{LineJoin, Part, Path, Stroke, UNIT};
use super::lean::View;
use super::scene::{Gradient, Item};
use gtk::{cairo, gdk, glib, graphene, gsk, prelude::*};
use std::collections::HashMap;

struct Mask {
    texture: gdk::Texture,
    /// Where it goes, in the path's units.
    at: graphene::Rect,
    last: u32,
    uses: u32,
}

/// What of a path is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum What {
    Inside,
    /// What a pen this wide leaves along it, in thousandths of an em.
    Along(i32),
    /// What it leaves when it's drawn that far to the right and down, in 250ths of an em.
    Trail(i32, i32),
}

/// What was drawn, by the path, how large (see [`step`]) and what of it.
#[derive(Default)]
pub struct Masks {
    kept: HashMap<(u64, i32, What), Option<Mask>>,
    frame: u32,
}

/// The most pixels a mask is wide or high.
const MOST: f32 = 2048.0;

/// The step for something seen `k` times as large as its path, and how large it's drawn there: at
/// least as large as seen, and never a fifth larger.
fn step(k: f32) -> (i32, f32) {
    let n = (k.max(1e-4).log2() * 4.0 - 1e-3).ceil() as i32;
    (n, 2f32.powf(n as f32 / 4.0))
}

/// Draws `what` of `path`, `k` pixels to a unit.
fn mask(path: &Path, what: What, k: f32) -> Option<Mask> {
    let pen = if let What::Along(wide) = what { Some(Stroke { width: wide as f32 / 1000.0, line_join: LineJoin::Round, ..Default::default() }.gsk()) } else { None };
    let trail = if let What::Trail(x, y) = what { (x as f32 / 250.0 * UNIT / path.wide, y as f32 / 250.0 * UNIT) } else { (0.0, 0.0) };
    let pens: Vec<Option<gsk::Stroke>> = path.parts.iter().map(|p| pen.clone().or_else(|| p.pen.map(|s| s.gsk()))).collect();
    let within = |(p, pen): (&Part, &Option<gsk::Stroke>)| {
        let all = pen.as_ref().map_or_else(|| p.path.bounds(), |pen| p.path.stroke_bounds(pen))?;
        p.cut.as_ref().map_or(Some(all), |cut| all.intersection(&cut.bounds()?))
    };
    let bounds = path.parts.iter().zip(&pens).filter_map(within).reduce(|a, b| a.union(&b))?;
    let bounds = bounds.union(&bounds.offset_r(trail.0, trail.1));
    let k = k.min((MOST - 4.0) / bounds.width().max(bounds.height()).max(1e-3));
    // A clear edge all around, so that it's soft however it's turned.
    let (x, y) = ((bounds.x() * k).floor() - 1.0, (bounds.y() * k).floor() - 1.0);
    let (w, h) = (((bounds.x() + bounds.width()) * k).ceil() + 1.0 - x, ((bounds.y() + bounds.height()) * k).ceil() + 1.0 - y);
    let mut surface = cairo::ImageSurface::create(cairo::Format::A8, w as i32, h as i32).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        cr.translate(-x as f64, -y as f64);
        cr.scale(k as f64, k as f64);
        for (p, pen) in path.parts.iter().zip(&pens) {
            cr.new_path();
            cr.reset_clip();
            if let Some(cut) = &p.cut {
                cut.to_cairo(&cr);
                cr.clip();
            }
            p.path.to_cairo(&cr);
            match pen {
                Some(pen) => {
                    pen.to_cairo(&cr);
                    cr.stroke().ok()?;
                }
                None => cr.fill().ok()?,
            }
        }
    }
    // Along a trail: half of the way with a copy of it, then a quarter with one of them both, until
    // there's less than a pixel between them.
    let mut left = (trail.0 * k, trail.1 * k);
    while left.0.abs().max(left.1.abs()) >= 0.75 {
        let by = ((left.0 / 2.0).round(), (left.1 / 2.0).round());
        let by = if by == (0.0, 0.0) { (left.0.round(), left.1.round()) } else { by };
        let copy = cairo::ImageSurface::create(cairo::Format::A8, w as i32, h as i32).ok()?;
        for (to, from, at) in [(&copy, &surface, (0.0, 0.0)), (&surface, &copy, by)] {
            let cr = cairo::Context::new(to).ok()?;
            cr.set_source_surface(from, at.0 as f64, at.1 as f64).ok()?;
            cr.paint().ok()?;
        }
        left = (left.0 - by.0, left.1 - by.1);
    }
    let stride = surface.stride() as usize;
    let data = glib::Bytes::from(&*surface.data().ok()?);
    let texture = gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::A8, &data, stride).upcast();
    Some(Mask { texture, at: graphene::Rect::new(x / k, y / k, w / k, h / k), last: 0, uses: 0 })
}

fn rgba(c: Rgba) -> gdk::RGBA {
    gdk::RGBA::new(c.r.clamp(0.0, 1.0), c.g.clamp(0.0, 1.0), c.b.clamp(0.0, 1.0), c.a.clamp(0.0, 1.0))
}

/// Draws `mask` in `color`, by a change of the mask's own color. The nodes are put together here:
/// a snapshot would have the turn within the color, and GSK then first draws aside each word that's
/// turned, every frame.
fn tinted(s: &gtk::Snapshot, mask: &gdk::Texture, at: &graphene::Rect, color: Rgba) {
    let c = rgba(color);
    let mut keep = [0.0; 16];
    keep[15] = c.alpha();
    let offset = graphene::Vec4::new(c.red(), c.green(), c.blue(), 0.0);
    s.append_node(gsk::ColorMatrixNode::new(gsk::TextureNode::new(mask, at), &graphene::Matrix::from_float(keep), &offset));
}

/// Where an item's layers go: turned already.
#[derive(Clone, Copy)]
struct Place {
    angle: f32,
    skew: f32,
    sx: f32,
    sy: f32,
    /// Pixels to a point.
    scale: f32,
}

impl Masks {
    /// Draws `what` of `path`, moved by `by` on the screen, by `draw`, which is given its mask and
    /// where that goes.
    fn put(&mut self, s: &gtk::Snapshot, path: &Path, p: Place, by: (f32, f32), what: What, draw: impl Fn(&gdk::Texture, &graphene::Rect)) {
        let (n, k) = step(p.sx.abs().max(p.sy.abs()) / UNIT * p.scale);
        // A glow is soft: half as large is as good, and takes a quarter of the time.
        let k = if matches!(what, What::Along(wide) if wide >= 50) { k / 2.0 } else { k };
        let mask = self.kept.entry((path.id, n, what)).or_insert_with(|| mask(path, what, k));
        let Some(m) = mask else { return };
        (m.last, m.uses) = (self.frame, m.uses.saturating_add(1));
        s.save();
        if by != (0.0, 0.0) {
            let (sin, cos) = p.angle.to_radians().sin_cos();
            s.translate(&graphene::Point::new(cos * by.0 + sin * by.1, cos * by.1 - sin * by.0));
        }
        if p.skew != 0.0 {
            s.transform(Some(&gsk::Transform::new().skew(p.skew, 0.0)));
        }
        s.scale(p.sx / UNIT, p.sy / UNIT);
        s.translate(&graphene::Point::new(path.at.0, path.at.1));
        if path.wide != 1.0 {
            s.scale(path.wide, 1.0);
        }
        draw(&m.texture, &m.at);
        s.restore();
    }

    fn fill(&mut self, s: &gtk::Snapshot, path: &Path, p: Place, by: (f32, f32), color: Rgba) {
        if color.a > 0.0 {
            self.put(s, path, p, by, What::Inside, |mask, at| tinted(s, mask, at, color));
        }
    }

    fn fill_gradient(&mut self, s: &gtk::Snapshot, path: &Path, p: Place, g: &Gradient) {
        let point = |(x, y): (f32, f32)| graphene::Point::new((x * UNIT - path.at.0) / path.wide, y * UNIT - path.at.1);
        let stops: Vec<gsk::ColorStop> = g.stops.iter().map(|(at, c)| gsk::ColorStop::new(at.clamp(0.0, 1.0), rgba(*c))).collect();
        self.put(s, path, p, (0.0, 0.0), What::Inside, |mask, at| {
            let (from, to) = (point(g.p0), point(g.p1));
            let colors = if g.repeat { gsk::RepeatingLinearGradientNode::new(at, &from, &to, &stops).upcast() } else { gsk::LinearGradientNode::new(at, &from, &to, &stops).upcast() };
            s.append_node(gsk::MaskNode::new(&colors, gsk::TextureNode::new(mask, at), gsk::MaskMode::Alpha));
        });
    }

    /// Draws along the outline with a pen `width` wide on the screen.
    fn outline(&mut self, s: &gtk::Snapshot, path: &Path, p: Place, color: Rgba, width: f32) {
        let size = (p.sx * p.sy).abs().sqrt().max(1e-3);
        if color.a > 0.0 {
            // In steps of a sixteenth, for one that changes with each frame not to be drawn anew in each.
            let wide = (2f32.powf(((width / size * 1000.0).max(1.0).log2() * 12.0).round() / 12.0).round() as i32).max(1);
            self.put(s, path, p, (0.0, 0.0), What::Along(wide), |mask, at| tinted(s, mask, at, color));
        }
    }

    /// Draws the sides of what stands out from the screen, down to `to`, in one go.
    fn sides(&mut self, s: &gtk::Snapshot, path: &Path, p: Place, to: (f32, f32), color: Rgba) {
        if color.a > 0.0 {
            // The way there, as it is before it's turned.
            let (sin, cos) = p.angle.to_radians().sin_cos();
            let (x, y) = (cos * to.0 + sin * to.1, cos * to.1 - sin * to.0);
            let (x, y) = ((x - p.skew.to_radians().tan() * y) / p.sx, y / p.sy);
            let step = |v: f32| (v * 250.0).round().clamp(-250.0, 250.0) as i32;
            self.put(s, path, p, (0.0, 0.0), What::Trail(step(x), step(y)), |mask, at| tinted(s, mask, at, color));
        }
    }

    /// Draws `item` as `view` has it, for a screen with `scale` pixels to a point.
    pub fn draw(&mut self, s: &gtk::Snapshot, item: &Item, view: Option<&View>, scale: f32) {
        let (path, ts, color, extrude, shadow, gradient, glow, stroke) = match item {
            Item::Text { shaped, ts, color, extrude, shadow, gradient, glow, stroke } => {
                let Some(path) = &shaped.path else { return };
                (path, *ts, *color, *extrude, *shadow, gradient, *glow, *stroke)
            }
            Item::Shape { path, ts, color, shadow, gradient, glow, stroke } => (&**path, *ts, *color, None, *shadow, gradient, *glow, *stroke),
        };
        let ts = match (view, path.room()) {
            (Some(view), Some((mid, half))) => view.over(ts, mid, half),
            _ => ts,
        };
        let Some((angle, skew, sx, sy)) = ts.parts() else { return };
        let p = Place { angle, skew, sx, sy, scale };
        s.save();
        s.translate(&graphene::Point::new(ts.tx, ts.ty));
        if angle != 0.0 {
            s.rotate(angle);
        }
        if let Some((c, dx, dy)) = shadow {
            self.fill(s, path, p, (dx, dy), c);
        }
        if let Some((c, dx, dy)) = extrude {
            self.sides(s, path, p, (dx, dy), c);
        }
        // A soft glow: a few wide, faint strokes around the outline.
        if let Some((c, w)) = glow {
            for (k, a) in [(1.0, 0.18), (0.6, 0.28), (0.3, 0.45)] {
                self.outline(s, path, p, c.mul_alpha(a), w * k);
            }
        }
        match gradient {
            Some(g) => self.fill_gradient(s, path, p, g),
            None => self.fill(s, path, p, (0.0, 0.0), color),
        }
        if let Some((c, w)) = stroke {
            self.outline(s, path, p, c, w);
        }
        s.restore();
    }

    /// After a frame: lets go of what's no longer drawn, at once if it was hardly used, as shapes
    /// that change with each frame are.
    pub fn sweep(&mut self) {
        let now = self.frame;
        self.kept.retain(|_, m| m.as_ref().is_some_and(|m| now.wrapping_sub(m.last) <= if m.uses > 4 { 120 } else { 2 }));
        self.frame = now.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_are_a_little_larger_than_seen() {
        for k in [0.02, 0.31, 1.0, 1.3, 7.7] {
            let (n, drawn) = step(k);
            assert!(drawn >= k * 0.998 && drawn < k * 1.2, "{k} {drawn}");
            assert_eq!(step(drawn).0, n);
        }
    }
}
