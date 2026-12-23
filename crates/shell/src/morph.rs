//! Text that turns into the same text set another way: its outlines go from where one has them to
//! where the other does, so its place, size and weight all change as one, at any fraction of a
//! pixel.

use gtk::cairo::{self, PathSegment};
use gtk::{gdk, gsk, prelude::*};

/// Outlines, where they are on the screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline(Vec<PathSegment>);

type Point = (f64, f64);

/// `seg` with each of its points by `f`.
fn each(seg: &PathSegment, mut f: impl FnMut(Point) -> Point) -> PathSegment {
    match *seg {
        PathSegment::MoveTo(a) => PathSegment::MoveTo(f(a)),
        PathSegment::LineTo(a) => PathSegment::LineTo(f(a)),
        PathSegment::CurveTo(a, b, c) => PathSegment::CurveTo(f(a), f(b), f(c)),
        PathSegment::ClosePath => PathSegment::ClosePath,
    }
}

fn points(seg: &PathSegment) -> Vec<Point> {
    let mut out = Vec::new();
    each(seg, |p| {
        out.push(p);
        p
    });
    out
}

impl Outline {
    /// The outlines of `layout`, drawn `k` times as large with its corner at `at`.
    pub fn of(layout: &gtk::pango::Layout, at: Point, k: f64) -> Self {
        // Cairo keeps points in 256ths of a pixel: larger, they're finer.
        const FINE: f64 = 16.0;
        let segs = || {
            let cr = cairo::Context::new(cairo::ImageSurface::create(cairo::Format::A8, 1, 1)?)?;
            cr.scale(FINE, FINE);
            kit::paint::path(&cr, layout);
            cr.identity_matrix();
            Ok::<Vec<PathSegment>, cairo::Error>(cr.copy_path()?.iter().collect())
        };
        let k = k / FINE;
        Self(segs().unwrap_or_default().iter().map(|s| each(s, |p| (at.0 + p.0 * k, at.1 + p.1 * k))).collect())
    }

    /// Left, top, width and height of the box around all its points.
    fn room(&self) -> (f64, f64, f64, f64) {
        let (mut a, mut b) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
        for (x, y) in self.0.iter().flat_map(points) {
            (a, b) = ((a.0.min(x), a.1.min(y)), (b.0.max(x), b.1.max(y)));
        }
        if a.0 > b.0 { (0.0, 0.0, 0.0, 0.0) } else { (a.0, a.1, b.0 - a.0, b.1 - a.1) }
    }

    /// Itself, as large as `other` and in its place.
    fn onto(&self, other: &Self) -> Self {
        let ((x, y, w, h), (ox, oy, ow, oh)) = (self.room(), other.room());
        let (kx, ky) = (ow / w.max(1e-6), oh / h.max(1e-6));
        Self(self.0.iter().map(|s| each(s, |p| (ox + (p.0 - x) * kx, oy + (p.1 - y) * ky))).collect())
    }

    pub fn moved(&self, x: f64, y: f64) -> Self {
        Self(self.0.iter().map(|s| each(s, |p| (p.0 + x, p.1 + y))).collect())
    }

    /// Whether the two are made of the same steps, as the weights of a variable font are.
    fn like(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.0.iter().zip(&other.0).all(|(a, b)| std::mem::discriminant(a) == std::mem::discriminant(b))
    }

    /// `t` of the way to `to`, which is [`like`](Self::like) it.
    fn toward(&self, to: &Self, t: f64) -> Self {
        let mix = |(a, b): (&PathSegment, &PathSegment)| {
            let mut ends = points(b).into_iter();
            each(a, |p| ends.next().map_or(p, |q| (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t)))
        };
        Self(self.0.iter().zip(&to.0).map(mix).collect())
    }

    pub fn fill(&self, s: &gtk::Snapshot, color: &gdk::RGBA) {
        if self.0.is_empty() || color.alpha() <= 0.0 {
            return;
        }
        let b = gsk::PathBuilder::new();
        let f = |v: f64| v as f32;
        for seg in &self.0 {
            match *seg {
                PathSegment::MoveTo((x, y)) => b.move_to(f(x), f(y)),
                PathSegment::LineTo((x, y)) => b.line_to(f(x), f(y)),
                PathSegment::CurveTo(p, q, r) => b.cubic_to(f(p.0), f(p.1), f(q.0), f(q.1), f(r.0), f(r.1)),
                PathSegment::ClosePath => b.close(),
            }
        }
        s.append_fill(&b.to_path(), gsk::FillRule::Winding, color);
    }
}

/// One text on its way to another.
pub struct Morph {
    from: Outline,
    to: Outline,
    /// Where the two aren't drawn alike, each as it is in the other's place: one fades into the
    /// other on the way.
    apart: Option<(Outline, Outline)>,
}

impl Morph {
    pub fn new(from: Outline, to: Outline) -> Self {
        let apart = (!from.like(&to)).then(|| (from.onto(&to), to.onto(&from)));
        Self { from, to, apart }
    }

    /// What's drawn `t` of the way, and how much of each is seen.
    pub fn at(&self, t: f64) -> Vec<(Outline, f64)> {
        match &self.apart {
            None => vec![(self.from.toward(&self.to, t), 1.0)],
            Some((end, start)) => vec![(self.from.toward(end, t), 1.0 - t), (start.toward(&self.to, t), t)],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, side: f64) -> Outline {
        Outline(vec![PathSegment::MoveTo((x, 0.0)), PathSegment::LineTo((x + side, 0.0)), PathSegment::LineTo((x + side, side)), PathSegment::ClosePath])
    }

    #[test]
    fn a_text_starts_as_the_one_and_ends_as_the_other() {
        let (a, b) = (square(0.0, 10.0), square(100.0, 4.0));
        let m = Morph::new(a.clone(), b.clone());
        assert_eq!((m.at(0.0), m.at(1.0)), (vec![(a, 1.0)], vec![(b, 1.0)]));
        assert_eq!(m.at(0.5), [(square(50.0, 7.0), 1.0)]);
    }

    #[test]
    fn texts_drawn_unlike_each_other_fade_over_on_the_same_way() {
        let a = square(0.0, 10.0);
        let mut b = square(100.0, 4.0);
        b.0.insert(1, PathSegment::LineTo((102.0, 0.0)));
        let m = Morph::new(a.clone(), b.clone());
        let (start, half, end) = (m.at(0.0), m.at(0.5), m.at(1.0));
        assert_eq!((&start[0], start[1].1), (&(a, 1.0), 0.0));
        assert_eq!(half[0].0.room(), half[1].0.room());
        assert_eq!((end[0].1, &end[1]), (0.0, &(b, 1.0)));
    }
}
