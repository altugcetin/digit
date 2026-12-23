//! How it all hangs in space: the words sway, turn, nod and ripple with the music, and the view
//! of them comes and goes. What moves is worked out here for each word and letter by itself, so
//! that all the GPU has to do is to move and size them: what's only moved stays the sharpest.

use super::beat::Beat;
use super::geom::Transform;

/// How far everything is from where it would be. All of it adds up, and 0 is at rest.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lean {
    /// To the right, down, and closer, in words' sizes.
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Turned to a side, tipped back and tilted, in degrees.
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    /// A wave that runs along the lines: how high it is where it starts, and a quarter further on.
    pub wave: (f32, f32),
    /// How far the sides of it bend away, in words' sizes.
    pub bend: f32,
    /// How much some of it moves to the side more than the rest, as what's closer does.
    pub deep: f32,
}

impl Lean {
    /// This, and `k` of `o`.
    pub fn and(self, o: Self, k: f32) -> Self {
        Self {
            x: self.x + o.x * k,
            y: self.y + o.y * k,
            z: self.z + o.z * k,
            yaw: self.yaw + o.yaw * k,
            pitch: self.pitch + o.pitch * k,
            roll: self.roll + o.roll * k,
            wave: (self.wave.0 + o.wave.0 * k, self.wave.1 + o.wave.1 * k),
            bend: self.bend + o.bend * k,
            deep: self.deep + o.deep * k,
        }
    }
}

/// A way to move with the music.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Way {
    /// From side to side.
    Slide,
    /// It looks to one side and the other.
    Turn,
    /// Like a head to the beat.
    Nod,
    /// Like a boat.
    Rock,
    /// Around, looking to all sides one after the other.
    Orbit,
    /// Like a flag in the wind.
    Wave,
    /// Its sides forth and back, like a sail.
    Bend,
    /// As if passed by, with some of it closer than the rest.
    Deep,
}

impl Lean {
    /// Where it is while `q` of it is still to come or already gone: laid down when the music rests,
    /// or, for another song, turned over like a page, to the left and in from the right.
    pub fn away(q: f32, page: bool, comes: bool) -> Self {
        let side = if comes { 1.0 } else { -1.0 };
        if page { Self { yaw: 42.0 * q * side, x: 1.6 * q * side, z: -1.2 * q, ..Self::default() } } else { Self { pitch: -46.0 * q, y: 0.5 * q, z: -1.6 * q, ..Self::default() } }
    }

    /// Thrown to a side, to -1 or 1, `secs` ago, when the song was moved forth or back.
    pub fn thrown(side: f32, secs: f32) -> Self {
        let k = (1.0 + 5.0 * secs) * (-5.0 * secs).exp() * side;
        Self { yaw: 16.0 * k, x: 0.5 * k, ..Self::default() }
    }

    /// Drawn back for a chorus that comes in `-secs`, and let go of when it does.
    pub fn chorus(secs: f32) -> Self {
        let k = if secs < 0.0 {
            let k = (1.0 + secs / 0.7).max(0.0);
            k * k * (3.0 - 2.0 * k)
        } else {
            (1.0 - secs / 1.3).max(0.0).powi(3)
        };
        Self { z: -2.6 * k, pitch: -9.0 * k, ..Self::default() }
    }
}

impl Way {
    pub fn lean(self, beat: Beat) -> Lean {
        let (s, g) = (beat.sway, beat.go);
        let still = Lean::default();
        match self {
            Self::Slide => Lean { x: 0.17 * s, ..still },
            Self::Turn => Lean { yaw: 13.0 * s, x: 0.05 * s, ..still },
            Self::Nod => Lean { pitch: 11.0 * s, y: 0.07 * s, z: 0.35 * s, ..still },
            Self::Rock => Lean { roll: 2.3 * s, x: 0.1 * s, y: -0.04 * s * s, ..still },
            Self::Orbit => Lean { yaw: 10.0 * s, pitch: 8.0 * g, x: 0.06 * s, y: 0.05 * g, ..still },
            Self::Wave => Lean { wave: (0.13 * s, 0.13 * g), ..still },
            Self::Bend => Lean { bend: 1.5 * s, y: 0.04 * s, ..still },
            Self::Deep => Lean { x: 0.08 * s, yaw: 4.0 * s, deep: 0.13 * s, ..still },
        }
    }
}

/// A lean, seen on a screen or a part of one.
#[derive(Clone, Copy, Debug)]
pub struct View {
    lean: Lean,
    mid: (f32, f32),
    /// The size of a word.
    base: f32,
    /// How far away the eye is, and half of how wide it all is.
    far: f32,
    half: f32,
    sin: [f32; 3],
    cos: [f32; 3],
}

/// What a word's edges may be off by, in pixels, rather than have it turned. Words that lean less
/// than that stay upright, and those that lean more come to it from there without a step.
const OFF: f32 = 1.5;

impl View {
    /// `lean` on a space `w` by `h`. Nothing when it's at rest.
    pub fn new(lean: Lean, (w, h): (f32, f32), base: f32) -> Option<Self> {
        let turned = [lean.yaw, lean.pitch, lean.roll].map(|a| a.to_radians().sin_cos());
        (lean != Lean::default()).then(|| Self { lean, mid: (w / 2.0, h / 2.0), base, far: w.max(h * 1.6) * 1.25, half: w / 2.0, sin: turned.map(|t| t.0), cos: turned.map(|t| t.1) })
    }

    /// Where what would be at `x`, `y` is seen.
    pub fn at(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let l = &self.lean;
        let (u, v) = (x - self.mid.0, y - self.mid.1);
        let (along, out) = (u / self.half, u / self.base);
        let (sin, cos) = (along * 4.4 + v / self.base * 0.5).sin_cos();
        let near = (out * 0.45 + v / self.base * 0.5).sin();
        let (x, y, z) = (u + l.deep * near * self.base, v + (l.wave.0 * cos + l.wave.1 * sin) * self.base, -l.bend * along * along * self.base);
        let ([sy, sp, sr], [cy, cp, cr]) = (self.sin, self.cos);
        let (x, y) = (x * cr - y * sr, x * sr + y * cr);
        let (y, z) = (y * cp - z * sp, y * sp + z * cp);
        let (x, z) = (x * cy + z * sy, z * cy - x * sy);
        let k = self.far / (self.far - z - l.z * self.base).max(self.far * 0.2);
        (self.mid.0 + (x + l.x * self.base) * k, self.mid.1 + (y + l.y * self.base) * k)
    }

    /// `ts` for something that's `half` as wide and high as given around `mid`, in its own space.
    pub fn over(&self, ts: Transform, mid: (f32, f32), half: (f32, f32)) -> Transform {
        const STEP: f32 = 1.0;
        let at = (ts.sx * mid.0 + ts.kx * mid.1 + ts.tx, ts.ky * mid.0 + ts.sy * mid.1 + ts.ty);
        let to = self.at(at);
        let (l, r) = (self.at((at.0 - STEP, at.1)), self.at((at.0 + STEP, at.1)));
        let (t, b) = (self.at((at.0, at.1 - STEP)), self.at((at.0, at.1 + STEP)));
        let by = |a: f32, b: f32| (b - a) / (2.0 * STEP);
        let (sx, mut ky, mut kx, sy) = (by(l.0, r.0), by(l.1, r.1), by(t.0, b.0), by(t.1, b.1));
        // What's turned by itself is no less sharp for a little more of it.
        if ts.kx == 0.0 && ts.ky == 0.0 {
            let less = |k: f32, far: f32| k.signum() * (k.abs() - OFF / far.max(1e-3)).max(0.0);
            (ky, kx) = (less(ky, half.0 * ts.sx.abs()), less(kx, half.1 * ts.sy.abs()));
        }
        ts.post_translate(-at.0, -at.1).post_concat(Transform::from_row(sx, ky, kx, sy, to.0, to.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Way; 8] = [Way::Slide, Way::Turn, Way::Nod, Way::Rock, Way::Orbit, Way::Wave, Way::Bend, Way::Deep];

    #[test]
    fn at_rest_everything_is_where_it_was() {
        assert!(View::new(Lean::default(), (1920.0, 1080.0), 90.0).is_none());
        for way in ALL {
            assert_eq!(way.lean(Beat::default()), Lean::default(), "{way:?}");
        }
        let view = View::new(Lean { x: 1e-7, ..Default::default() }, (1920.0, 1080.0), 90.0).unwrap();
        let (x, y) = view.at((300.0, 900.0));
        assert!((x - 300.0).abs() < 0.01 && (y - 900.0).abs() < 0.01);
    }

    #[test]
    fn every_way_moves_the_words_a_little_and_smoothly() {
        for (w, h, base) in [(1920.0f32, 1080.0f32, 91.8f32), (400.0, 210.0, 31.5)] {
            for way in ALL {
                let (mut most, mut last) = (0.0f32, None::<Vec<(f32, f32)>>);
                for i in 0..=628 {
                    let (go, sway) = (i as f32 / 100.0).sin_cos();
                    let view = View::new(way.lean(Beat { on: true, sway, go, heft: 0.0, ..Beat::default() }), (w, h), base);
                    let spots: Vec<(f32, f32)> = (0..9).map(|k| (w * (0.12 + 0.38 * (k % 3) as f32), h * (0.3 + 0.2 * (k / 3) as f32))).collect();
                    let now: Vec<(f32, f32)> = spots.iter().map(|p| view.map_or(*p, |v| v.at(*p))).collect();
                    most = spots.iter().zip(&now).map(|(a, b)| (a.0 - b.0).hypot(a.1 - b.1)).fold(most, f32::max);
                    if let Some(last) = &last {
                        assert!(last.iter().zip(&now).all(|(a, b)| (a.0 - b.0).hypot(a.1 - b.1) < base * 0.02), "{way:?}");
                    }
                    last = Some(now);
                }
                assert!(most > base * 0.08 && most < base * 0.75, "{way:?} {}", most / base);
            }
        }
    }

    #[test]
    fn a_small_word_stays_upright_and_a_wide_one_tilts() {
        let view = View::new(Lean { roll: 2.0, ..Default::default() }, (1920.0, 1080.0), 90.0).unwrap();
        let ts = Transform::from_translate(500.0, 400.0).pre_scale(90.0, 90.0);
        let small = view.over(ts, (0.0, 0.0), (0.3, 0.35));
        assert_eq!((small.kx, small.ky), (0.0, 0.0));
        let wide = view.over(ts, (0.0, 0.0), (3.0, 0.35));
        assert!(wide.ky > 0.0 && wide.ky < ts.sx * 2f32.to_radians().sin());
        assert_eq!((small.tx, small.ty), view.at((500.0, 400.0)));
    }
}
