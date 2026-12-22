//! Puts the scene's items on a snapshot.
//!
//! Each word, letter and shape is drawn once, by cairo, into a mask about as large as it's seen,
//! and kept: what moves, turns, grows and colors it from frame to frame is the GPU. GSK's own
//! fills are drawn anew at each size and at each fraction of a pixel, which here is every frame.

use super::color::Rgba;
use super::geom::{LineJoin, Path, Stroke, UNIT};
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

/// What was drawn, by the path, how large (see [`step`]) and the width of the pen along it.
#[derive(Default)]
pub struct Masks {
    kept: HashMap<(u64, i32, i32), Option<Mask>>,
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

/// Draws `path`, or along it with `pen`, `k` pixels to a unit.
fn mask(path: &Path, pen: Option<&gsk::Stroke>, k: f32) -> Option<Mask> {
    let pens: Vec<Option<gsk::Stroke>> = path.parts.iter().map(|p| pen.cloned().or_else(|| p.pen.map(|s| s.gsk()))).collect();
    let bounds = path.parts.iter().zip(&pens).filter_map(|(p, pen)| pen.as_ref().map_or_else(|| p.path.bounds(), |pen| p.path.stroke_bounds(pen))).reduce(|a, b| a.union(&b))?;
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
    let stride = surface.stride() as usize;
    let data = glib::Bytes::from(&*surface.data().ok()?);
    let texture = gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::A8, &data, stride).upcast();
    Some(Mask { texture, at: graphene::Rect::new(x / k, y / k, w / k, h / k), last: 0, uses: 0 })
}

fn rgba(c: Rgba) -> gdk::RGBA {
    gdk::RGBA::new(c.r.clamp(0.0, 1.0), c.g.clamp(0.0, 1.0), c.b.clamp(0.0, 1.0), c.a.clamp(0.0, 1.0))
}

/// Draws `mask` in `color`. As a change of the mask's own color it's drawn at once, however it's
/// turned, where a mask over a color would first be drawn aside.
fn tinted(s: &gtk::Snapshot, mask: &gdk::Texture, at: &graphene::Rect, color: Rgba) {
    let c = rgba(color);
    let mut keep = [0.0; 16];
    keep[15] = c.alpha();
    s.push_color_matrix(&graphene::Matrix::from_float(keep), &graphene::Vec4::new(c.red(), c.green(), c.blue(), 0.0));
    s.append_texture(mask, at);
    s.pop();
}

/// Where an item's layers go: turned already, so that GSK, which draws aside what's turned, does
/// so once for them all.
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
    /// Draws `path`, moved by `by` on the screen, or along it with a pen `width` wide, by `draw`,
    /// which is given its mask and where that goes.
    fn put(&mut self, s: &gtk::Snapshot, path: &Path, p: Place, by: (f32, f32), width: Option<f32>, draw: impl Fn(&gdk::Texture, &graphene::Rect)) {
        let (n, k) = step(p.sx.abs().max(p.sy.abs()) / UNIT * p.scale);
        // In thousandths of an em: it's as good as the same from frame to frame.
        let wide = width.map_or(0, |w| ((w * 1000.0).round() as i32).max(1));
        let mask = self.kept.entry((path.id, n, wide)).or_insert_with(|| {
            let pen = (wide > 0).then(|| Stroke { width: wide as f32 / 1000.0, line_join: LineJoin::Round, ..Default::default() }.gsk());
            mask(path, pen.as_ref(), k)
        });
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
        draw(&m.texture, &m.at);
        s.restore();
    }

    fn fill(&mut self, s: &gtk::Snapshot, path: &Path, p: Place, by: (f32, f32), color: Rgba) {
        if color.a > 0.0 {
            self.put(s, path, p, by, None, |mask, at| tinted(s, mask, at, color));
        }
    }

    fn fill_gradient(&mut self, s: &gtk::Snapshot, path: &Path, p: Place, g: &Gradient) {
        let point = |(x, y): (f32, f32)| graphene::Point::new(x * UNIT - path.at.0, y * UNIT - path.at.1);
        let stops: Vec<gsk::ColorStop> = g.stops.iter().map(|(at, c)| gsk::ColorStop::new(at.clamp(0.0, 1.0), rgba(*c))).collect();
        self.put(s, path, p, (0.0, 0.0), None, |mask, at| {
            s.push_mask(gsk::MaskMode::Alpha);
            s.append_texture(mask, at);
            s.pop();
            if g.repeat {
                s.append_repeating_linear_gradient(at, &point(g.p0), &point(g.p1), &stops);
            } else {
                s.append_linear_gradient(at, &point(g.p0), &point(g.p1), &stops);
            }
            s.pop();
        });
    }

    /// Draws along the outline with a pen `width` wide on the screen.
    fn outline(&mut self, s: &gtk::Snapshot, path: &Path, p: Place, color: Rgba, width: f32) {
        let size = (p.sx * p.sy).abs().sqrt().max(1e-3);
        if color.a > 0.0 {
            self.put(s, path, p, (0.0, 0.0), Some(width / size), |mask, at| tinted(s, mask, at, color));
        }
    }

    pub fn draw(&mut self, s: &gtk::Snapshot, item: &Item, scale: f32) {
        let (path, ts, color, extrude, shadow, gradient, glow, stroke) = match item {
            Item::Text { shaped, ts, color, extrude, shadow, gradient, glow, stroke } => {
                let Some(path) = &shaped.path else { return };
                (path, *ts, *color, *extrude, *shadow, gradient, *glow, *stroke)
            }
            Item::Shape { path, ts, color, shadow, gradient, glow, stroke } => (&**path, *ts, *color, None, *shadow, gradient, *glow, *stroke),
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
            let steps = ((dx.hypot(dy) / 1.2).ceil() as i32).clamp(1, 14);
            for i in (1..=steps).rev() {
                let k = i as f32 / steps as f32;
                self.fill(s, path, p, (dx * k, dy * k), c);
            }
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
