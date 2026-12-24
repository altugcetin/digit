//! Lyrics choreography. Every frame is a pure function of the song time, so
//! seeking, pausing, frame drops and any refresh rate give the same motion.
//!
//! A *preset* (see `presets.rs`) combines a layout engine (column, path,
//! rows, focus, sticker, marquee), a word entrance, a per-letter animation,
//! a decoration and an exit. `auto` picks one main preset per song and
//! accent presets per line.
//!
//! Every preset additionally gets:
//! * a karaoke fill that follows the singer (syllable-accurate with Apple
//!   Music lyrics) and a stretch on held notes,
//! * word-meaning effects (`fx.rs`): color names, RGB rainbow, fire, gold...,
//! * a springy left/right tilt on repeated words ("it's me, it's me"),
//! * clamping so text never leaves the screen.

mod acts;
mod chat;
mod cuts;
mod moves;
mod presets;
mod sparks;
mod story;
mod stunts;
mod styles;
mod wheel;
mod wild;

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::lyricwall::geom::{Path, PathBuilder, Transform};

use crate::lyricwall::beat::Beat;
use crate::lyricwall::color::{Hsl, Rgba};
use crate::lyricwall::config::StyleCfg;
use crate::lyricwall::fx::{self, Effect, Fx};
use crate::lyricwall::lean::{Lean, Way};
use crate::lyricwall::icons::{self, Icon};
use crate::lyricwall::lyrics::{Line, Lyrics, Word};
use crate::lyricwall::palette::Theme;
use crate::lyricwall::player::Snapshot;
use crate::lyricwall::text::{Fonts, Shaped, W_BOLD, W_HEAVY};

#[cfg(test)]
pub use presets::preset_names;
use presets::{Layout, Preset};
use story::Part;
pub use story::Story;
pub use stunts::Stunt;
pub use wild::StarLetter;

/// Linear gradient in the item's local coordinates.
pub struct Gradient {
    pub stops: Vec<(f32, Rgba)>,
    pub p0: (f32, f32),
    pub p1: (f32, f32),
    pub repeat: bool,
}

/// Something to paint.
pub enum Item {
    Text {
        shaped: Arc<Shaped>,
        ts: Transform,
        color: Rgba,
        /// 3D offset copies: (color, dx, dy) in pixels.
        extrude: Option<(Rgba, f32, f32)>,
        shadow: Option<(Rgba, f32, f32)>,
        gradient: Option<Arc<Gradient>>,
        /// Soft outline glow: (color, width in px).
        glow: Option<(Rgba, f32)>,
        /// Outline stroke: (color, width in px).
        stroke: Option<(Rgba, f32)>,
    },
    Shape {
        path: Arc<Path>,
        ts: Transform,
        color: Rgba,
        shadow: Option<(Rgba, f32, f32)>,
        gradient: Option<Arc<Gradient>>,
        glow: Option<(Rgba, f32)>,
        stroke: Option<(Rgba, f32)>,
    },
}

#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    /// Animation time: the song time plus `LEAD`, so entrances finish as the
    /// word is sung instead of starting then.
    pub t: f64,
    /// The real song time, for karaoke fills and held notes.
    pub t_sing: f64,
    pub wall: f64,
    pub w: f32,
    pub h: f32,
    /// Text block anchor in pixels.
    pub anchor: (f32, f32),
    /// Base word size in pixels.
    pub base: f32,
    pub theme: &'a Theme,
    pub cfg: &'a StyleCfg,
    /// Title/artist card during intros, breaks and when there are no lyrics.
    pub show_title: bool,
    /// What the song's words tell of it, and the style of each line.
    pub story: &'a Story,
    /// What's heard right now.
    pub beat: Beat,
    /// Words move at all.
    pub moves: bool,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Timing {
    /// Something is moving faster than the idle drift.
    pub fast: bool,
    /// Seconds until the next word starts (for frame scheduling).
    pub next_event: Option<f64>,
    /// Anything visible at all.
    pub visible: bool,
}

/// What tells a song's styles from another's.
pub fn seed(track: &crate::lyricwall::player::TrackInfo) -> u64 {
    hash_str(&format!("{}{}", track.title, track.artist))
}

/// Seconds a finished line needs to leave the screen.
const LINE_FADE: f64 = 0.38;
/// Seconds a word takes to slide into place.
const ENTER: f64 = 0.26;
/// The longest it takes, in slow songs.
const ENTER_SLOW: f64 = 0.6;
/// How much earlier than sung words start to animate in.
pub const LEAD: f64 = 0.12;
/// Lines further apart than this do not continue each other's column.
const CONTINUE_GAP: f64 = 2.5;

pub fn build(snap: &Snapshot, ctx: &Ctx, fonts: &mut Fonts, items: &mut Vec<Item>) -> Timing {
    items.clear();
    let mut timing = Timing::default();
    let Some(track) = &snap.track else { return timing };
    let t = ctx.t;
    let story = ctx.story;
    fonts.set_heft(ctx.beat.heft);

    if let Some(ly) = snap.lyrics.as_deref() {
        let cur = ly.line_index_at(t);
        // Behind all of it.
        for l in story.lit.iter().rev().skip_while(|l| l.at > t).take_while(|l| t - l.at < sparks::BURN).filter(|_| ctx.moves) {
            let mut b = Builder::new(ctx, fonts, items);
            let alpha = b.opacity();
            b.spark(l.what, l.key, (t - l.at) as f32, ctx.anchor, ctx.base * 1.9 * l.big, alpha);
            (timing.fast, timing.visible) = (true, true);
        }
        if let Some(c) = cur {
            let preset = story.parts[c].style;
            // Lines in the same flowing preset continue one column.
            let mut first = c;
            if preset.flows() || preset.rolls() {
                while first > 0
                    && c - first < 3
                    && story.parts[first - 1].style.name == preset.name
                    && story.parts[first - 1].chorus == story.parts[c].chorus
                    && ly.lines[first].start - ly.lines[first - 1].sung < CONTINUE_GAP
                {
                    first -= 1;
                }
            }
            // The line before the group leaves with its own preset's exit, unless it turns into
            // this one.
            if first > 0 && !story.parts[first - 1].on {
                let exit = ((t - story.parts[first - 1].end) / story.parts[first - 1].fade).clamp(0.0, 1.0) as f32;
                if exit < 1.0 {
                    draw_lines(ctx, fonts, items, ly, (first - 1, first - 1), exit.max(0.001));
                    timing.fast = true;
                }
            }
            let exit = ((t - story.parts[c].end) / story.parts[c].fade).clamp(0.0, 1.0) as f32;
            if exit < 1.0 {
                draw_lines(ctx, fonts, items, ly, (first, c), exit);
                timing.visible = true;
                if exit > 0.0 {
                    timing.fast = true;
                }
            }
            let group = ly.lines[first..=c].iter().flat_map(|l| &l.words);
            if group.clone().any(|w| t >= w.start - 0.5 && t < w.end + 1.2) {
                timing.fast = true;
            }
            // Effects and some presets animate continuously while visible.
            if preset.always_moving() || (story.parts[c].piece.is_some() && t < story.parts[c].end) || group.clone().any(|w| w.start <= t && (w.repeat > 0 || !fx::analyze(&w.text).is_none())) || (first..=c).any(|i| !story.parts[i].acts.is_empty()) {
                timing.fast = true;
            }
        }
        let mut next = cur.and_then(|c| ly.lines[c].words.iter().find(|w| w.start > t).map(|w| w.start));
        if next.is_none() {
            next = ly.lines.get(cur.map(|c| c + 1).unwrap_or(0)).map(|l| l.start);
        }
        timing.next_event = next.map(|n| (n - t - 0.5).max(0.0));

        // After the last line, what's left of the song has the screen for a while, then its name.
        let over = ly.lines.last().map_or(-1.0, |l| t - l.end - LINE_FADE - 0.5);
        let mut left = false;
        if ctx.show_title && (0.0..wild::FAREWELL).contains(&over) {
            left = Builder::new(ctx, fonts, items).farewell(if ctx.moves { over as f32 } else { over.clamp(5.0, 10.0) as f32 });
            timing.visible |= left;
            timing.fast |= left && (over < 4.0 || over > wild::FAREWELL - 1.0);
        }
        if ctx.show_title && !left && title_visible(ly, cur, t) {
            let alpha = title_alpha(ly, t);
            if alpha > 0.0 {
                Builder::new(ctx, fonts, items).title(&track.title, &track.artist, alpha);
                timing.visible = true;
                if alpha < 1.0 {
                    timing.fast = true;
                }
            }
        }
    } else if ctx.show_title {
        Builder::new(ctx, fonts, items).title(&track.title, &track.artist, 1.0);
        timing.visible = true;
    }
    timing.fast |= timing.visible && ctx.beat.on;
    timing
}

/// How it all leans at `t`: with the music, in the way of the line that's sung, toward the one of
/// two voices that sings it, and back before a chorus.
pub fn lean(ly: &Lyrics, story: &Story, t: f64, beat: Beat) -> Lean {
    let of = |i: usize| {
        let part = &story.parts[i];
        let look = if part.style.layout == Layout::Duet { if ly.lines[i].other { -5.0 } else { 5.0 } } else { 0.0 };
        part.way.lean(beat).and(Lean { yaw: look, ..Lean::default() }, 1.0)
    };
    let cur = ly.line_index_at(t);
    let idle = Way::Orbit.lean(beat);
    let mut out = cur.map_or(idle, |c| {
        let k = ease_in_out(clamp01((t - ly.lines[c].start) / 1.1));
        let before = c.checked_sub(1).map_or(idle, of);
        before.and(before, -k).and(of(c), k)
    });
    let comes = |i: usize| story.parts.get(i).is_some_and(|p| p.chorus.is_some() && (i == 0 || story.parts[i - 1].chorus != p.chorus));
    for i in [cur, Some(cur.map_or(0, |c| c + 1))].into_iter().flatten().filter(|i| comes(*i)) {
        out = out.and(Lean::chorus((t - ly.lines[i].start) as f32), 1.0);
    }
    out
}

/// Draws the lines `first` to `last` of the song in the style of the last one.
fn draw_lines(ctx: &Ctx, fonts: &mut Fonts, items: &mut Vec<Item>, ly: &Lyrics, (first, last): (usize, usize), exit: f32) {
    let part = &ctx.story.parts[last];
    let own = Ctx { base: ctx.base * story::grown(ctx, fonts, &ly.lines[last], part), ..*ctx };
    // Those with sides, an outline or a glow take too long to draw anew as it gets louder.
    fonts.set_heft(if part.style.extrude || part.style.glow || part.style.outline || part.style.layout == Layout::Solo { 0.0 } else { ctx.beat.heft });
    let mut b = Builder::new(&own, fonts, items);
    if ctx.moves {
        // A line that turned into this one is still acting while it goes.
        for i in if part.style.runs() { first.saturating_sub(1) } else { first }..=last {
            b.acts.extend(ctx.story.parts[i].acts.iter().map(|(w, e)| (&ly.lines[i].words[*w], *e)));
        }
    }
    if ctx.moves {
        if part.piece.is_some() && !part.style.runs() && part.style.layout != Layout::Wide {
            b.glide = glide(&ly.lines[last], part, ctx);
        }
        let (comes, goes) = cuts::cuts(&part.style);
        if comes {
            b.glide = b.glide.post_concat(cuts::between(ctx.story.seed, first).come((ctx.t - ly.lines[first].start) as f32, own.base, ctx.anchor));
        }
        b.cut = goes.then(|| cuts::between(ctx.story.seed, last + 1));
    }
    b.lines(&part.style, ly, (first, last), ctx.story.seed, exit);
}

/// Where a piece of a line has got to: it never stands still.
fn glide(line: &Line, part: &Part, ctx: &Ctx) -> Transform {
    let tau = (ctx.t - line.start) as f32;
    let on = tau.min(4.0);
    let (b, (ax, ay)) = (ctx.base, ctx.anchor);
    // To the left for the most part, or closer.
    let (x, k) = match mix64(ctx.story.seed ^ (part.chorus.map_or(0, |c| c.0 as u64 + 1)) ^ hash_str(part.style.name)) % 3 {
        0 => (0.0, 0.94 + 0.07 * on.min(2.5)),
        _ => (b * (0.35 - 0.62 * on), 1.0),
    };
    Transform::from_translate(ax + x, ay).pre_scale(k, k).pre_translate(-ax, -ay)
}

fn title_visible(ly: &Lyrics, cur: Option<usize>, t: f64) -> bool {
    match cur {
        None => true,
        Some(c) => {
            let gone = t > ly.lines[c].end + LINE_FADE;
            let next_far = ly.lines.get(c + 1).is_none_or(|n| n.start - t > 6.0);
            gone && next_far && t - ly.lines[c].end > 4.0
        }
    }
}

fn title_alpha(ly: &Lyrics, t: f64) -> f32 {
    let next = ly.lines.iter().find(|l| l.start > t).map(|l| l.start);
    let out = next.map(|n| ((n - 0.6 - t) / 0.5).clamp(0.0, 1.0)).unwrap_or(1.0);
    let prev_end = ly.lines.iter().rev().find(|l| l.end <= t).map(|l| l.end);
    let inn = prev_end.map(|e| ((t - e - 4.0) / 0.8).clamp(0.0, 1.0)).unwrap_or(1.0);
    (out * inn) as f32
}

fn drift(ctx: &Ctx) -> (f32, f32) {
    if !ctx.cfg.drift {
        return (0.0, 0.0);
    }
    let w = ctx.wall;
    let a = ctx.base * 0.07;
    ((w * 0.23).sin() as f32 * a, (w * 0.17 + 1.3).sin() as f32 * a * 0.7)
}

// ---------------------------------------------------------------------------
// Easing, springs, noise

pub(crate) fn clamp01(x: f64) -> f32 {
    x.clamp(0.0, 1.0) as f32
}
pub(crate) fn clamp01f(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}
pub(crate) fn ease_out_cubic(x: f32) -> f32 {
    1.0 - (1.0 - x).powi(3)
}
pub(crate) fn ease_out_quart(x: f32) -> f32 {
    1.0 - (1.0 - x).powi(4)
}
pub(crate) fn ease_out_expo(x: f32) -> f32 {
    if x >= 1.0 { 1.0 } else { 1.0 - 2f32.powf(-10.0 * x) }
}
pub(crate) fn ease_in_out(x: f32) -> f32 {
    if x < 0.5 { 4.0 * x * x * x } else { 1.0 - (-2.0 * x + 2.0).powi(3) / 2.0 }
}
pub(crate) fn ease_out_back(x: f32) -> f32 {
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (x - 1.0).powi(3) + c1 * (x - 1.0).powi(2)
}
pub(crate) fn ease_out_elastic(x: f32) -> f32 {
    if x <= 0.0 {
        0.0
    } else if x >= 1.0 {
        1.0
    } else {
        2f32.powf(-10.0 * x) * ((x * 10.0 - 0.75) * (2.0 * std::f32::consts::PI / 3.0)).sin() + 1.0
    }
}
pub(crate) fn ease_out_bounce(x: f32) -> f32 {
    let (n1, d1) = (7.5625, 2.75);
    if x < 1.0 / d1 {
        n1 * x * x
    } else if x < 2.0 / d1 {
        let x = x - 1.5 / d1;
        n1 * x * x + 0.75
    } else if x < 2.5 / d1 {
        let x = x - 2.25 / d1;
        n1 * x * x + 0.9375
    } else {
        let x = x - 2.625 / d1;
        n1 * x * x + 0.984375
    }
}
/// Opacity of a leaving line: drops fast so it never clutters the next one.
pub(crate) fn exit_alpha(exit: f32) -> f32 {
    (1.0 - exit.clamp(0.0, 1.0)).powi(4)
}
pub(crate) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Step response of an under-damped spring (0 → 1, overshoots, settles).
/// Superposing these keeps motion continuous however targets change.
pub(crate) fn spring(tau: f64, omega: f64, zeta: f64) -> f32 {
    if tau <= 0.0 {
        return 0.0;
    }
    let wd = omega * (1.0 - zeta * zeta).sqrt();
    let decay = (-zeta * omega * tau).exp();
    (1.0 - decay * ((wd * tau).cos() + zeta * omega / wd * (wd * tau).sin())) as f32
}

pub(crate) fn mix64(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ceb9fe1a85ec53);
    x ^ (x >> 33)
}
pub(crate) fn rand01(seed: u64, k: u64) -> f32 {
    (mix64(seed ^ k.wrapping_mul(0x2545F4914F6CDD1D)) % 10_000) as f32 / 10_000.0
}
pub(crate) fn hash_str(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}
/// Smooth pseudo-noise in -1..1.
pub(crate) fn wobble(t: f64, k: f32) -> f32 {
    let k = k as f64;
    ((t * 37.0 + k).sin() * 0.6 + (t * 23.0 + k * 1.7).sin() * 0.4) as f32
}
fn word_key(w: &Word) -> u64 {
    (w.start * 1000.0) as u64
}

/// Seconds `w` takes to slide into place: longer when it's sung slowly, for the words of a slow
/// song to glide rather than to jump and wait.
pub(crate) fn enter_secs(w: &Word) -> f64 {
    ((w.end - w.start) * 0.5).clamp(ENTER, ENTER_SLOW)
}

/// Horizontal stretch for held notes: a long "dooooğru" widens as it is sung.
pub(crate) fn held_stretch(w: &Word, t: f64) -> f32 {
    let dur = (w.end - w.start) as f32;
    if dur < 0.75 || t < w.start {
        return 1.0;
    }
    1.0 + 0.16 * ((dur - 0.75) / 1.25).min(1.0) * ease_out_cubic(w.progress(t))
}

/// Karaoke fill progress for a word not yet fully sung (0 before it starts).
pub(crate) fn sing(w: &Word, t: f64) -> Option<f32> {
    (t < w.end).then(|| w.progress(t))
}

/// Springy left/right tilt (degrees) for repeated words, alternating sides.
pub(crate) fn repeat_tilt(w: &Word, t: f64) -> f32 {
    if w.repeat == 0 {
        return 0.0;
    }
    let side = if w.repeat % 2 == 1 { 1.0 } else { -1.0 };
    let side = side * if word_key(w) % 2 == 0 { 1.0 } else { -1.0 };
    side * 7.0 * spring(t - w.start, 16.0, 0.22)
}

/// Rocking angle (degrees) of a whole block: each new word kicks it to the
/// other side and a spring carries it over (the first reference animation).
pub(crate) fn rock_angle(words: &[&Word], t: f64, amp: f32) -> f32 {
    if amp == 0.0 {
        return 0.0;
    }
    let started: Vec<&&Word> = words.iter().filter(|w| w.start <= t).collect();
    let n = started.len();
    if n == 0 {
        return 0.0;
    }
    let target = |k: usize| if k % 2 == 0 { amp } else { -amp };
    let from = n.saturating_sub(8);
    let mut angle = if from == 0 { 0.0 } else { target(from - 1) };
    for (k, w) in started.iter().enumerate().skip(from) {
        let prev = if k == 0 { 0.0 } else { target(k - 1) };
        angle += (target(k) - prev) * spring(t - w.start, 11.0, 0.28);
    }
    angle
}

// ---------------------------------------------------------------------------

pub(crate) struct Builder<'a, 'b> {
    ctx: &'a Ctx<'b>,
    fonts: &'a mut Fonts,
    items: &'a mut Vec<Item>,
    drift: (f32, f32),
    /// Applied after every item's own transform (rocking, exits).
    group: Transform,
    /// How far a piece of a line has moved.
    glide: Transform,
    /// How the line leaves, when that isn't by its style's own exit.
    cut: Option<cuts::Cut>,
    /// The words that act out what they say (`acts.rs`).
    acts: Vec<(&'a Word, Effect)>,
}

impl<'a, 'b> Builder<'a, 'b> {
    fn new(ctx: &'a Ctx<'b>, fonts: &'a mut Fonts, items: &'a mut Vec<Item>) -> Self {
        Self { ctx, fonts, items, drift: drift(ctx), group: Transform::identity(), glide: Transform::identity(), cut: None, acts: Vec::new() }
    }
}

/// Decorations drawn with a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Deco {
    None,
    /// Flat rectangle hugging the word.
    Tag,
    /// Rounded capsule (chat bubble).
    Pill,
    /// Big rounded card with a shadow.
    Card,
    /// Rubber-stamp frame.
    Stamp,
    /// Marker stroke behind the sung part.
    Highlight,
    /// Line drawn under the word.
    Underline,
}

/// How a single word is painted.
#[derive(Clone)]
pub(crate) struct WordSpec<'s> {
    pub text: &'s str,
    pub weight: u16,
    /// Font size in px.
    pub size: f32,
    /// Center of the word's cap-height box.
    pub cx: f32,
    pub cy: f32,
    pub rot: f32,
    /// Extra scale per axis (flips, curtains, squash and stretch).
    pub sx: f32,
    pub sy: f32,
    /// Horizontal shear.
    pub skew: f32,
    /// How much further down its right side is, for its width.
    pub rise: f32,
    /// Rotation pivot, in em above (negative) or below the word center.
    pub pivot_y: f32,
    pub color: Rgba,
    pub extrude: bool,
    pub deco: Deco,
    /// Progress of the decoration's own animation.
    pub deco_k: f32,
    pub icon: Option<(Icon, f32)>,
    /// Karaoke progress (0..1) while the word is being sung.
    pub sing: Option<f32>,
    /// Horizontal stretch (held notes).
    pub stretch: f32,
    /// Keep the word fully on screen.
    pub clamp: bool,
    /// Apply word-meaning effects.
    pub fx: bool,
    /// Hollow text that fills in as it is sung.
    pub outline: bool,
    /// Reflection below the word.
    pub mirror: bool,
    /// Motion trail: offset per copy (em) and number of copies.
    pub ghosts: Option<(f32, f32, u8)>,
    /// Neon glow around the word.
    pub glow: bool,
    /// Printed on something: it has no shadow.
    pub flat: bool,
}

impl<'s> WordSpec<'s> {
    pub fn new(text: &'s str, weight: u16, size: f32, cx: f32, cy: f32, color: Rgba) -> Self {
        WordSpec {
            text,
            weight,
            size,
            cx,
            cy,
            rot: 0.0,
            sx: 1.0,
            sy: 1.0,
            skew: 0.0,
            rise: 0.0,
            pivot_y: 0.0,
            color,
            extrude: false,
            deco: Deco::None,
            deco_k: 1.0,
            icon: None,
            sing: None,
            stretch: 1.0,
            clamp: true,
            fx: true,
            outline: false,
            mirror: false,
            ghosts: None,
            glow: false,
            flat: false,
        }
    }
}

/// Per-glyph pose for letter animations (em units / degrees).
#[derive(Clone, Copy)]
pub(crate) struct Pose {
    pub dx: f32,
    pub dy: f32,
    pub rot: f32,
    /// How far to the right its top is, for its height.
    pub lean: f32,
    pub sx: f32,
    pub sy: f32,
    pub alpha: f32,
    /// Draw this character instead (scramble/decode effects).
    pub swap: Option<char>,
}

impl Pose {
    pub const REST: Pose = Pose { dx: 0.0, dy: 0.0, rot: 0.0, lean: 0.0, sx: 1.0, sy: 1.0, alpha: 1.0, swap: None };
}

impl Builder<'_, '_> {
    pub fn opacity(&self) -> f32 {
        self.ctx.cfg.opacity.clamp(0.0, 1.0)
    }

    fn shadow(&self, size: f32) -> Option<(Rgba, f32, f32)> {
        self.ctx.cfg.shadow.then(|| (self.ctx.theme.shadow, size * 0.012, size * 0.045))
    }

    /// Width of a word at `size` px.
    pub fn measure(&mut self, text: &str, weight: u16, size: f32) -> f32 {
        self.fonts.shape(text, weight).advance * size
    }

    pub fn icon_for(&self, text: &str) -> Option<Icon> {
        // What a word does says enough.
        let does = matches!(fx::analyze(text).effect, Effect::Stunt(_));
        if self.ctx.cfg.icons && !does { icons::icon_for(text) } else { None }
    }

    fn push(&mut self, mut item: Item) {
        if self.group != Transform::identity() {
            match &mut item {
                Item::Text { ts, .. } | Item::Shape { ts, .. } => *ts = ts.post_concat(self.group),
            }
        }
        self.items.push(item);
    }

    fn shape(&mut self, path: Path, ts: Transform, color: Rgba) {
        self.push(Item::Shape { path: Arc::new(path), ts, color, shadow: None, gradient: None, glow: None, stroke: None });
    }

    /// Shrink to fit the screen width and keep the block inside the margins.
    /// `left`/`right` are the block's extents from its center, in px.
    pub fn fit(&self, size: f32, cx: f32, cy: f32, left: f32, right: f32, half_h: f32) -> (f32, f32, f32) {
        let (w, h) = (self.ctx.w, self.ctx.h);
        let margin = w * 0.035;
        let width = left + right;
        let max_w = w - margin * 2.0;
        let k = if width > max_w { max_w / width } else { 1.0 };
        let (left, right, half_h) = (left * k, right * k, half_h * k);
        let cx = if left + right >= max_w {
            w / 2.0 - (right - left) / 2.0
        } else {
            cx.clamp(margin + left, w - margin - right)
        };
        let my = h * 0.04;
        let cy = if half_h * 2.0 >= h - my * 2.0 { h / 2.0 } else { cy.clamp(my + half_h, h - my - half_h) };
        (size * k, cx, cy)
    }

    /// What the word looks like for what it means, or for what the song's script has it do.
    fn fx_of(&self, s: &WordSpec) -> Fx {
        if !s.fx {
            return Fx::default();
        }
        let fx = match self.acts.iter().find(|(w, _)| std::ptr::eq(w.text.as_str(), s.text)).filter(|_| self.ctx.cfg.script.is_some()) {
            Some((_, effect)) => Fx { effect: *effect, ..fx::analyze(s.text) },
            None => fx::analyze(s.text),
        };
        if let Effect::Stunt(st) = fx.effect { st.look() } else { fx }
    }

    /// Color/gradient/glow and pose tweaks from the word's meaning.
    #[allow(clippy::type_complexity)]
    fn effect(&self, s: &mut WordSpec, adv: f32, cap: f32) -> (Rgba, Option<Arc<Gradient>>, Option<(Rgba, f32)>) {
        let theme = self.ctx.theme;
        let wall = self.ctx.wall;
        let a = s.color.a;
        let f = self.fx_of(s);
        let key = (hash_str(s.text) % 1000) as f32;
        let mut color = s.color;
        let mut glow = None;
        if let Some(c) = f.color {
            color = c.with_alpha(a);
            if theme.dark && c.luminance() < 0.05 {
                glow = Some((theme.passive.with_alpha(a * 0.8), s.size * 0.14));
            } else if !theme.dark && c.luminance() > 0.8 {
                glow = Some((Rgba::new(0.0, 0.0, 0.0, a * 0.5), s.size * 0.12));
            }
        }
        let mut gradient = None;
        match f.effect {
            Effect::None => {}
            Effect::Rainbow => {
                let len = adv.max(1.2);
                let shift = (wall as f32 * 0.9).rem_euclid(1.0) * len;
                let stops = (0..=6)
                    .map(|i| (i as f32 / 6.0, Hsl::new(i as f32 * 60.0, 1.0, 0.6).to_rgba().with_alpha(a)))
                    .collect();
                gradient = Some(Gradient { stops, p0: (-shift, 0.0), p1: (len - shift, 0.0), repeat: true });
            }
            Effect::Fire => {
                let flick = 0.86 + 0.14 * wobble(wall, key);
                let stops = vec![
                    (0.0, Rgba::from_u8(255, 232, 110).with_alpha(a * flick)),
                    (0.5, Rgba::from_u8(255, 140, 0).with_alpha(a * flick)),
                    (1.0, Rgba::from_u8(226, 34, 27).with_alpha(a * flick)),
                ];
                gradient = Some(Gradient { stops, p0: (0.0, -cap * 1.05), p1: (0.0, 0.12), repeat: false });
                s.cy += wobble(wall * 0.7, key) * s.size * 0.012;
            }
            Effect::Gold | Effect::Silver => {
                let (base, deep, shine) = if f.effect == Effect::Gold {
                    (Rgba::from_u8(245, 197, 66), Rgba::from_u8(196, 140, 24), Rgba::from_u8(255, 250, 220))
                } else {
                    (Rgba::from_u8(214, 219, 228), Rgba::from_u8(150, 158, 172), Rgba::from_u8(255, 255, 255))
                };
                let pos = ((wall as f32 * 0.55 + key * 0.001).rem_euclid(1.6) - 0.3) * adv;
                let band = adv.max(0.8) * 0.5;
                let stops = vec![
                    (0.0, deep.with_alpha(a)),
                    (0.38, base.with_alpha(a)),
                    (0.5, shine.with_alpha(a)),
                    (0.62, base.with_alpha(a)),
                    (1.0, deep.with_alpha(a)),
                ];
                gradient = Some(Gradient { stops, p0: (pos - band, -cap), p1: (pos + band, 0.0), repeat: false });
            }
            Effect::Ice => {
                let stops = vec![
                    (0.0, Rgba::from_u8(255, 255, 255).with_alpha(a)),
                    (0.55, Rgba::from_u8(160, 232, 255).with_alpha(a)),
                    (1.0, Rgba::from_u8(60, 170, 255).with_alpha(a)),
                ];
                gradient = Some(Gradient { stops, p0: (0.0, -cap), p1: (0.0, 0.1), repeat: false });
                s.cx += (wall * 70.0 + key as f64).sin() as f32 * s.size * 0.006;
            }
            Effect::Neon => {
                let c = f.color.unwrap_or(theme.active);
                let flicker = if wobble(wall * 0.5, key) > 0.92 { 0.45 } else { 1.0 };
                color = Rgba::new(lerp(c.r, 1.0, 0.35), lerp(c.g, 1.0, 0.35), lerp(c.b, 1.0, 0.35), a * flicker);
                glow = Some((c.with_alpha(a * flicker), s.size * 0.22));
            }
            Effect::Heart => {
                let beat = ((wall * std::f64::consts::TAU * 1.25).sin().max(0.0)).powi(6) as f32;
                s.size *= 1.0 + 0.1 * beat;
                if f.color.is_none() {
                    color = Rgba::from_u8(255, 77, 109).with_alpha(a);
                }
            }
            Effect::Shake | Effect::Shout => {
                let k = if f.effect == Effect::Shout { 1.3 } else { 1.0 };
                if f.effect == Effect::Shout {
                    s.size *= 1.22;
                }
                s.cx += wobble(wall, key) * s.size * 0.035 * k;
                s.cy += wobble(wall * 1.1, key + 5.0) * s.size * 0.03 * k;
                s.rot += wobble(wall * 0.9, key + 9.0) * 3.0 * k;
            }
            Effect::Whisper => {
                s.size *= 0.86;
                color = color.mul_alpha(0.7);
                s.skew += 0.18;
            }
            Effect::Sway => {
                s.rot += (wall * 2.2 + key as f64).sin() as f32 * 6.0;
                s.cy += (wall * 1.6 + key as f64).sin() as f32 * s.size * 0.06;
            }
            // Drawn letter by letter, or as a whole by `Act::pose`.
            Effect::Spill | Effect::Drip | Effect::Blow | Effect::Crack | Effect::Forget | Effect::Alone | Effect::Turn | Effect::Stunt(_) => {}
        }
        (color, gradient.map(Arc::new), glow)
    }

    /// What the word's own meaning does to it, whatever its style: what it acts out.
    fn feel(&self, s: &mut WordSpec) -> Option<acts::Act> {
        let act = self.act(s.text);
        if let Some(act) = &act {
            act.pose(s, self.ctx);
        }
        // What's being sung is always there to read.
        if s.sing.is_none() {
            s.color = s.color.mul_alpha(self.hushed(s.text));
        }
        act
    }

    /// Word transform: em space (baseline-left origin) → screen.
    fn word_ts(&self, s: &WordSpec, adv: f32, cap: f32) -> Transform {
        let (cx, cy) = (s.cx + self.drift.0, s.cy + self.drift.1);
        Transform::from_translate(cx, cy)
            .pre_translate(0.0, s.pivot_y * s.size)
            .pre_rotate(s.rot)
            .pre_translate(0.0, -s.pivot_y * s.size)
            .pre_concat(Transform::from_row(1.0, s.rise * s.sx.signum(), -s.skew, 1.0, 0.0, 0.0))
            .pre_scale(s.size * s.stretch * s.sx, s.size * s.sy)
            .pre_translate(-adv / 2.0, cap / 2.0)
    }

    pub fn word(&mut self, mut s: WordSpec) {
        if s.color.a <= 0.003 || s.size < 1.0 || s.sx.abs() < 0.01 || s.sy.abs() < 0.01 {
            return;
        }
        let shaped = self.fonts.shape(s.text, s.weight);
        let (adv, cap) = (shaped.advance, shaped.cap);
        let act = self.feel(&mut s);
        let (mut color, mut gradient, mut glow) = self.effect(&mut s, adv, cap);
        if s.glow && glow.is_none() {
            glow = Some((color, s.size * 0.2));
            color = color.lerp(Rgba::new(1.0, 1.0, 1.0, color.a), 0.4);
        }

        let (pad_x, pad_top, pad_bottom): (f32, f32, f32) = match s.deco {
            Deco::Tag => (0.16, 0.2, 0.3),
            Deco::Pill => (0.38, 0.3, 0.38),
            Deco::Card => (0.5, 0.45, 0.55),
            Deco::Stamp => (0.3, 0.28, 0.36),
            _ => (0.0, 0.0, 0.0),
        };
        let icon_room = if s.icon.is_some() { 1.0 } else { 0.0 };
        let half_w = adv * s.stretch * s.sx.abs() / 2.0 + pad_x;
        if s.clamp {
            let (size, cx, cy) = self.fit(
                s.size,
                s.cx,
                s.cy,
                half_w * s.size,
                (half_w + icon_room) * s.size,
                (cap / 2.0 + pad_bottom.max(0.3)) * s.size * s.sy.abs().max(1.0),
            );
            s.size = size;
            s.cx = cx;
            s.cy = cy;
        }
        let ts = self.word_ts(&s, adv, cap);
        let a = s.color.a;

        // Decorations behind the text (in the word's em space).
        let deco_rect = |px: f32, pt: f32, pb: f32| (-px / s.stretch / s.sx.abs().max(0.01), -cap - pt, adv + px / s.stretch / s.sx.abs().max(0.01), pb);
        match s.deco {
            Deco::None | Deco::Underline | Deco::Highlight => {}
            Deco::Tag | Deco::Pill | Deco::Card => {
                let (l, tp, r, bt) = deco_rect(pad_x, pad_top, pad_bottom);
                let radius = match s.deco {
                    Deco::Pill => (bt - tp) / 2.0,
                    Deco::Card => 0.22,
                    _ => 0.03,
                };
                if let Some(path) = round_rect(l, tp, r - l, bt - tp, radius) {
                    let fill = self.ctx.theme.box_fill.mul_alpha(a);
                    let shadow = match s.deco {
                        Deco::Card => Some((self.ctx.theme.shadow.mul_alpha(a), s.size * 0.04, s.size * 0.12)),
                        _ => self.shadow(s.size * 0.6).map(|(c, x, y)| (c.mul_alpha(a), x, y)),
                    };
                    self.push(Item::Shape { path: Arc::new(path), ts, color: fill, shadow, gradient: None, glow: None, stroke: None });
                }
            }
            Deco::Stamp => {
                let (l, tp, r, bt) = deco_rect(pad_x, pad_top, pad_bottom);
                if let Some(path) = round_rect(l, tp, r - l, bt - tp, 0.08) {
                    let c = color.with_alpha(a * s.deco_k);
                    self.push(Item::Shape {
                        path: Arc::new(path),
                        ts,
                        color: Rgba::new(0.0, 0.0, 0.0, 0.0),
                        shadow: None,
                        gradient: None,
                        glow: None,
                        stroke: Some((c, s.size * 0.07)),
                    });
                }
            }
        }
        if s.deco == Deco::Highlight {
            let k = s.sing.unwrap_or(1.0).min(s.deco_k);
            if k > 0.0 {
                if let Some(path) = round_rect(-0.08, -cap * 0.95, (adv + 0.16) * k, cap * 1.25, 0.06) {
                    let ts_h = ts.pre_concat(Transform::from_row(1.0, 0.0, 0.12, 1.0, 0.0, 0.0));
                    self.push(Item::Shape {
                        path: Arc::new(path),
                        ts: ts_h,
                        color: self.ctx.theme.box_fill.mul_alpha(a * 0.9),
                        shadow: None,
                        gradient: None,
                        glow: None,
                        stroke: None,
                    });
                }
            }
        }

        // Motion trail.
        if let Some((gx, gy, n)) = s.ghosts {
            for k in (1..=n).rev() {
                let ts_g = ts.pre_translate(gx * k as f32, gy * k as f32);
                let c = color.mul_alpha(0.32 / k as f32);
                self.push(Item::Text { shaped: shaped.clone(), ts: ts_g, color: c, extrude: None, shadow: None, gradient: None, glow: None, stroke: None });
            }
        }

        // Karaoke: the sung part in full color, the rest dimmed (or hollow).
        let mut stroke = None;
        if s.outline {
            stroke = Some((color, s.size * 0.035));
        }
        let fill_color = color;
        if let (Some(p), None) = (s.sing, &gradient) {
            if p < 0.999 {
                let dim = if s.outline {
                    color.with_alpha(0.0)
                } else {
                    color.lerp(self.ctx.theme.passive, 0.5).mul_alpha(0.26)
                };
                let (lo, hi) = ((p - 0.04).max(0.0), (p + 0.04).min(1.0));
                gradient = Some(Arc::new(Gradient {
                    stops: vec![(0.0, color), (lo, color), (hi, dim), (1.0, dim)],
                    p0: (0.0, 0.0),
                    p1: (adv.max(0.01), 0.0),
                    repeat: false,
                }));
            }
        }

        let extrude = s.extrude.then(|| {
            let d = s.size * 0.05;
            (self.ctx.theme.extrude.mul_alpha(a), d * 0.85, d)
        });
        let boxed = matches!(s.deco, Deco::Tag | Deco::Pill | Deco::Card);
        let shadow = if boxed || extrude.is_some() || glow.is_some() || s.outline {
            None
        } else {
            self.shadow(s.size).map(|(c, x, y)| (c.mul_alpha(a), x, y))
        };
        if s.mirror {
            let ts_m = ts.pre_translate(0.0, 0.1).pre_scale(1.0, -1.0);
            let c = fill_color.mul_alpha(0.22);
            self.push(Item::Text { shaped: shaped.clone(), ts: ts_m, color: c, extrude: None, shadow: None, gradient: None, glow: None, stroke: None });
        }
        let stunt = act.and_then(|a| Some((a.stunt()?, a, adv * s.stretch * s.sx.abs() / 2.0)));
        if let Some((st, act, half)) = &stunt {
            self.stunt_behind(*st, act, &s, *half);
        }
        if let Some(act) = act.filter(acts::Act::parts) {
            self.act_around(&act, &s, adv * s.size);
            let letters = self.fonts.letters(s.text, s.weight);
            let n = letters.glyphs.len();
            for (i, g) in letters.glyphs.iter().enumerate() {
                let Some(path) = g.path.clone() else { continue };
                let (dx, dy) = (adv / 2.0 + g.cx, -cap / 2.0);
                let gradient = gradient.as_ref().map(|k| Arc::new(Gradient { stops: k.stops.clone(), p0: (k.p0.0 - dx, k.p0.1 - dy), p1: (k.p1.0 - dx, k.p1.1 - dy), repeat: k.repeat }));
                self.act_letter(&act, Item::Shape { path, ts: ts.pre_translate(dx, dy), color: fill_color, shadow, gradient, glow, stroke }, i, n, g.cx);
            }
        } else if self.ctx.beat.on && extrude.is_none() && glow.is_none() && stroke.is_none() && !s.mirror {
            // Letter by letter, for each to be as near and as far as the music has it.
            let letters = self.fonts.letters(s.text, s.weight);
            let own = |g: &crate::lyricwall::text::Glyph| g.path.clone().map(|path| (path, adv / 2.0 + g.cx, -cap / 2.0));
            for (path, dx, dy) in letters.glyphs.iter().filter_map(own).filter(|_| shadow.is_some()) {
                self.push(Item::Shape { path, ts: ts.pre_translate(dx, dy), color: fill_color.with_alpha(0.0), shadow, gradient: None, glow: None, stroke: None });
            }
            for (path, dx, dy) in letters.glyphs.iter().filter_map(own) {
                let gradient = gradient.as_ref().map(|k| Arc::new(Gradient { stops: k.stops.clone(), p0: (k.p0.0 - dx, k.p0.1 - dy), p1: (k.p1.0 - dx, k.p1.1 - dy), repeat: k.repeat }));
                self.push(Item::Shape { path, ts: ts.pre_translate(dx, dy), color: fill_color, shadow: None, gradient, glow: None, stroke: None });
            }
        } else {
            self.push(Item::Text { shaped: shaped.clone(), ts, color: fill_color, extrude, shadow, gradient, glow, stroke });
        }
        if let Some((st, act, half)) = &stunt {
            self.stunt_over(*st, act, &s, *half);
        }

        if s.deco == Deco::Underline {
            let k = s.deco_k;
            if k > 0.0 {
                if let Some(path) = round_rect(0.0, 0.14, adv * k, 0.07, 0.035) {
                    self.push(Item::Shape {
                        path: Arc::new(path),
                        ts,
                        color: self.ctx.theme.active.with_alpha(a),
                        shadow: None,
                        gradient: None,
                        glow: None,
                        stroke: None,
                    });
                }
            }
        }

        if let Some(icon) = s.icon {
            self.beside(icon, ts.pre_translate(adv + 0.31 + 0.38 / s.stretch / s.sx.abs().max(0.01), -cap / 2.0), s.stretch * s.sx.abs().max(0.01), a);
        }
    }

    /// Draws a word's icon at `ts`, where things are `wide` times as wide.
    fn beside(&mut self, (icon, pop): (Icon, f32), ts: Transform, wide: f32, alpha: f32) {
        let Some(path) = icons::path(icon) else { return };
        let r = 0.62 * pop;
        let color = self.ctx.theme.passive.with_alpha(alpha * 0.95);
        self.push(Item::Shape { path: Arc::new(path), ts: ts.pre_scale(r / wide, r), color, shadow: None, gradient: None, glow: None, stroke: None });
    }

    /// Paint a word glyph by glyph; `pose(i, n, glyph_cx)` animates each letter.
    pub fn letters(&mut self, mut s: WordSpec, pose: &dyn Fn(usize, usize, f32) -> Pose) {
        if s.color.a <= 0.003 || s.size < 1.0 {
            return;
        }
        let letters = self.fonts.letters(s.text, s.weight);
        let feels = self.feel(&mut s);
        let act = feels.filter(acts::Act::parts);
        if let Some(act) = &act {
            self.act_around(act, &s, letters.advance * s.size);
        }
        let (base_color, gradient, glow) = self.effect(&mut s, letters.advance, letters.cap);
        if s.clamp {
            let half = letters.advance * s.stretch / 2.0 * s.size;
            let (size, cx, cy) = self.fit(s.size, s.cx, s.cy, half, half, letters.cap * s.size);
            s.size = size;
            s.cx = cx;
            s.cy = cy;
        }
        let stunt = feels.and_then(|a| Some((a.stunt()?, a, letters.advance * s.stretch / 2.0)));
        if let Some((st, act, half)) = &stunt {
            self.stunt_behind(*st, act, &s, *half);
        }
        let rainbow = gradient.is_some() && self.fx_of(&s).effect == Effect::Rainbow;
        let (cx, cy) = (s.cx + self.drift.0, s.cy + self.drift.1);
        let word_ts = Transform::from_translate(cx, cy)
            .pre_rotate(s.rot)
            .pre_concat(Transform::from_row(1.0, 0.0, -s.skew, 1.0, 0.0, 0.0))
            .pre_scale(s.size, s.size);
        let n = letters.glyphs.len();
        let chars: Vec<char> = s.text.chars().collect();
        let sung = s.sing.map(|p| p * n as f32);
        for (i, g) in letters.glyphs.iter().enumerate() {
            let p = pose(i, n, g.cx);
            if p.alpha <= 0.003 {
                continue;
            }
            let path = match p.swap {
                Some(c) => {
                    let sw = self.fonts.letters(&c.to_string(), s.weight);
                    match sw.glyphs.first().and_then(|g| g.path.clone()) {
                        Some(path) => path,
                        None => continue,
                    }
                }
                None => match &g.path {
                    Some(path) => path.clone(),
                    None => continue,
                },
            };
            let _ = chars.get(i);
            let (mut c, grad) = if rainbow {
                let hue = (i as f32 / n.max(1) as f32 * 300.0 + self.ctx.wall as f32 * 140.0).rem_euclid(360.0);
                (Hsl::new(hue, 1.0, 0.62).to_rgba().with_alpha(base_color.a), None)
            } else {
                (base_color, gradient.clone())
            };
            if let Some(k) = sung {
                if (i as f32) >= k {
                    c = c.lerp(self.ctx.theme.passive, 0.45).mul_alpha(0.32);
                }
            }
            let ts = word_ts
                .pre_translate(g.cx * s.stretch + p.dx, p.dy)
                .pre_rotate(p.rot)
                .pre_concat(Transform::from_row(1.0, 0.0, -p.lean, 1.0, 0.0, 0.0))
                .pre_scale(p.sx, p.sy);
            let grad = grad.map(|g| {
                Arc::new(Gradient {
                    stops: g.stops.clone(),
                    p0: (g.p0.0 - letters.advance / 2.0, g.p0.1 + letters.cap / 2.0),
                    p1: (g.p1.0 - letters.advance / 2.0, g.p1.1 + letters.cap / 2.0),
                    repeat: g.repeat,
                })
            });
            let shadow = if glow.is_none() && !s.flat {
                self.shadow(s.size).map(|(sc, x, y)| (sc.mul_alpha(c.a * p.alpha), x, y))
            } else {
                None
            };
            let stroke = s.outline.then(|| (c.with_alpha(base_color.a * p.alpha), s.size * 0.035));
            let fill = if s.outline && sung.is_some_and(|k| (i as f32) >= k) { c.with_alpha(0.0) } else { c.mul_alpha(p.alpha) };
            let item = Item::Shape {
                path,
                ts,
                color: fill,
                shadow,
                gradient: grad,
                glow: glow.map(|(gc, w)| (gc.mul_alpha(p.alpha), w)),
                stroke,
            };
            if let Some(act) = &act {
                self.act_letter(act, item, i, n, g.cx);
                continue;
            }
            self.push(item);
        }
        if let Some((st, act, half)) = &stunt {
            self.stunt_over(*st, act, &s, *half);
        }
        if let Some(icon) = s.icon {
            // Past the last letter, and turned as that is.
            let p = pose(n.saturating_sub(1), n, letters.advance / 2.0);
            let ts = word_ts.pre_translate(letters.advance / 2.0 * s.stretch + p.dx + 0.55, p.dy).pre_rotate(p.rot).pre_scale(1.0, p.sy);
            self.beside(icon, ts, 1.0, base_color.a);
        }
    }

    fn lines(&mut self, preset: &Preset, ly: &Lyrics, (first, idx): (usize, usize), seed: u64, exit: f32) {
        let lines = &ly.lines[first..=idx];
        let Some(last) = lines.last() else { return };
        let ls = seed ^ (last.start * 1000.0) as u64;
        let saved = self.group;
        self.group = self.exit_transform(preset, exit).pre_concat(self.glide);
        match preset.layout {
            Layout::Column | Layout::Arc | Layout::Spiral | Layout::Diagonal => self.column(preset, lines, seed, exit),
            Layout::Rows | Layout::Poster | Layout::Vertical => self.rows(preset, last, ls, exit),
            Layout::Focus if last.whole => self.rows(preset, last, ls, exit),
            Layout::Focus => self.focus(preset, last, ls, exit),
            Layout::Sticker => self.sticker(last, ls, exit),
            Layout::Marquee => self.marquee(last, ls, exit),
            Layout::Morph => self.morph(preset, ly, idx, ls, exit),
            Layout::Stars => self.stars(preset, ly, idx, exit),
            Layout::Vinyl => self.vinyl(preset, ly, idx, exit),
            Layout::Duet => self.duet(preset, ly, idx, exit),
            Layout::Solo => self.solo(preset, last, exit),
            Layout::Message => self.message(preset, last, exit),
            Layout::Camera => self.camera(preset, last, ls, exit),
            Layout::Tunnel => self.tunnel(preset, last, ls, exit),
            Layout::Ribbon => self.ribbon(preset, last, ls, exit),
            Layout::Dust => self.dust_words(preset, last, exit),
            Layout::Wide => self.wide(preset, last, exit),
            Layout::Dive => self.dive(preset, last, ls, exit),
            Layout::Warp => self.warp(preset, last, exit),
            Layout::Drum | Layout::Lens | Layout::Trio | Layout::Torque | Layout::Orbit => {
                // With the first word of the next line, if that goes on in the same way.
                let next = ly.lines.get(idx + 1).filter(|n| {
                    let (a, b) = (&self.ctx.story.parts[idx], &self.ctx.story.parts[idx + 1]);
                    a.style.name == b.style.name && a.chorus == b.chorus && n.start - last.sung < CONTINUE_GAP
                });
                let words: Vec<&Word> = lines.iter().flat_map(|l| &l.words).chain(next.and_then(|n| n.words.first())).collect();
                self.round(preset, &words, exit);
            }
        }
        self.group = saved;
    }

    /// Whole-group motion while a line leaves.
    fn exit_transform(&self, preset: &Preset, exit: f32) -> Transform {
        if exit <= 0.0 {
            return Transform::identity();
        }
        if let Some(cut) = self.cut {
            return cut.go(exit, self.ctx.base, self.ctx.anchor);
        }
        let e = ease_in_out(exit);
        let (ax, ay) = self.ctx.anchor;
        let b = self.ctx.base;
        match preset.exit {
            presets::Exit::Up => {
                let k = 1.0 - 0.08 * e;
                Transform::from_translate(ax, ay - e * b * 1.0).pre_scale(k, k).pre_translate(-ax, -ay)
            }
            presets::Exit::Fall => Transform::from_rotate_at(e * 9.0, ax, ay).post_translate(0.0, e * e * b * 1.6),
            presets::Exit::Zoom | presets::Exit::Explode => {
                let k = 1.0 + 0.35 * e;
                Transform::from_translate(ax, ay).pre_scale(k, k).pre_translate(-ax, -ay)
            }
            presets::Exit::Left => Transform::from_translate(-e * b * 2.5, 0.0),
        }
    }

    fn title(&mut self, title: &str, artist: &str, alpha: f32) {
        let base = self.ctx.base;
        let (ax, ay) = self.ctx.anchor;
        let a = alpha * self.opacity();
        let title = crate::lyrics::clean_title(title);
        let mut spec = WordSpec::new(&title, W_HEAVY, base, ax, ay - base * 0.15, self.ctx.theme.active.with_alpha(a));
        spec.icon = Some((Icon::Note, 1.0)).filter(|_| self.ctx.cfg.icons);
        spec.fx = false;
        self.word(spec);
        if !artist.is_empty() {
            let mut spec = WordSpec::new(artist, W_BOLD, base * 0.42, ax, ay + base * 0.72, self.ctx.theme.passive.with_alpha(a * 0.9));
            spec.fx = false;
            self.word(spec);
        }
    }
}

pub(crate) fn round_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

/// A paper-tape shape: a slightly skewed band with softly rounded corners.
pub(crate) fn tape_path(w: f32, h: f32) -> Option<Path> {
    let r = h * 0.16;
    let k = h * 0.1;
    let corners = [(k, 0.0), (w + k * 0.3, -h * 0.03), (w - k * 0.3, h), (0.0, h + h * 0.03)];
    let towards = |a: (f32, f32), b: (f32, f32), d: f32| {
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt().max(1e-3);
        (a.0 + (b.0 - a.0) * d / len, a.1 + (b.1 - a.1) * d / len)
    };
    let mut pb = PathBuilder::new();
    for i in 0..4 {
        let c = corners[i];
        let a = towards(c, corners[(i + 3) % 4], r);
        let b = towards(c, corners[(i + 1) % 4], r);
        if i == 0 {
            pb.move_to(a.0, a.1);
        } else {
            pb.line_to(a.0, a.1);
        }
        pb.quad_to(c.0, c.1, b.0, b.1);
    }
    pb.close();
    pb.finish()
}

pub(crate) fn stroke_fill(p: Path, width: f32) -> Option<Path> {
    let stroke = crate::lyricwall::geom::Stroke { width, line_cap: crate::lyricwall::geom::LineCap::Round, ..Default::default() };
    p.stroke(&stroke, 8.0)
}
