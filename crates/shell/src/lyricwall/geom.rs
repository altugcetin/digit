//! Paths and transforms for the scene, by the names and rules of tiny-skia, which it was written
//! against, over GSK's paths.

use gtk::{graphene, gsk, pango};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// GSK's paths have this many units to one of the scene's: words are an em of 1 there, too small
/// for what cairo and GSK round to.
pub const UNIT: f32 = 100.0;

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

impl Rect {
    pub fn from_ltrb(l: f32, t: f32, r: f32, b: f32) -> Option<Self> {
        (l <= r && t <= b && (r - l).is_finite() && (b - t).is_finite()).then_some(Self { l, t, r, b })
    }
}

/// `x' = sx·x + kx·y + tx`, `y' = ky·x + sy·y + ty`. What's `pre_` comes before the rest,
/// what's `post_` after it. Angles are in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub sx: f32,
    pub kx: f32,
    pub ky: f32,
    pub sy: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Transform {
    pub fn identity() -> Self {
        Self::from_row(1.0, 0.0, 0.0, 1.0, 0.0, 0.0)
    }

    pub fn from_row(sx: f32, ky: f32, kx: f32, sy: f32, tx: f32, ty: f32) -> Self {
        Self { sx, kx, ky, sy, tx, ty }
    }

    pub fn from_translate(tx: f32, ty: f32) -> Self {
        Self::from_row(1.0, 0.0, 0.0, 1.0, tx, ty)
    }

    fn from_rotate(angle: f32) -> Self {
        let (sin, cos) = angle.to_radians().sin_cos();
        Self::from_row(cos, sin, -sin, cos, 0.0, 0.0)
    }

    pub fn from_rotate_at(angle: f32, x: f32, y: f32) -> Self {
        Self::from_translate(x, y).pre_rotate(angle).pre_translate(-x, -y)
    }

    pub fn pre_concat(self, o: Self) -> Self {
        Self {
            sx: self.sx * o.sx + self.kx * o.ky,
            kx: self.sx * o.kx + self.kx * o.sy,
            ky: self.ky * o.sx + self.sy * o.ky,
            sy: self.ky * o.kx + self.sy * o.sy,
            tx: self.sx * o.tx + self.kx * o.ty + self.tx,
            ty: self.ky * o.tx + self.sy * o.ty + self.ty,
        }
    }

    pub fn post_concat(self, o: Self) -> Self {
        o.pre_concat(self)
    }

    pub fn pre_translate(self, x: f32, y: f32) -> Self {
        self.pre_concat(Self::from_translate(x, y))
    }

    pub fn post_translate(self, x: f32, y: f32) -> Self {
        self.post_concat(Self::from_translate(x, y))
    }

    pub fn pre_scale(self, x: f32, y: f32) -> Self {
        self.pre_concat(Self::from_row(x, 0.0, 0.0, y, 0.0, 0.0))
    }

    pub fn pre_rotate(self, angle: f32) -> Self {
        self.pre_concat(Self::from_rotate(angle))
    }

    /// The transform without its move, as a rotation after a skew after a scale: the angle, the
    /// skew's angle and the two scales. Nothing when none of what's drawn would be seen.
    pub fn parts(self) -> Option<(f32, f32, f32, f32)> {
        let (angle, sx) = if self.ky.abs() < 1e-6 * self.sx.abs() { (0.0, self.sx) } else { (self.ky.atan2(self.sx), self.sx.hypot(self.ky)) };
        let (sin, cos) = angle.sin_cos();
        let (lean, sy) = (cos * self.kx + sin * self.sy, cos * self.sy - sin * self.kx);
        let skew = (lean / sy).atan().to_degrees();
        let seen = |v: f32| v.is_finite() && v.abs() > 1e-6;
        (seen(sx) && seen(sy) && self.tx.is_finite() && self.ty.is_finite()).then_some((angle.to_degrees(), if skew.abs() < 1e-3 { 0.0 } else { skew }, sx, sy))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub enum LineCap {
    #[default]
    Butt,
    Round,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum LineJoin {
    #[default]
    Miter,
    Round,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stroke {
    pub width: f32,
    pub line_cap: LineCap,
    pub line_join: LineJoin,
}

impl Stroke {
    /// In GSK's units.
    pub fn gsk(&self) -> gsk::Stroke {
        let stroke = gsk::Stroke::new(self.width * UNIT);
        if matches!(self.line_cap, LineCap::Round) {
            stroke.set_line_cap(gsk::LineCap::Round);
        }
        if matches!(self.line_join, LineJoin::Round) {
            stroke.set_line_join(gsk::LineJoin::Round);
        }
        stroke
    }
}

/// One outline: filled, or drawn along with a pen.
#[derive(Clone, Debug)]
pub struct Part {
    pub path: gsk::Path,
    pub pen: Option<Stroke>,
    /// Only what's inside of this is there.
    pub cut: Option<gsk::Path>,
}

#[derive(Clone, Debug)]
pub struct Path {
    /// The same for paths that are the same.
    pub id: u64,
    pub parts: Vec<Part>,
    /// Where the origin is, in GSK's units.
    pub at: (f32, f32),
    /// How many times as wide as its parts it's drawn.
    pub wide: f32,
}

impl Path {
    /// The text of `layout`, its font [`UNIT`] big, with its baseline through the origin.
    /// `weight` and the text tell it from others in the same families. It's made `wide` times as wide.
    pub fn of_text(layout: &pango::Layout, weight: u16, wide: f32) -> Option<Self> {
        let b = gsk::PathBuilder::new();
        b.add_layout(layout);
        let path = b.to_path();
        let at = (0.0, -(layout.baseline() as f32) / pango::SCALE as f32);
        let mut id = DefaultHasher::new();
        (layout.text().as_str(), weight, wide.to_bits(), layout.font_description().and_then(|f| f.family()).as_deref().unwrap_or_default()).hash(&mut id);
        (!path.is_empty()).then(|| Self { id: id.finish(), parts: vec![Part { path, pen: None, cut: None }], at, wide })
    }

    /// The middle of it, and half of how wide and high it is.
    pub fn room(&self) -> Option<((f32, f32), (f32, f32))> {
        let all = self.parts.iter().filter_map(|p| p.path.bounds()).reduce(|a, b| a.union(&b))?;
        let half = (all.width() * self.wide / 2.0 / UNIT, all.height() / 2.0 / UNIT);
        Some((((all.x() * self.wide + self.at.0) / UNIT + half.0, (all.y() + self.at.1) / UNIT + half.1), half))
    }

    /// The path a pen leaves along this one.
    pub fn stroke(&self, stroke: &Stroke, _scale: f32) -> Option<Self> {
        let mut id = DefaultHasher::new();
        (self.id, stroke.width.to_bits(), stroke.line_cap as u8, stroke.line_join as u8).hash(&mut id);
        (stroke.width > 0.0).then(|| Self { id: id.finish(), parts: self.parts.iter().map(|p| Part { path: p.path.clone(), pen: Some(*stroke), cut: p.cut.clone() }).collect(), at: self.at, wide: self.wide })
    }

    /// The part of it inside of the outline `around`.
    pub fn cut(&self, around: &[(f32, f32)]) -> Self {
        let (mut id, b) = (DefaultHasher::new(), gsk::PathBuilder::new());
        self.id.hash(&mut id);
        for (i, (x, y)) in around.iter().enumerate() {
            (x.to_bits(), y.to_bits()).hash(&mut id);
            let (x, y) = ((x * UNIT - self.at.0) / self.wide, y * UNIT - self.at.1);
            if i == 0 { b.move_to(x, y) } else { b.line_to(x, y) }
        }
        b.close();
        let cut = b.to_path();
        Self { id: id.finish(), parts: self.parts.iter().map(|p| Part { cut: Some(cut.clone()), ..p.clone() }).collect(), at: self.at, wide: self.wide }
    }

    /// The corners and some of the points between them along its outlines, `every` so far apart,
    /// each outline by itself.
    pub fn points(&self, every: f32) -> Vec<Vec<(f32, f32)>> {
        const FINE: f32 = 0.012;
        let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
        for p in &self.parts {
            let along = gsk::PathMeasure::new(&p.path);
            let steps = (along.length() / UNIT / FINE).ceil() as usize;
            let mut outlines: Vec<Vec<(f32, f32)>> = Vec::new();
            for i in 0..steps {
                let Some(at) = along.point(i as f32 * FINE * UNIT) else { continue };
                let at = at.position(&p.path);
                let at = ((at.x() * self.wide + self.at.0) / UNIT, (at.y() + self.at.1) / UNIT);
                // It jumps from one outline to the next.
                match outlines.last_mut() {
                    Some(o) if o.last().is_some_and(|l: &(f32, f32)| (l.0 - at.0).hypot(l.1 - at.1) < FINE * 2.5) => o.push(at),
                    _ => outlines.push(vec![at]),
                }
            }
            out.extend(outlines.iter().filter(|o| o.len() > 5).map(|o| thinned(o, (every / FINE).max(2.0) as usize)));
        }
        out
    }
}

/// The corners of a closed outline, and points between them, about `every` steps apart.
fn thinned(o: &[(f32, f32)], every: usize) -> Vec<(f32, f32)> {
    const REACH: usize = 3;
    let n = o.len();
    let bend = |i: usize| {
        let (a, b, c) = (o[(i + n - REACH) % n], o[i], o[(i + REACH) % n]);
        let (u, v) = ((b.0 - a.0, b.1 - a.1), (c.0 - b.0, c.1 - b.1));
        (u.0 * v.1 - u.1 * v.0).atan2(u.0 * v.0 + u.1 * v.1).abs()
    };
    let bends: Vec<f32> = (0..n).map(bend).collect();
    let mut kept: Vec<usize> = (0..n).filter(|&i| bends[i] > 0.7 && (1..=REACH).all(|d| bends[i] >= bends[(i + d) % n] && bends[i] > bends[(i + n - d) % n])).collect();
    if kept.is_empty() {
        kept.push(0);
    }
    let mut out = Vec::new();
    for (k, &from) in kept.iter().enumerate() {
        let to = kept.get(k + 1).copied().unwrap_or(kept[0] + n);
        let parts = ((to - from) as f32 / every as f32).round().max(1.0) as usize;
        out.extend((0..parts).map(|j| o[(from + (to - from) * j / parts) % n]));
    }
    out
}

#[derive(Default)]
pub struct PathBuilder {
    id: DefaultHasher,
    own: gsk::PathBuilder,
    others: Vec<Part>,
}

impl PathBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Notes a step, so that paths of the same steps are known for the same.
    fn note<const N: usize>(&mut self, step: u8, at: [f32; N]) {
        (step, at.map(f32::to_bits)).hash(&mut self.id);
    }

    pub fn from_circle(x: f32, y: f32, r: f32) -> Option<Path> {
        let mut b = Self::new();
        b.push_circle(x, y, r);
        b.finish()
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        self.note(0, [x, y]);
        self.own.move_to(x * UNIT, y * UNIT);
    }

    pub fn line_to(&mut self, x: f32, y: f32) {
        self.note(1, [x, y]);
        self.own.line_to(x * UNIT, y * UNIT);
    }

    pub fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.note(2, [x1, y1, x, y]);
        self.own.quad_to(x1 * UNIT, y1 * UNIT, x * UNIT, y * UNIT);
    }

    pub fn cubic_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.note(3, [x1, y1, x2, y2, x, y]);
        self.own.cubic_to(x1 * UNIT, y1 * UNIT, x2 * UNIT, y2 * UNIT, x * UNIT, y * UNIT);
    }

    pub fn close(&mut self) {
        self.note(4, []);
        self.own.close();
    }

    pub fn push_circle(&mut self, x: f32, y: f32, r: f32) {
        self.note(5, [x, y, r]);
        if r > 0.0 {
            self.own.add_circle(&graphene::Point::new(x * UNIT, y * UNIT), r * UNIT);
        }
    }

    pub fn push_oval(&mut self, o: Rect) {
        self.note(6, [o.l, o.t, o.r, o.b]);
        let (w, h) = (o.r - o.l, o.b - o.t);
        let corner = graphene::Size::new(w / 2.0 * UNIT, h / 2.0 * UNIT);
        self.own.add_rounded_rect(&gsk::RoundedRect::new(graphene::Rect::new(o.l * UNIT, o.t * UNIT, w * UNIT, h * UNIT), corner, corner, corner, corner));
    }

    pub fn push_path(&mut self, path: &Path) {
        path.id.hash(&mut self.id);
        self.others.extend(path.parts.iter().cloned());
    }

    pub fn finish(self) -> Option<Path> {
        let mut parts = self.others;
        let path = self.own.to_path();
        if !path.is_empty() {
            parts.push(Part { path, pen: None, cut: None });
        }
        (!parts.is_empty()).then_some(Path { id: self.id.finish(), parts, at: (0.0, 0.0), wide: 1.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transform_comes_apart_into_its_steps() {
        for ts in [
            Transform::from_translate(3.0, 4.0).pre_rotate(30.0).pre_scale(2.0, 5.0),
            Transform::identity().pre_concat(Transform::from_row(1.0, 0.0, -0.3, 1.0, 0.0, 0.0)).pre_scale(90.0, 80.0),
            Transform::from_rotate_at(-140.0, 7.0, 9.0).pre_concat(Transform::from_row(1.0, 0.0, 0.2, 1.0, 0.0, 0.0)).pre_scale(4.0, -4.0),
            Transform::identity().pre_scale(-3.0, 2.0),
        ] {
            let (angle, skew, sx, sy) = ts.parts().unwrap();
            let again = Transform::from_translate(ts.tx, ts.ty).pre_rotate(angle).pre_concat(Transform::from_row(1.0, 0.0, skew.to_radians().tan(), 1.0, 0.0, 0.0)).pre_scale(sx, sy);
            for (a, b) in [(again.sx, ts.sx), (again.kx, ts.kx), (again.ky, ts.ky), (again.sy, ts.sy)] {
                assert!((a - b).abs() < 1e-3, "{ts:?} {again:?}");
            }
        }
        assert!(Transform::identity().pre_scale(0.0, 1.0).parts().is_none());
        // About the point given, which stays where it is.
        let r = Transform::from_rotate_at(90.0, 5.0, 5.0);
        assert!((r.kx * 5.0 + r.sx * 5.0 + r.tx - 5.0).abs() < 1e-4);
    }
}
