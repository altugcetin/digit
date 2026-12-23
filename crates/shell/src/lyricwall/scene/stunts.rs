//! What some words do, in every song (`fx`) or where a script has it (`script`): the crown that
//! drops on "king", the mirror ball over "party", the smoke-quick start of "NASCAR". Like what
//! words act out letter by letter (`acts`) they work in every style, from the moment the word is sung: the word
//! as a whole is posed, its letters go their own way, and there's something behind and over it.
//!
//! All of it is in ems around the middle of the word, turned with it. What's drawn is made of a
//! few shapes that are kept, and only moved and sized from frame to frame.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use crate::lyricwall::color::Rgba;
use crate::lyricwall::fx::{Effect, Fx};
use crate::lyricwall::geom::{Path, PathBuilder, Transform};
use crate::lyricwall::icons::{self, Icon};
use crate::lyricwall::text::W_BLACK;

use super::acts::Act;
use super::sparks::Spark;
use super::{Builder, Ctx, Gradient, Item, WordSpec, clamp01f, ease_in_out, ease_out_back, ease_out_bounce, ease_out_cubic, ease_out_expo, lerp, rand01, spring, stroke_fill, wobble};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stunt {
    /// Gold, with rays turning behind it and a halo.
    Divine,
    /// A crown drops on it.
    King,
    /// White, with a halo.
    Angel,
    /// In flames, with horns.
    Demon,
    /// In flames, with embers rising.
    Blaze,
    /// Nods along.
    Nod,
    /// Struck from the side.
    Slap,
    /// Green on a screen, in jerks, with a cursor.
    Robot,
    /// The letters hop one after the other.
    Hop,
    /// They open and close like mouths.
    Chatter,
    /// They turn somersaults.
    Somersault,
    /// Blown apart, and back.
    Blast,
    /// A golden frame is drawn around it.
    Frame,
    /// Comes down from the sky on fire.
    Meteor,
    /// Takes off, the other way.
    Launch,
    /// Pulls in at full speed.
    Race,
    /// So does this, to a chequered flag.
    Flag,
    /// Faster than its own sound.
    Sonic,
    /// Struck by lightning.
    Bolt,
    /// Green crystals grow around it.
    Crystal,
    /// Bows down.
    Kneel,
    /// Comes out of a whirl.
    Portal,
    /// Doesn't keep its shape.
    Melt,
    /// Floats over its shadow.
    Levitate,
    /// Two doors open on it.
    Doors,
    /// A red curtain falls on it, and rises.
    Curtain,
    /// Blacked out for a while.
    Censor,
    /// Gets up from the grave.
    Zombie,
    /// Stretches and snaps back.
    Rubber,
    /// Flies from wall to wall.
    Ricochet,
    /// Sways, and is seen twice.
    Drunk,
    /// Lies down, with a few Zs.
    Sleep,
    /// Pumps like a speaker.
    Bass,
    /// Pulled to both sides.
    Tug,
    /// Underlined by hand.
    Scribble,
    /// A long braid hangs from it.
    Braid,
    /// Larger than the others.
    Grow,
    /// Half of it is under the ground.
    Buried,
    /// In the spotlight, under a star.
    Fame,
    /// Between two red bars.
    Bars,
    /// Fires a beam.
    Laser,
    /// Plays a keyboard, letter by letter.
    Piano,
    /// The letters are clicked in from below.
    Reload,
    /// Stuck: green, and dripping.
    Glue,
    /// Hops under a mirror ball, among lights and confetti.
    Party,
    /// Notes fly up from it.
    Music,
    /// It bubbles.
    Cheers,
    Kisses,
    /// Petals come down.
    Petals,
    Snow,
    /// Stars come out around it.
    Starry,
    Smoke,
    /// It rains money.
    Cash,
    /// The sun is behind it.
    Sunny,
    /// Pulls up under a light bar that flashes red and blue.
    Police,
}

/// The shapes it's all made of, one em large or high.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Shape {
    Dot,
    Square,
    /// From the origin to the right, wider on the way.
    Ray,
    /// The same, but pointed on both ends.
    Streak,
    Halo,
    Ring,
    /// Between the two.
    Band,
    Crown,
    Horn,
    Star,
    /// Down from the origin.
    Bolt(u8),
    Checks,
    Shard,
    Swirl,
    Folds,
    Cone,
    Leaf,
    /// One of the loops of a scribble.
    Loop,
    Drop,
    /// The mirrors on a ball.
    Mirrors,
    Flake,
    Heart,
    Note,
    /// A thin part of a circle.
    Arc,
    /// Half a circle, on its flat side.
    Dome,
}

fn made(shape: Shape) -> Option<Path> {
    let polygon = |points: &[(f32, f32)]| {
        let mut pb = PathBuilder::new();
        points.iter().enumerate().for_each(|(i, (x, y))| if i == 0 { pb.move_to(*x, *y) } else { pb.line_to(*x, *y) });
        pb.close();
        pb.finish()
    };
    match shape {
        Shape::Dot => PathBuilder::from_circle(0.0, 0.0, 1.0),
        Shape::Square => polygon(&[(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)]),
        Shape::Ray => polygon(&[(0.0, 0.0), (1.0, -0.1), (1.0, 0.1)]),
        Shape::Streak => polygon(&[(0.0, 0.0), (0.7, -0.5), (1.0, 0.0), (0.7, 0.5)]),
        Shape::Halo => PathBuilder::from_circle(0.0, 0.0, 1.0).and_then(|p| stroke_fill(p, 0.2)),
        Shape::Ring => PathBuilder::from_circle(0.0, 0.0, 1.0).and_then(|p| stroke_fill(p, 0.05)),
        Shape::Band => PathBuilder::from_circle(0.0, 0.0, 1.0).and_then(|p| stroke_fill(p, 0.1)),
        Shape::Crown => {
            let mut pb = PathBuilder::new();
            let points = [(-0.5, 0.0), (-0.56, -0.5), (-0.27, -0.24), (0.0, -0.62), (0.27, -0.24), (0.56, -0.5), (0.5, 0.0)];
            points.iter().enumerate().for_each(|(i, (x, y))| if i == 0 { pb.move_to(*x, *y) } else { pb.line_to(*x, *y) });
            pb.close();
            [(-0.56, -0.54), (0.0, -0.66), (0.56, -0.54)].iter().for_each(|(x, y)| pb.push_circle(*x, *y, 0.07));
            pb.finish()
        }
        Shape::Horn => {
            let mut pb = PathBuilder::new();
            pb.move_to(-0.17, 0.0);
            pb.cubic_to(-0.2, -0.45, 0.02, -0.75, 0.42, -0.95);
            pb.cubic_to(0.22, -0.6, 0.18, -0.35, 0.2, 0.0);
            pb.close();
            pb.finish()
        }
        Shape::Star => polygon(&(0..10).map(|i| { let (r, a) = (if i % 2 == 0 { 1.0f32 } else { 0.42 }, i as f32 * PI / 5.0 - PI / 2.0); (r * a.cos(), r * a.sin()) }).collect::<Vec<_>>()),
        Shape::Bolt(kind) => {
            // Down one side in a jagged line and up the other, to a point.
            let side = |i: usize| (rand01(kind as u64 + 31, i as u64) - 0.5) * 0.26 * if i == 0 || i == 7 { 0.0 } else { 1.0 };
            let down = (0..=7).map(|i| (side(i) - 0.012, i as f32 / 7.0));
            let up = (0..7).rev().map(|i| (side(i) + 0.012 + 0.022 * (1.0 - i as f32 / 7.0), i as f32 / 7.0));
            polygon(&down.chain(up).collect::<Vec<_>>())
        }
        Shape::Checks => {
            let mut pb = PathBuilder::new();
            for i in 0..24 {
                let (x, y) = (i as f32 / 24.0 - 0.5, if i % 2 == 0 { -1.0 } else { 0.0 } / 24.0);
                let d = 1.0 / 24.0;
                pb.move_to(x, y);
                pb.line_to(x + d, y);
                pb.line_to(x + d, y + d);
                pb.line_to(x, y + d);
                pb.close();
            }
            pb.finish()
        }
        Shape::Shard => polygon(&[(-0.16, 0.0), (-0.2, -0.62), (0.02, -1.0), (0.2, -0.55), (0.14, 0.0)]),
        Shape::Swirl => {
            let mut pb = PathBuilder::new();
            for arm in 0..3 {
                for i in 0..=26 {
                    let k = i as f32 / 26.0;
                    let (r, a) = (0.12 + 0.88 * k, arm as f32 * TAU / 3.0 + k * 3.6);
                    if i == 0 { pb.move_to(r * a.cos(), r * a.sin()) } else { pb.line_to(r * a.cos(), r * a.sin()) }
                }
            }
            pb.finish().and_then(|p| stroke_fill(p, 0.05))
        }
        Shape::Folds => {
            let mut pb = PathBuilder::new();
            for i in 0..5 {
                let x = i as f32 / 5.0 - 0.5;
                [(x, -0.5), (x + 0.07, -0.5), (x + 0.09, 0.5), (x + 0.02, 0.5)].iter().enumerate().for_each(|(k, (x, y))| if k == 0 { pb.move_to(*x, *y) } else { pb.line_to(*x, *y) });
                pb.close();
            }
            pb.finish()
        }
        Shape::Cone => polygon(&[(-0.08, 0.0), (0.08, 0.0), (0.5, 1.0), (-0.5, 1.0)]),
        Shape::Leaf => {
            let mut pb = PathBuilder::new();
            pb.move_to(0.0, -0.5);
            pb.cubic_to(0.36, -0.3, 0.3, 0.3, 0.0, 0.5);
            pb.cubic_to(-0.3, 0.3, -0.36, -0.3, 0.0, -0.5);
            pb.finish()
        }
        Shape::Loop => {
            let mut pb = PathBuilder::new();
            pb.move_to(-0.5, 0.0);
            pb.cubic_to(-0.2, -0.75, 0.2, -0.6, 0.02, 0.05);
            pb.cubic_to(-0.1, 0.5, 0.2, 0.55, 0.5, 0.0);
            pb.finish().and_then(|p| stroke_fill(p, 0.16))
        }
        Shape::Drop => super::acts::drop_path(),
        Shape::Mirrors => {
            let mut pb = PathBuilder::new();
            for i in -3..=3 {
                // Rows, and the columns between them, closer together toward the edge.
                let a = i as f32 / 4.0 * PI / 2.0;
                let (y, half) = (a.sin(), a.cos());
                pb.move_to(-half, y);
                pb.line_to(half, y);
                pb.move_to(0.0, -1.0);
                pb.cubic_to(1.33 * a.sin(), -0.75, 1.33 * a.sin(), 0.75, 0.0, 1.0);
            }
            pb.finish().and_then(|p| stroke_fill(p, 0.045))
        }
        Shape::Flake => {
            let mut pb = PathBuilder::new();
            for i in 0..6 {
                let way = |r: f32, off: f32| { let a = i as f32 * PI / 3.0 + off; (r * a.cos(), r * a.sin()) };
                pb.move_to(0.0, 0.0);
                pb.line_to(way(1.0, 0.0).0, way(1.0, 0.0).1);
                pb.move_to(way(0.9, 0.3).0, way(0.9, 0.3).1);
                pb.line_to(way(0.55, 0.0).0, way(0.55, 0.0).1);
                pb.line_to(way(0.9, -0.3).0, way(0.9, -0.3).1);
            }
            pb.finish().and_then(|p| stroke_fill(p, 0.13))
        }
        Shape::Dome => {
            let mut pb = PathBuilder::new();
            pb.move_to(-1.0, 0.0);
            pb.cubic_to(-1.0, -1.33, 1.0, -1.33, 1.0, 0.0);
            pb.close();
            pb.finish()
        }
        Shape::Heart => icons::path(Icon::Heart),
        Shape::Note => icons::path(Icon::Note),
        Shape::Arc => {
            let mut pb = PathBuilder::new();
            (0..=18).map(|i| (i as f32 * 3.0).to_radians()).enumerate().for_each(|(i, a)| if i == 0 { pb.move_to(a.cos(), a.sin()) } else { pb.line_to(a.cos(), a.sin()) });
            pb.finish().and_then(|p| stroke_fill(p, 0.012))
        }
    }
}

pub(super) fn shape(shape: Shape) -> Option<Arc<Path>> {
    thread_local! {
        static MADE: RefCell<HashMap<Shape, Option<Arc<Path>>>> = RefCell::default();
    }
    MADE.with_borrow_mut(|m| m.entry(shape).or_insert_with(|| made(shape).map(Arc::new)).clone())
}

const fn rgb(r: f32, g: f32, b: f32) -> Rgba {
    Rgba::new(r, g, b, 1.0)
}
const GOLD: Rgba = rgb(1.0, 0.79, 0.27);
const ORANGE: Rgba = rgb(1.0, 0.5, 0.08);
const RED: Rgba = rgb(0.86, 0.1, 0.12);
const GREEN: Rgba = rgb(0.3, 1.0, 0.45);
const SICK: Rgba = rgb(0.56, 0.75, 0.38);
const ICE: Rgba = rgb(0.5, 0.82, 1.0);
const PINK: Rgba = rgb(1.0, 0.36, 0.56);
const VIOLET: Rgba = rgb(0.62, 0.42, 1.0);
const SIREN: [Rgba; 2] = [rgb(1.0, 0.16, 0.2), rgb(0.24, 0.48, 1.0)];

/// How bright the red and the blue light are at `tau`: in turns, and slow enough to look at.
fn siren(tau: f32) -> [f32; 2] {
    let x = (tau * TAU * 1.25).sin();
    [x, -x].map(|x| clamp01f(0.5 + 1.1 * x))
}

impl Stunt {
    /// The color it has, and what else is done with that.
    pub fn look(self) -> Fx {
        let (color, effect) = match self {
            Stunt::Divine | Stunt::King | Stunt::Frame | Stunt::Fame | Stunt::Braid | Stunt::Cash => (None, Effect::Gold),
            Stunt::Demon | Stunt::Blaze | Stunt::Meteor => (None, Effect::Fire),
            Stunt::Angel => (None, Effect::Silver),
            Stunt::Robot | Stunt::Glue => (Some(GREEN), Effect::None),
            Stunt::Crystal | Stunt::Laser => (Some(GREEN), Effect::Neon),
            Stunt::Bolt => (Some(ICE), Effect::Neon),
            Stunt::Portal => (Some(VIOLET), Effect::Neon),
            Stunt::Zombie => (Some(SICK), Effect::None),
            Stunt::Snow => (None, Effect::Ice),
            Stunt::Kisses => (Some(PINK), Effect::None),
            Stunt::Sunny => (Some(rgb(1.0, 0.84, 0.36)), Effect::None),
            _ => (None, Effect::None),
        };
        Fx { color, effect }
    }

    /// Whether its letters go each their own way.
    pub fn parts(self) -> bool {
        matches!(self, Stunt::Robot | Stunt::Hop | Stunt::Party | Stunt::Police | Stunt::Music | Stunt::Chatter | Stunt::Somersault | Stunt::Blast | Stunt::Melt | Stunt::Zombie | Stunt::Tug | Stunt::Piano | Stunt::Reload | Stunt::Buried)
    }

    /// What it does to the word as a whole.
    pub fn pose(self, act: &Act, s: &mut WordSpec, ctx: &Ctx) {
        let (tau, z, wall) = (act.tau, s.size, ctx.wall as f32);
        let side = if act.key % 2 == 0 { 1.0 } else { -1.0 };
        // Fast at first, and at rest after `len`.
        let into = |len: f32| 1.0 - ease_out_expo(clamp01f(tau / len));
        let rest = |omega: f64, zeta: f64| 1.0 - spring(tau as f64, omega, zeta);
        // As large as it can stay without closing the space to the words next to it.
        let room = 1.0 + 0.2 / (0.6 * s.text.chars().count() as f32).max(1.0);
        match self {
            Stunt::Divine => {
                s.size *= lerp(1.0, room.min(1.16), ease_out_back(clamp01f(tau / 0.4)));
                s.cy -= z * (0.05 + 0.025 * (wall * 1.7).sin()) * clamp01f(tau / 0.4);
            }
            Stunt::King | Stunt::Fame => s.size *= lerp(1.0, room.min(1.1), ease_out_back(clamp01f(tau / 0.35))),
            Stunt::Nod => {
                let deep = (tau * TAU * 1.9).sin().max(0.0) * (-0.9 * tau).exp();
                s.sy *= 1.0 - 0.3 * deep;
                s.cy += z * 0.24 * deep;
                s.rot += 9.0 * deep * side;
            }
            Stunt::Slap => {
                let k = rest(17.0, 0.16);
                s.cx += side * z * 0.55 * k;
                s.rot += side * 17.0 * k;
                s.skew -= side * 0.3 * k;
            }
            Stunt::Demon => {
                s.cx += wobble(ctx.wall, 3.0) * z * 0.02;
                s.size *= lerp(1.0, room.min(1.1), ease_out_back(clamp01f(tau / 0.3)));
            }
            Stunt::Meteor => {
                const FALL: f32 = 0.26;
                let q = clamp01f(tau / FALL);
                (s.cx, s.cy) = (s.cx + (1.0 - q * q) * z * 4.2, s.cy - (1.0 - q * q) * z * 3.4);
                let after = (1.0 - (tau - FALL) / 0.45).clamp(0.0, 1.0) * if q >= 1.0 { 1.0 } else { 0.0 };
                s.cx += wobble(ctx.wall, 1.0) * z * 0.09 * after;
                s.cy += wobble(ctx.wall, 8.0) * z * 0.09 * after;
            }
            Stunt::Launch => {
                let q = ease_out_expo(clamp01f(tau / 0.7));
                s.cy += (1.0 - q) * z * 2.6;
                s.sy *= 1.0 + 0.5 * (1.0 - q);
            }
            Stunt::Race | Stunt::Flag | Stunt::Sonic => {
                let k = into(0.55);
                s.cx -= k * z * if self == Stunt::Sonic { 9.0 } else { 6.0 };
                s.skew += 0.14 + 0.5 * k - 0.32 * (rest(15.0, 0.3) - k).clamp(-1.0, 1.0) * clamp01f(tau * 8.0);
                s.cy += (wall * 60.0).sin() * z * 0.008;
            }
            Stunt::Police => {
                // It brakes, and leans into that.
                let k = into(0.6);
                s.cx -= k * z * 5.0;
                // The lights color it, not how far it's sung.
                s.sing = None;
                s.skew += 0.45 * k - 0.22 * (rest(13.0, 0.3) - k).clamp(-1.0, 1.0) * clamp01f(tau * 6.0);
            }
            Stunt::Bolt => {
                let hit = (1.0 - tau / 0.5).clamp(0.0, 1.0);
                s.cx += wobble(ctx.wall, 2.0) * z * 0.09 * hit;
                s.size *= 1.0 + 0.14 * hit;
            }
            Stunt::Kneel => {
                let q = ease_in_out(clamp01f((tau - 0.1) / 0.45));
                s.sy *= 1.0 - 0.34 * q;
                s.cy += z * 0.16 * q;
                s.skew += 0.3 * q;
            }
            Stunt::Portal => {
                let q = clamp01f(tau / 0.55);
                s.size *= lerp(0.08, 1.0, ease_out_back(q)).max(0.05);
                s.rot -= 260.0 * (1.0 - ease_out_cubic(q));
            }
            Stunt::Levitate => {
                s.cy -= z * (0.3 * ease_in_out(clamp01f(tau / 0.8)) + 0.07 * (tau * 2.4).sin());
                s.rot += 2.5 * (tau * 1.7).sin();
            }
            Stunt::Rubber => {
                let k = rest(15.0, 0.1);
                s.sx *= (1.0 + 0.75 * k).max(0.3);
                s.sy *= (1.0 - 0.45 * k).max(0.3);
            }
            Stunt::Ricochet => {
                // From wall to wall, a little less far each time.
                let saw = |x: f32| ((x + 0.25).rem_euclid(1.0) * 4.0 - 2.0).abs() - 1.0;
                let far = (-1.7 * tau).exp() * clamp01f((2.6 - tau) / 0.4);
                s.cx -= saw(tau * 1.9) * far * (ctx.w * 0.4).min(z * 5.0) * side;
                s.cy += saw(tau * 2.7) * far * (ctx.h * 0.32).min(z * 2.0);
                s.rot += saw(tau * 1.3) * far * 24.0;
            }
            Stunt::Drunk => {
                s.rot += 9.0 * (wall * 2.1).sin();
                s.cx += z * 0.16 * (wall * 1.3).sin();
                s.ghosts = Some((0.09 * (wall * 1.7).sin(), 0.05 * (wall * 2.3).cos(), 2));
            }
            Stunt::Sleep => {
                let q = ease_in_out(clamp01f(tau / 0.8));
                s.rot += 10.0 * q;
                s.sy *= 1.0 + 0.05 * (wall * 2.0).sin() * q;
            }
            Stunt::Cheers => {
                s.rot += 5.0 * (wall * 2.6).sin() * clamp01f(tau / 0.4);
                s.cy += z * 0.03 * (wall * 3.1).cos();
            }
            Stunt::Party => s.rot += 3.0 * (tau * TAU * 1.0).sin() * clamp01f(tau / 0.3),
            Stunt::Bass => s.size *= 1.0 + 0.16 * (1.0 - (tau / 0.42).fract()).powi(3) * clamp01f((2.2 - tau) / 0.6),
            Stunt::Tug => s.cx += z * 0.12 * (tau * 11.0).sin() * clamp01f((1.6 - tau) / 0.5),
            Stunt::Grow => s.size *= lerp(lerp(1.0, 1.42, ease_out_back(clamp01f(tau / 0.5))), room, ease_in_out(clamp01f((tau - 0.7) / 0.5))),
            Stunt::Laser => s.cx -= z * 0.16 * (1.0 - (tau / 0.22).fract()).powi(3) * if tau < 0.66 { 1.0 } else { 0.0 },
            _ => {}
        }
    }

    /// Where the letter `i` of `n` goes, in ems, how it's turned and sized, and how much of it is
    /// seen. `cx`: its middle, from the word's.
    fn letter(self, act: &Act, i: usize, n: usize, cx: f32, wall: f32) -> (f32, f32, f32, f32, f32, f32) {
        let (tau, k) = (act.tau, i as f32);
        let r = |salt: u64| rand01(act.key ^ salt, i as u64);
        let still = (0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
        // What goes on for a while, and then calms down.
        let calm = |len: f32| clamp01f((len - tau) / 0.7);
        match self {
            Stunt::Robot => {
                // Eight moves a second, with nothing between them.
                let tick = (wall * 8.0).floor() as u64;
                let q = (clamp01f((tau - k * 0.03) / 0.3) * 4.0).floor() / 4.0;
                let jerk = |salt: u64| ((rand01(tick ^ salt, i as u64) * 3.0).floor() - 1.0) * if rand01(tick, i as u64 + 9) < 0.35 { 1.0 } else { 0.0 };
                (0.0, jerk(1) * 0.07 + (1.0 - q) * 0.5, jerk(2) * 7.0, 1.0, 1.0, q)
            }
            Stunt::Hop | Stunt::Party => {
                let up = (PI * (tau * 3.0 - k * 0.2)).sin().abs() * clamp01f((tau - k * 0.05) * 9.0) * calm(2.4);
                (0.0, -0.36 * up, 9.0 * up * if i % 2 == 0 { 1.0 } else { -1.0 }, 1.0 - 0.08 * up, 1.0 + 0.12 * up, 1.0)
            }
            Stunt::Music => (0.0, -0.13 * (tau * 6.5 - k * 0.7).sin() * clamp01f(tau / 0.25), 5.0 * (tau * 6.5 - k * 0.7).cos() * clamp01f(tau / 0.25), 1.0, 1.0, 1.0),
            Stunt::Chatter => {
                let open = (tau * 27.0 + k * 1.3).sin() * calm(1.5);
                (0.0, 0.05 * open, 0.0, 1.0 - 0.12 * open, 1.0 + 0.4 * open, 1.0)
            }
            Stunt::Somersault => {
                let q = clamp01f((tau - k * 0.045) / 0.6);
                (0.0, -(PI * q).sin(), 360.0 * ease_in_out(q), 1.0, 1.0, 1.0)
            }
            Stunt::Blast => {
                let out = ease_out_expo(clamp01f(tau / 0.16)) * (1.0 - ease_in_out(clamp01f((tau - 0.22) / 0.5)));
                let (a, far) = ((r(1) - 0.5) * 2.4 + if cx < 0.0 { PI } else { 0.0 }, 0.5 + 0.9 * r(2));
                (a.cos() * far * out, a.sin() * far * out, (r(3) - 0.5) * 300.0 * out, 1.0 + 0.3 * out, 1.0 + 0.3 * out, 1.0)
            }
            Stunt::Melt => {
                let w = (wall * 5.0 + k * 1.1).sin() * clamp01f(tau / 0.3);
                (0.0, 0.05 * (wall * 3.0 + k).cos(), 8.0 * (wall * 3.7 + k * 2.0).sin() * clamp01f(tau / 0.3), 1.0 + 0.28 * w, 1.0 - 0.28 * w, 1.0)
            }
            Stunt::Zombie => {
                let q = ease_out_cubic(clamp01f((tau - 0.28 * r(4)) / 0.8));
                (0.0, 0.8 * (1.0 - q) + 0.06 * r(5), (r(6) - 0.5) * 26.0 + 6.0 * (wall * 1.9 + k * 1.7).sin(), 1.0, lerp(0.4, 1.0, q), q)
            }
            Stunt::Tug => (cx * 0.22 * (tau * 13.0).sin().abs() * calm(1.7), 0.0, 5.0 * (tau * 17.0 + k).sin() * calm(1.7), 1.0, 1.0, 1.0),
            Stunt::Piano => {
                let down = (1.0 - ((tau - 0.09 * k) / 0.16 - 0.5).abs() * 2.0).clamp(0.0, 1.0);
                let again = (1.0 - ((tau - 0.09 * (n as f32 + 1.0 + k * 2.0 % n.max(1) as f32)) / 0.16 - 0.5).abs() * 2.0).clamp(0.0, 1.0);
                (0.0, 0.14 * (down + again), 0.0, 1.0, 1.0, 1.0)
            }
            Stunt::Reload => {
                let q = clamp01f((tau - 0.06 * k) / 0.14);
                (0.0, 1.1 * (1.0 - ease_out_back(q)), 0.0, 1.0, 1.0, q)
            }
            Stunt::Buried => (0.0, 0.26 * ease_in_out(clamp01f((tau - 0.1) / 0.5)), 0.0, 1.0, 1.0, 1.0),
            _ => still,
        }
    }
}

impl Builder<'_, '_> {
    /// Draws `item`, the letter `i` of the `n` of the word, whose middle is `cx` from the word's.
    pub(super) fn stunt_letter(&mut self, st: Stunt, act: &Act, mut item: Item, i: usize, n: usize, cx: f32) {
        let Item::Shape { ts, path, .. } = &mut item else { return self.push(item) };
        let (dx, dy, rot, sx, sy, seen) = st.letter(act, i, n, cx, self.ctx.wall as f32);
        *ts = ts.pre_translate(dx, dy).pre_rotate(rot).pre_scale(sx, sy);
        if st == Stunt::Buried {
            // The ground stays where it is while the letter sinks: 0.2 under the word's middle.
            *path = Arc::new(path.cut(&[(-2.0, -3.0), (2.0, -3.0), (2.0, 0.2 - dy), (-2.0, 0.2 - dy)]));
        }
        if let (Stunt::Party, Item::Shape { color, gradient: None, .. }) = (st, &mut item) {
            // The lights go over it.
            let on = (act.tau * 3.2) as usize + i;
            *color = self.ctx.theme.tints[on % 4].lerp(self.ctx.theme.active, 0.25).with_alpha(color.a);
        }
        if let (Stunt::Police, Item::Shape { color, gradient: None, .. }) = (st, &mut item) {
            // Its left in the red light and its right in the blue one, and then the other way.
            let on = siren(act.tau);
            let side = clamp01f(0.5 + 1.4 * cx / (n as f32 * 0.55).max(0.6));
            let (red, blue) = (lerp(on[0], on[1], side), lerp(on[1], on[0], side));
            let lit = SIREN[0].lerp(SIREN[1], blue / (red + blue).max(0.01));
            *color = lit.lerp(rgb(1.0, 1.0, 1.0), if self.ctx.theme.dark { 0.24 } else { 0.0 }).with_alpha(color.a);
        }
        super::acts::fade(&mut item, seen);
        self.push(item);
    }

    /// A line of light across the middle, so long and high.
    pub(super) fn streak(&mut self, (long, high): (f32, f32), color: Rgba) {
        if let Some(path) = shape(Shape::Dot) {
            self.push(Item::Shape { path, ts: Transform::from_translate(self.ctx.anchor.0, self.ctx.anchor.1).pre_scale(long / 2.0, high / 2.0), color, shadow: None, gradient: None, glow: None, stroke: None });
        }
    }

    /// Draws `shape` as `to` has it, in ems around the middle of the word `s`.
    fn prop(&mut self, s: &WordSpec, kind: Shape, to: Transform, color: Rgba) {
        self.prop_with(s, kind, to, color, None);
    }

    fn prop_with(&mut self, s: &WordSpec, kind: Shape, to: Transform, color: Rgba, gradient: Option<Arc<Gradient>>) {
        if color.a <= 0.004 {
            return;
        }
        let Some(path) = shape(kind) else { return };
        let ts = Transform::from_translate(s.cx + self.drift.0, s.cy + self.drift.1).pre_rotate(s.rot).pre_scale(s.size, s.size).pre_concat(to);
        self.push(Item::Shape { path, ts, color, shadow: None, gradient, glow: None, stroke: None });
    }

    /// `n` of `kind` on their way up from the word, or down on it, for as long as it's there: how
    /// large they are, and the color of each.
    fn drifting(&mut self, s: &WordSpec, act: &Act, half: f32, (kind, n, size): (Shape, usize, f32), up: bool, color: impl Fn(usize) -> Rgba) {
        for i in 0..n {
            let r = |salt: u64| rand01(act.key ^ (salt * 131), i as u64);
            let q = act.tau * (0.42 + 0.26 * r(1)) - 0.9 * i as f32 / n as f32;
            if q <= 0.0 {
                continue;
            }
            let q = q.fract();
            let x = (r(2) - 0.5) * 2.0 * (half + 0.7) + 0.16 * (q * 9.0 + i as f32).sin();
            let y = if up { 0.35 - 2.1 * q } else { -1.7 + 2.6 * q };
            let big = size * lerp(0.65, 1.3, r(3)) * clamp01f(q * 6.0);
            let turn = if up { 16.0 * (q * 7.0 + i as f32).sin() } else { 360.0 * (r(4) + q * (r(5) - 0.5) * 2.0) };
            let seen = s.color.a * (1.0 - q).min(q * 3.0).clamp(0.0, 0.4) / 0.4;
            self.prop(s, kind, Transform::from_translate(x, y).pre_rotate(turn).pre_scale(big, big), color(i).mul_alpha(seen));
        }
    }

    /// What's behind the word, `half` as wide, in ems.
    pub(super) fn stunt_behind(&mut self, st: Stunt, act: &Act, s: &WordSpec, half: f32) {
        let (tau, wall, a) = (act.tau, self.ctx.wall as f32, s.color.a);
        let r = |salt: u64, i: usize| rand01(act.key ^ salt, i as u64);
        let at = |x: f32, y: f32, sx: f32, sy: f32| Transform::from_translate(x, y).pre_scale(sx, sy);
        let theme = self.ctx.theme;
        match st {
            Stunt::Party => {
                // Beams from above that swing, each in a color of its own.
                let k = a * 0.3 * clamp01f(tau / 0.3);
                for i in 0..5 {
                    let c = theme.tints[i % 4];
                    let light = Arc::new(Gradient { stops: vec![(0.0, c.with_alpha(k)), (1.0, c.with_alpha(0.0))], p0: (0.0, 0.0), p1: (0.0, 1.0), repeat: false });
                    let to = at(0.0, -1.55, 1.0, 1.0).pre_rotate((i as f32 - 2.0) * 34.0 + 16.0 * (wall * (1.3 + 0.3 * i as f32) + i as f32).sin()).pre_scale(1.3, 3.6);
                    self.prop_with(s, Shape::Cone, to, c.with_alpha(k), Some(light));
                }
                // What the mirrors throw about.
                for i in 0..18 {
                    let turn = i as f32 * 2.4 + wall * 0.9;
                    let far = 0.5 + 1.1 * r(7, i);
                    self.prop(s, Shape::Dot, at(turn.cos() * (half + 0.6) * far, turn.sin() * 0.9 * far, 0.045, 0.045), theme.tints[i % 4].with_alpha(a * 0.75 * clamp01f(tau / 0.4) * (0.5 + 0.5 * (wall * 6.0 + i as f32 * 1.9).sin())));
                }
                self.spark(Spark::Confetti, act.key, tau, (s.cx, s.cy), s.size * 0.8, a);
            }
            Stunt::Police => {
                let q = clamp01f((tau - 0.12) / 0.35);
                for (i, (c, on)) in SIREN.into_iter().zip(siren(tau)).enumerate() {
                    let side = if i == 0 { -1.0 } else { 1.0 };
                    // The light on what's around it.
                    for ring in 0..8 {
                        let far = 1.9 - 0.21 * ring as f32;
                        self.prop(s, Shape::Dot, at(side * (0.35 + half * 0.55), -0.55, far * 1.5, far), c.with_alpha(a * q * 0.036 * on));
                    }
                    // Two beams each, that go round.
                    for k in 0..2 {
                        let turn = (tau * 2.6 + i as f32 * PI + k as f32 * PI * 0.5).sin();
                        let light = c.with_alpha(a * q * 0.42 * (0.3 + 0.7 * on));
                        let fall = Arc::new(Gradient { stops: vec![(0.0, light), (1.0, c.with_alpha(0.0))], p0: (0.0, 0.0), p1: (0.0, 1.0), repeat: false });
                        self.prop_with(s, Shape::Cone, at(side * 0.3, -0.95, 1.0, 1.0).pre_rotate(-side * 90.0 + 62.0 * turn).pre_scale(1.0, 3.6 + half * 0.5), light, Some(fall));
                    }
                }
            }
            Stunt::Sunny => {
                let q = ease_out_cubic(clamp01f(tau / 0.6));
                let k = a * 0.34 * q;
                let c = rgb(1.0, 0.76, 0.2);
                let light = Arc::new(Gradient { stops: vec![(0.0, c.with_alpha(k)), (1.0, c.with_alpha(0.0))], p0: (0.0, 0.0), p1: (1.0, 0.0), repeat: false });
                self.prop(s, Shape::Dot, at(0.0, 0.0, 0.95 * q, 0.95 * q), c.with_alpha(k));
                for i in 0..12 {
                    let long = (half + if i % 2 == 0 { 1.4 } else { 0.9 }) * q;
                    self.prop_with(s, Shape::Ray, at(0.0, 0.0, 1.0, 1.0).pre_rotate(30.0 * i as f32 + wall * 14.0).pre_scale(long, long * 1.3), c.with_alpha(k), Some(light.clone()));
                }
            }
            Stunt::Smoke => {
                for i in 0..14 {
                    let q = tau * (0.3 + 0.16 * r(1, i)) - i as f32 / 14.0 * 0.6;
                    if q <= 0.0 {
                        continue;
                    }
                    let q = q.fract();
                    let size = lerp(0.16, 0.75, q) * (0.7 + 0.6 * r(2, i));
                    let to = at((r(3, i) - 0.5) * 2.0 * half + 0.35 * (q * 4.0 + i as f32).sin() * q, 0.2 - 1.7 * q, size, size);
                    // Softer toward the edge.
                    for (k, seen) in [(1.0, 0.045), (0.8, 0.05), (0.58, 0.05), (0.36, 0.045)] {
                        self.prop(s, Shape::Dot, to.pre_scale(k, k), theme.passive.with_alpha(a * seen * (PI * q).sin()));
                    }
                }
            }
            Stunt::Starry => {
                for i in 0..13 {
                    let q = ease_out_back(clamp01f((tau - 0.05 * i as f32) / 0.35)).max(0.0);
                    let turn = TAU * (i as f32 + 0.6 * r(1, i)) / 13.0;
                    let size = q * lerp(0.05, 0.17, r(2, i)) * (0.75 + 0.25 * (wall * 4.0 + i as f32 * 2.0).sin());
                    let to = at(turn.cos() * (half + 0.35 + 0.5 * r(3, i)), turn.sin() * (0.75 + 0.4 * r(4, i)), 1.0, 1.0).pre_rotate(wall * 20.0).pre_scale(size, size);
                    self.prop(s, Shape::Star, to, theme.tints[i % 4].lerp(rgb(1.0, 0.95, 0.75), 0.6).with_alpha(a * clamp01f(q)));
                }
            }
            Stunt::Divine => {
                let long = (half + 1.5) * ease_out_expo(clamp01f(tau / 0.7));
                let k = a * lerp(0.5, 0.2, clamp01f((tau - 0.3) / 1.2));
                let light = Arc::new(Gradient { stops: vec![(0.0, GOLD.with_alpha(k)), (0.35, GOLD.with_alpha(k * 0.8)), (1.0, GOLD.with_alpha(0.0))], p0: (0.0, 0.0), p1: (1.0, 0.0), repeat: false });
                for i in 0..14 {
                    let own = long * if i % 2 == 0 { 1.0 } else { 0.72 };
                    self.prop_with(s, Shape::Ray, Transform::identity().pre_rotate(i as f32 * 360.0 / 14.0 + wall * 14.0).pre_scale(own, own), GOLD.with_alpha(k), Some(light.clone()));
                }
            }
            Stunt::Fame | Stunt::Angel => {
                // A light from above.
                let top = -(s.cy / s.size + 0.2).max(1.5);
                let (k, high) = (a * 0.34 * clamp01f(tau / 0.2) * if tau < 0.12 { 0.4 } else { 1.0 }, 0.6 - top);
                let light = Arc::new(Gradient { stops: vec![(0.0, theme.passive.with_alpha(k)), (1.0, theme.passive.with_alpha(k * 0.12))], p0: (0.0, 0.0), p1: (0.0, 1.0), repeat: false });
                self.prop_with(s, Shape::Cone, at(0.0, top, half * 2.0 + 0.9, high), theme.passive.with_alpha(k), Some(light));
            }
            Stunt::Blaze | Stunt::Demon => {
                for i in 0..16 {
                    let q = (tau * (0.55 + 0.5 * r(1, i)) + r(2, i)).fract();
                    let x = (r(3, i) - 0.5) * 2.0 * half + 0.16 * (tau * 5.0 + i as f32).sin();
                    let big = (0.03 + 0.045 * r(4, i)) * (1.0 - q);
                    self.prop(s, Shape::Dot, at(x, 0.3 - 1.7 * q, big, big), ORANGE.lerp(GOLD, r(5, i)).with_alpha(a * (1.0 - q) * clamp01f(tau * 6.0)));
                }
            }
            Stunt::Blast => {
                let q = clamp01f(tau / 0.55);
                let e = ease_out_expo(q);
                self.prop(s, Shape::Ring, at(0.0, 0.0, (half + 1.3) * e, (half * 0.7 + 1.1) * e), ORANGE.with_alpha(a * (1.0 - q)));
                self.prop(s, Shape::Dot, at(0.0, 0.0, (half + 0.3) * e, 0.8 * e), GOLD.with_alpha(a * 0.5 * (1.0 - q).powi(3)));
                for i in 0..18 {
                    let (turn, far) = (i as f32 * 20.0 + 14.0 * r(6, i), (half * 0.5 + 0.5 + 1.5 * r(7, i)) * e);
                    let to = Transform::identity().pre_rotate(turn).pre_translate(far, 0.0).pre_scale(0.5 * (1.0 - q), 0.07);
                    self.prop(s, Shape::Streak, to, ORANGE.lerp(GOLD, r(8, i)).with_alpha(a * (1.0 - q)));
                }
            }
            Stunt::Meteor => {
                // Its tail, up to where it came from.
                let k = a * clamp01f((0.75 - tau) / 0.45);
                for i in 0..7 {
                    let (off, long) = ((i as f32 - 3.0) * 0.15, 2.4 + 2.2 * r(9, i));
                    let to = at(off * 0.8 + 0.2, off, 1.0, 1.0).pre_rotate(-39.0 + 3.0 * wobble(self.ctx.wall, i as f32)).pre_scale(long, 0.2);
                    self.prop(s, Shape::Ray, to, ORANGE.lerp(if i % 2 == 0 { GOLD } else { RED }, 0.5).with_alpha(k * 0.42));
                }
                if tau > 0.26 && a > 0.0 {
                    self.dust(s.cx, s.cy + s.size * 0.42, half * 2.0 * s.size, s.size * 1.5, tau - 0.26, a);
                }
            }
            Stunt::Launch => {
                let q = clamp01f(tau / 0.9);
                for i in 0..9 {
                    let x = (r(10, i) - 0.5) * 1.7 * half;
                    let to = at(x, 0.42, 1.0, 1.0).pre_rotate(90.0).pre_scale((1.2 + 1.8 * r(11, i)) * (1.0 - q), 0.16);
                    self.prop(s, Shape::Streak, to, ORANGE.lerp(GOLD, r(12, i)).with_alpha(a * 0.8 * (1.0 - q)));
                }
            }
            Stunt::Race | Stunt::Flag | Stunt::Sonic => {
                let k = a * lerp(0.75, 0.0, clamp01f((tau - 0.7) / 1.3));
                for i in 0..11 {
                    let q = (wall * (2.0 + 1.6 * r(13, i)) + r(14, i)).fract();
                    let y = (i as f32 / 10.0 - 0.5) * 1.15;
                    let to = at(half + 0.6 - q * (2.0 * half + 3.2), y, 1.1 + r(15, i), 0.045);
                    self.prop(s, Shape::Streak, to, theme.passive.with_alpha(k * (PI * q).sin()));
                }
                if st == Stunt::Sonic {
                    for i in 0..4 {
                        let q = clamp01f((tau - 0.12 * i as f32) / 0.7);
                        let e = ease_out_cubic(q);
                        self.prop(s, Shape::Ring, at(half * (1.0 - 0.6 * i as f32 * e), 0.0, 0.24 + 0.5 * e, 0.3 + 1.5 * e), ICE.with_alpha(a * 0.8 * (1.0 - q)));
                    }
                }
            }
            Stunt::Crystal => {
                for i in 0..9 {
                    let x = (i as f32 / 8.0 - 0.5) * (2.0 * half + 0.5);
                    let q = ease_out_back(clamp01f((tau - 0.05 * r(16, i) * 5.0) / 0.35)).max(0.0);
                    let high = (0.75 + 0.7 * r(17, i)) * q;
                    let to = at(x, 0.62, 1.0, 1.0).pre_rotate(x / half.max(0.3) * 24.0 + 12.0 * (r(18, i) - 0.5)).pre_scale(0.62 * q, high);
                    self.prop(s, Shape::Shard, to, GREEN.lerp(ICE, 0.35 * r(19, i)).with_alpha(a * (0.24 + 0.14 * (wall * 3.0 + i as f32).sin())));
                }
            }
            Stunt::Portal => {
                let q = ease_out_cubic(clamp01f(tau / 0.4)) * lerp(1.0, 0.0, clamp01f((tau - 1.4) / 0.8));
                for (i, c) in [VIOLET, ICE, VIOLET].into_iter().enumerate() {
                    let big = (1.0 - 0.24 * i as f32) * q;
                    let to = at(0.0, 0.0, half + 0.8, (half * 0.55 + 0.75).min(1.7)).pre_rotate(-wall * (150.0 + 60.0 * i as f32)).pre_scale(big, big);
                    self.prop(s, Shape::Swirl, to, c.with_alpha(a * 0.6 * q));
                }
            }
            Stunt::Levitate => {
                let up = 0.3 * ease_in_out(clamp01f(tau / 0.8)) + 0.07 * (tau * 2.4).sin();
                self.prop(s, Shape::Dot, at(0.0, 0.58 + up, half * (0.95 - up * 0.7), 0.07), theme.passive.with_alpha(a * 0.3 * clamp01f(tau / 0.5)));
                for i in 0..6 {
                    let q = (tau * 0.5 + r(20, i)).fract();
                    self.prop(s, Shape::Dot, at((r(21, i) - 0.5) * 1.8 * half, 0.55 + up - q, 0.025, 0.025), theme.passive.with_alpha(a * 0.6 * (PI * q).sin()));
                }
            }
            Stunt::Bass => {
                for i in 0..4 {
                    let q = (tau - 0.42 * i as f32) / 0.9;
                    if (0.0..1.0).contains(&q) {
                        let e = ease_out_cubic(q);
                        self.prop(s, Shape::Ring, at(0.0, 0.0, half * 0.6 + (half * 0.5 + 0.9) * e, 0.4 + 0.9 * e), theme.active.with_alpha(a * 0.75 * (1.0 - q)));
                    }
                }
            }
            Stunt::Glue => {
                for i in 0..5 {
                    let long = ease_out_cubic(clamp01f(tau / (0.7 + r(22, i)))) * (0.4 + 0.6 * r(23, i));
                    let x = (i as f32 / 4.0 - 0.5) * 1.7 * half;
                    self.prop(s, Shape::Square, at(x, 0.3 + long / 2.0, 0.045, long), GREEN.with_alpha(a * 0.8));
                    self.prop(s, Shape::Drop, at(x, 0.3 + long, 0.17, 0.2), GREEN.with_alpha(a * 0.8 * clamp01f(long * 4.0)));
                }
            }
            Stunt::Piano => {
                // White keys under the word, each of them down with its letter.
                const KEYS: usize = 12;
                let q = clamp01f(tau / 0.25) * clamp01f((3.0 - tau) / 0.6);
                let one = (2.0 * half + 0.3) / KEYS as f32;
                for i in 0..KEYS {
                    let on = ((tau / 0.09) as usize * 5 + 2) % KEYS == i && tau < 1.8;
                    let x = (i as f32 + 0.5 - KEYS as f32 / 2.0) * one;
                    let color = if on { theme.active } else { rgb(0.96, 0.96, 0.94) };
                    self.prop(s, Shape::Square, at(x, 0.78 + if on { 0.03 } else { 0.0 }, one * 0.9, 0.5), color.with_alpha(a * 0.92 * q));
                }
                for i in (1..KEYS).filter(|i| ![3, 7, 10].contains(i)) {
                    let x = (i as f32 - KEYS as f32 / 2.0) * one;
                    self.prop(s, Shape::Square, at(x, 0.68, one * 0.52, 0.3), rgb(0.07, 0.07, 0.09).with_alpha(a * q));
                }
            }
            _ => {}
        }
    }

    /// What's over it.
    pub(super) fn stunt_over(&mut self, st: Stunt, act: &Act, s: &WordSpec, half: f32) {
        let (tau, wall, a) = (act.tau, self.ctx.wall as f32, s.color.a);
        let r = |salt: u64, i: usize| rand01(act.key ^ salt, i as u64);
        let at = |x: f32, y: f32, sx: f32, sy: f32| Transform::from_translate(x, y).pre_scale(sx, sy);
        let theme = self.ctx.theme;
        // How far something is that comes a little after the word.
        let pop = |from: f32, len: f32| clamp01f((tau - from) / len);
        match st {
            Stunt::Party => {
                // Down on its cord, and round it goes.
                let q = ease_out_back(clamp01f(tau / 0.55));
                let (y, big) = (lerp(-4.0, -1.18, q), 0.4);
                self.prop(s, Shape::Square, at(0.0, y - big - 1.5, 0.025, 3.0), theme.passive.with_alpha(a * 0.6));
                self.prop(s, Shape::Dot, at(0.0, y, big, big), rgb(0.66, 0.7, 0.78).with_alpha(a));
                for i in 0..7 {
                    // Light runs over it from one side to the other.
                    let k = (wall * 0.55 + i as f32 / 7.0).fract() * 2.0 - 1.0;
                    let row = ((i * 3) % 7) as f32 / 7.0 * 1.5 - 0.65;
                    let wide = (1.0 - row * row).max(0.0).sqrt();
                    self.prop(s, Shape::Square, at(k * wide * big * 0.9, y + row * big, 0.13 * (1.0 - k * k).max(0.05), 0.085), theme.tints[i % 4].lerp(rgb(1.0, 1.0, 1.0), 0.45).with_alpha(a * (1.0 - k * k)));
                }
                self.prop(s, Shape::Mirrors, at(0.0, y, big, big), rgb(0.2, 0.22, 0.3).with_alpha(a * 0.55));
                let glint = (wall * 3.0).sin().max(0.0);
                self.prop(s, Shape::Star, at(-0.16, y - 0.17, 1.0, 1.0).pre_rotate(wall * 60.0).pre_scale(0.15 * glint, 0.15 * glint), rgb(1.0, 1.0, 1.0).with_alpha(a));
            }
            Stunt::Police => {
                // The bar drops on it once it stands.
                let q = ease_out_bounce(pop(0.12, 0.45));
                let (y, seen, on) = (lerp(-2.2, -0.74, q), a * pop(0.12, 0.1), siren(tau));
                for (i, side) in [-1.0f32, 1.0].into_iter().enumerate() {
                    let (c, dark) = (SIREN[i], SIREN[i].lerp(rgb(0.0, 0.0, 0.0), 0.55));
                    self.prop(s, Shape::Dome, at(side * 0.3, y, 0.21, 0.25), dark.lerp(c.lerp(rgb(1.0, 1.0, 1.0), 0.3), on[i]).with_alpha(seen));
                    self.prop(s, Shape::Dot, at(side * 0.3, y - 0.1, 0.36, 0.3), c.with_alpha(seen * 0.35 * on[i]));
                    self.prop(s, Shape::Dot, at(side * 0.3 - 0.06, y - 0.13, 0.045, 0.045), rgb(1.0, 1.0, 1.0).with_alpha(seen * (0.3 + 0.7 * on[i])));
                }
                self.prop(s, Shape::Square, at(0.0, y - 0.07, 0.12, 0.14), rgb(0.86, 0.88, 0.92).with_alpha(seen));
                self.prop(s, Shape::Square, at(0.0, y + 0.03, 1.16, 0.075), rgb(0.16, 0.17, 0.21).with_alpha(seen));
                self.prop(s, Shape::Square, at(0.0, y + 0.09, 0.86, 0.05), rgb(0.55, 0.57, 0.63).with_alpha(seen));
            }
            Stunt::Music => self.drifting(s, act, half, (Shape::Note, 7, 0.42), true, |i| theme.tints[i % 4]),
            Stunt::Kisses => self.drifting(s, act, half, (Shape::Heart, 9, 0.36), true, |i| PINK.lerp(rgb(1.0, 0.75, 0.82), 0.3 * (i % 3) as f32)),
            Stunt::Cheers => {
                self.drifting(s, act, half, (Shape::Dot, 12, 0.05), true, |_| rgb(1.0, 0.93, 0.7).with_alpha(0.8));
                self.drifting(s, act, half, (Shape::Band, 11, 0.09), true, |_| rgb(1.0, 0.88, 0.5));
            }
            Stunt::Petals => self.drifting(s, act, half, (Shape::Leaf, 13, 0.24), false, |i| rgb(1.0, 0.6, 0.72).lerp(rgb(1.0, 0.92, 0.95), 0.4 * (i % 3) as f32)),
            Stunt::Snow => self.drifting(s, act, half, (Shape::Flake, 15, 0.1), false, |_| rgb(0.92, 0.97, 1.0)),
            Stunt::Cash => {
                for i in 0..9 {
                    let q = tau * (0.4 + 0.2 * r(1, i)) - i as f32 / 9.0 * 0.8;
                    if q <= 0.0 {
                        continue;
                    }
                    let q = q.fract();
                    let flip = (q * 11.0 + i as f32).cos();
                    let x = (r(2, i) - 0.5) * 2.0 * (half + 0.6) + 0.25 * (q * 6.0 + i as f32).sin();
                    let to = at(x, -1.7 + 2.7 * q, 1.0, 1.0).pre_rotate(28.0 * (q * 5.0 + i as f32).sin()).pre_scale(0.5, 0.25 * flip.abs().max(0.1));
                    let seen = a * (PI * q).sin().min(0.5) * 2.0;
                    self.prop(s, Shape::Square, to, rgb(0.33, 0.62, 0.38).lerp(rgb(0.6, 0.85, 0.6), 0.5 * flip.max(0.0)).with_alpha(seen));
                    self.prop(s, Shape::Dot, to.pre_scale(0.16, 0.32), rgb(0.85, 0.95, 0.8).with_alpha(seen));
                }
            }
            Stunt::Divine | Stunt::Angel => {
                let q = ease_out_back(pop(0.12, 0.4)).max(0.0);
                let c = if st == Stunt::Angel { rgb(1.0, 0.95, 0.72) } else { GOLD };
                self.prop(s, Shape::Halo, at(0.0, -0.74 - 0.3 * (1.0 - q) + 0.03 * (wall * 2.2).sin(), 0.42 * q, 0.12 * q), c.with_alpha(a * 0.95 * clamp01f(q)));
            }
            Stunt::King => {
                let q = pop(0.08, 0.5);
                let to = at(0.0, lerp(-3.0, -0.42, ease_out_bounce(q)), 1.0, 1.0).pre_rotate(-7.0 * q + 3.0 * (wall * 1.6).sin() * q).pre_scale(0.72, 0.72);
                self.prop(s, Shape::Crown, to, GOLD.with_alpha(a * clamp01f(q * 8.0)));
            }
            Stunt::Fame => {
                let q = ease_out_back(pop(0.15, 0.4)).max(0.0);
                for (x, big) in [(0.0, 0.24), (-0.5, 0.14), (0.5, 0.14)] {
                    self.prop(s, Shape::Star, at(x, -0.78, 1.0, 1.0).pre_rotate(200.0 * (1.0 - q)).pre_scale(big * q, big * q), GOLD.with_alpha(a * clamp01f(q)));
                }
            }
            Stunt::Demon => {
                let q = ease_out_back(pop(0.05, 0.3)).max(0.0);
                for side in [-1.0f32, 1.0] {
                    self.prop(s, Shape::Horn, at(side * (half - 0.22).max(0.12), -0.34, side * 0.62 * q, 0.62 * q), RED.with_alpha(a * clamp01f(q)));
                }
            }
            Stunt::Slap => {
                let side = if act.key % 2 == 0 { -1.0 } else { 1.0 };
                let q = clamp01f(tau / 0.32);
                for i in 0..9 {
                    let to = at(side * (half + 0.1), 0.0, 1.0, 1.0).pre_rotate(i as f32 * 40.0 + 20.0 * r(1, i)).pre_translate(0.14 + 0.5 * ease_out_cubic(q), 0.0).pre_scale(0.5 * (1.0 - q), 0.12);
                    self.prop(s, Shape::Streak, to, GOLD.with_alpha(a * (1.0 - q)));
                }
            }
            Stunt::Robot => {
                if (wall * 2.6).fract() < 0.6 {
                    self.prop(s, Shape::Square, at(half + 0.26, 0.0, 0.32, 0.74), GREEN.with_alpha(a * 0.9));
                }
                // An antenna, with a light that blinks.
                let q = pop(0.2, 0.2);
                self.prop(s, Shape::Square, at(0.0, -0.4 - 0.2 * q, 0.035, 0.4 * q), GREEN.with_alpha(a * 0.8));
                let lit = if (wall * 3.0).fract() < 0.5 { 1.0 } else { 0.3 };
                self.prop(s, Shape::Dot, at(0.0, -0.4 - 0.42 * q, 0.075 * q, 0.075 * q), RED.with_alpha(a * lit));
            }
            Stunt::Frame => {
                // One side after the other.
                let (w, h, d) = (half + 0.38, 0.72, 0.09);
                let side = |i: usize| ease_in_out(pop(0.12 * i as f32, 0.2));
                for (k, d, c) in [(1.0, d, GOLD), (0.0, d * 0.35, GOLD.lerp(theme.passive, 0.4))] {
                    let (w, h) = (w + 0.13 * k, h + 0.13 * k);
                    let q = [side(0), side(1), side(2), side(3)];
                    self.prop(s, Shape::Square, at(-w + w * q[0], -h, 2.0 * w * q[0], d), c.with_alpha(a));
                    self.prop(s, Shape::Square, at(w, -h + h * q[1], d, 2.0 * h * q[1]), c.with_alpha(a));
                    self.prop(s, Shape::Square, at(w - w * q[2], h, 2.0 * w * q[2], d), c.with_alpha(a));
                    self.prop(s, Shape::Square, at(-w, h - h * q[3], d, 2.0 * h * q[3]), c.with_alpha(a));
                }
            }
            Stunt::Flag => {
                let q = ease_out_cubic(pop(0.2, 0.4));
                let long = 2.0 * half + 0.5;
                for y in [-0.66f32, 0.72] {
                    self.prop(s, Shape::Square, at((q - 1.0) * long / 2.0, y, long * q, long / 12.0), rgb(0.05, 0.05, 0.06).with_alpha(a * 0.85));
                    self.prop(s, Shape::Checks, at((q - 1.0) * long / 2.0, y, long * q, long), rgb(1.0, 1.0, 1.0).with_alpha(a));
                }
            }
            Stunt::Bolt => {
                // From the top of the screen, and once more.
                let top = (s.cy / s.size).max(1.4);
                for (from, kind, x) in [(0.0, act.key % 5, 0.0), (0.14, act.key % 3 + 5, -0.5 * half), (0.75, act.key % 4 + 8, 0.6 * half)] {
                    let t = tau - from;
                    if !(0.0..0.3).contains(&t) {
                        continue;
                    }
                    let k = (1.0 - t / 0.3) * if (t * 30.0) as u32 % 3 == 1 { 0.35 } else { 1.0 };
                    let to = at(x, -top, top, top - 0.3);
                    self.prop(s, Shape::Bolt(kind as u8), to.pre_scale(2.2, 1.0), ICE.with_alpha(a * 0.4 * k));
                    self.prop(s, Shape::Bolt(kind as u8), to, rgb(1.0, 1.0, 1.0).with_alpha(a * k));
                    for i in 0..8 {
                        let to = at(x, -0.34, 1.0, 1.0).pre_rotate(-180.0 + 22.0 * i as f32 + 14.0 * r(2, i)).pre_translate(0.1 + 2.6 * t, 0.0).pre_scale(0.3, 0.05);
                        self.prop(s, Shape::Streak, to, ICE.with_alpha(a * k));
                    }
                }
            }
            Stunt::Doors | Stunt::Curtain => {
                let shut = if st == Stunt::Doors { 1.0 - ease_in_out(pop(0.12, 0.55)) } else { ease_in_out(pop(0.35, 0.4)) * (1.0 - ease_in_out(pop(1.15, 0.6))) };
                // The curtain stays at the sides.
                let shut = if st == Stunt::Curtain { lerp(0.2 * pop(0.0, 0.2), 1.0, shut) } else { shut };
                let (w, h) = (half + 0.3, 1.36);
                for side in [-1.0f32, 1.0] {
                    let to = at(side * w * (1.0 - shut / 2.0), 0.0, w * shut, h);
                    if st == Stunt::Curtain {
                        self.prop(s, Shape::Square, to, RED.lerp(rgb(0.0, 0.0, 0.0), 0.25).with_alpha(a));
                        self.prop(s, Shape::Folds, to, RED.lerp(ORANGE, 0.12).with_alpha(a * 0.75));
                    } else if shut > 0.01 {
                        self.prop(s, Shape::Square, to, rgb(0.62, 0.65, 0.7).with_alpha(a));
                        self.prop(s, Shape::Square, at(side * w * (1.0 - shut), 0.0, 0.035, h), rgb(0.25, 0.27, 0.3).with_alpha(a));
                    }
                }
                if st == Stunt::Doors {
                    // On its way up.
                    for i in 0..3 {
                        let lit = if (tau * 5.0) as usize % 3 == i { 1.0 } else { 0.3 };
                        self.prop(s, Shape::Shard, at(0.0, -0.8 - 0.17 * i as f32, 0.7, 0.13), theme.active.with_alpha(a * lit));
                    }
                }
            }
            Stunt::Censor => {
                let (on, off) = (ease_out_cubic(pop(0.22, 0.16)), ease_in_out(pop(1.1, 0.25)));
                let long = 2.0 * half + 0.24;
                self.prop(s, Shape::Square, at(long * (on - 1.0 + off) / 2.0, 0.0, long * (on - off).max(0.0), 0.86), theme.passive.with_alpha(a));
            }
            Stunt::Sleep => {
                for i in 0..3 {
                    let q = ((tau - 0.4) * 0.45 - i as f32 / 3.0).max(-1.0);
                    if q < 0.0 {
                        continue;
                    }
                    let q = q.fract();
                    let (x, y) = (half + 0.2 + 0.7 * q + 0.1 * (q * 9.0).sin(), -0.3 - 1.1 * q);
                    let mut one = WordSpec::new("z", W_BLACK, s.size * (0.3 + 0.35 * q), s.cx + x * s.size, s.cy + y * s.size, theme.passive.with_alpha(a * (PI * q).sin()));
                    (one.fx, one.clamp) = (false, false);
                    self.word(one);
                }
            }
            Stunt::Scribble => {
                let n = ((2.0 * half / 0.34).ceil() as usize).clamp(2, 24);
                let one = 2.0 * half / n as f32;
                let seen = pop(0.1, 0.55) * n as f32;
                for i in 0..n.min(seen.ceil() as usize) {
                    let k = clamp01f(seen - i as f32);
                    let x = -half + one * (i as f32 + 0.5 * k);
                    self.prop(s, Shape::Loop, at(x, 0.6 + 0.03 * (r(3, i) - 0.5), one * k, 0.3), theme.active.with_alpha(a));
                }
            }
            Stunt::Braid => {
                let room = ((self.ctx.h - s.cy) / s.size - 0.4).clamp(0.6, 5.0);
                let n = (room / 0.21) as usize;
                let shown = ease_out_cubic(pop(0.1, 1.1)) * n as f32;
                for i in 0..n.min(shown.ceil() as usize) {
                    let y = 0.36 + 0.21 * i as f32;
                    let side = if i % 2 == 0 { 1.0 } else { -1.0 };
                    let x = half - 0.12 + 0.05 * y * (wall * 1.9 - y).sin() + 0.055 * side;
                    let k = clamp01f(shown - i as f32) * (1.0 - 0.3 * i as f32 / n as f32);
                    let last = i + 2 == n;
                    self.prop(s, Shape::Leaf, at(x, y, 1.0, 1.0).pre_rotate(side * 32.0).pre_scale(0.34 * k, 0.36 * k), if last { RED } else { GOLD.lerp(ORANGE, 0.25 * (i % 2) as f32) }.with_alpha(a));
                }
            }
            Stunt::Buried => {
                let q = ease_out_cubic(clamp01f(tau / 0.35));
                self.prop(s, Shape::Square, at(0.0, 0.225, (2.0 * half + 1.0) * q, 0.05), theme.passive.with_alpha(a * 0.9));
            }
            Stunt::Bars => {
                let q = ease_out_expo(clamp01f(tau / 0.4));
                for y in [-0.68f32, 0.68] {
                    self.prop(s, Shape::Square, at(0.0, y, (2.0 * half + 0.1) * q, 0.13), RED.with_alpha(a));
                }
            }
            Stunt::Laser => {
                // Three shots, to the edge of the screen.
                let far = ((self.ctx.w - s.cx) / s.size - half).max(1.0);
                let (shot, t) = ((tau / 0.22) as u32, (tau / 0.22).fract());
                if shot < 3 {
                    let k = a * (1.0 - t);
                    self.prop(s, Shape::Square, at(half + 0.14 + far / 2.0, 0.0, far, 0.3 * (1.0 - t)), GREEN.with_alpha(k * 0.35));
                    self.prop(s, Shape::Square, at(half + 0.14 + far / 2.0, 0.0, far, 0.1 * (1.0 - t)), rgb(0.9, 1.0, 0.92).with_alpha(k));
                    self.prop(s, Shape::Dot, at(half + 0.14, 0.0, 0.26 * (1.0 - t), 0.26 * (1.0 - t)), GREEN.with_alpha(k));
                }
            }
            _ => {}
        }
    }
}
