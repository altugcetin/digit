//! The animated lyrics of lyricwall: 71 styles of moving words, mixed for each song, with the
//! effects some words and some songs have of their own. The choreography (`scene`, `fx`, `icons`,
//! `profiles`) is lyricwall's. Digit adds what goes on across a song: words that follow the music
//! (`beat`), a chorus with a style of its own (`scene/story`), words that act out what they say
//! (`scene/acts`), a script for some songs (`script`, `scene/stunts`), styles in which lines turn into each other (`scene/wild`), and a space for it
//! all to sway and turn in (`lean`). GTK draws it: Pango shapes the words (`text`), and the GPU
//! moves, turns, sizes and colors them (`geom`, `render`), in digit's colors.

mod beat;
mod color;
mod config;
mod fx;
mod geom;
#[allow(clippy::needless_update)]
mod icons;
mod lean;
pub mod lrc;
pub mod lyricsfile;
pub mod lyrics;
mod palette;
mod player;
mod profiles;
mod render;
mod script;
// What's lyricwall's (`presets`, `styles` and most of `mod`) is kept as it has it, so that its
// changes can be brought over.
#[allow(clippy::arc_with_non_send_sync, clippy::collapsible_if, clippy::manual_is_multiple_of, clippy::some_filter, clippy::unnecessary_lazy_evaluations)]
mod scene;
#[allow(clippy::arc_with_non_send_sync)]
mod text;

pub use beat::{Beat, Ear};
pub use color::Rgba;
pub use config::StyleCfg;
pub use lean::Lean;
pub use palette::Theme;
pub use player::TrackInfo;

use gtk::{pango, prelude::*};
use lyrics::Lyrics;
use std::sync::Arc;

/// A song and its words.
#[derive(Debug, PartialEq)]
pub struct Song {
    pub track: TrackInfo,
    pub words: Arc<Lyrics>,
    /// How far ahead of what's heard the player says it is, in seconds.
    pub ahead: f64,
}

/// How a frame is drawn.
pub struct Shot {
    /// Where the song is, in seconds.
    pub at: f64,
    /// The time the slow effects go by, in seconds.
    pub wall: f64,
    /// The part of the surface the words keep to.
    pub area: (f32, f32, f32, f32),
    /// The size of a word.
    pub base: f32,
    pub style: StyleCfg,
    pub theme: Theme,
    pub beat: Beat,
    /// Each line stands still, all of it there.
    pub still: bool,
}

/// When the next frame is due.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Due {
    /// At once: something moves.
    pub fast: bool,
    /// In so many seconds otherwise.
    pub wait: f64,
}

/// The song on the stage.
struct Shown {
    song: Arc<Song>,
    /// The styles picked for it, when it has any of its own.
    mix: Vec<String>,
    /// The style that was asked for, and what comes of that for the song.
    style: String,
    story: scene::Story,
}

/// What a song's words are drawn with.
pub struct Stage {
    fonts: text::Fonts,
    song: Option<Shown>,
    items: Vec<scene::Item>,
    area: (f32, f32, f32, f32),
    base: f32,
    masks: render::Masks,
    lean: Lean,
    /// Where the song was in the last frame, and when that was.
    last: Option<(f64, f64)>,
    /// When the song was moved forth (1) or back (-1).
    thrown: Option<(f64, f32)>,
}

impl Stage {
    pub fn new(context: pango::Context) -> Self {
        Self { fonts: text::Fonts::new(context, String::new()), song: None, items: Vec::new(), area: (0.0, 0.0, 0.0, 0.0), base: 1.0, masks: render::Masks::default(), lean: Lean::default(), last: None, thrown: None }
    }

    /// Sets the font families, the first there is counting, separated by commas.
    pub fn set_families(&mut self, families: &str) {
        if self.fonts.families != families {
            self.fonts.set_families(families);
        }
    }

    /// Places the words of `song` as `shot` has it.
    pub fn place(&mut self, song: &Arc<Song>, shot: Shot) -> Due {
        let mut style = shot.style;
        if self.song.as_ref().is_none_or(|s| !Arc::ptr_eq(&s.song, song) || s.style != style.style) {
            // A song or an album some styles were picked for.
            let mix = profiles::profile_for(&song.track).map(|p| p.styles).unwrap_or_default();
            style.mix.clone_from(&mix);
            style.script = script::script_for(&song.track);
            let story = scene::Story::new(&song.words, &style, scene::seed(&song.track));
            (self.last, self.thrown) = (None, None);
            self.song = Some(Shown { song: song.clone(), mix, style: style.style.clone(), story });
        }
        let Some(shown) = &self.song else { return Due::default() };
        style.mix.clone_from(&shown.mix);
        let at = if shot.still { settled(&song.words, shot.at) } else { shot.at };
        let (_, _, w, h) = shot.area;
        (self.area, self.base) = (shot.area, shot.base);
        let ctx = scene::Ctx {
            t: at + if shot.still { 0.0 } else { scene::LEAD },
            t_sing: at,
            wall: shot.wall,
            w,
            h,
            anchor: (w / 2.0, h / 2.0),
            base: shot.base,
            theme: &shot.theme,
            cfg: &style,
            show_title: true,
            story: &shown.story,
            beat: if shot.still { Beat::default() } else { shot.beat },
            moves: !shot.still,
        };
        let snap = player::Snapshot { track: Some(song.track.clone()), lyrics: Some(shown.story.lines.clone()) };
        let timing = scene::build(&snap, &ctx, &mut self.fonts, &mut self.items);
        let mut lean = Lean::default();
        if !shot.still {
            lean = scene::lean(&shown.story.lines, &shown.story, ctx.t, shot.beat);
            let moved = self.last.replace((at, shot.wall)).map_or(0.0, |(a, wall)| at - a - (shot.wall - wall));
            if moved.abs() > 1.5 {
                self.thrown = Some((shot.wall, moved.signum() as f32));
            }
            if let Some((when, side)) = self.thrown.filter(|t| (0.0..2.0).contains(&(shot.wall - t.0))) {
                lean = lean.and(Lean::thrown(side, (shot.wall - when) as f32), 1.0);
            }
        }
        let leans = std::mem::replace(&mut self.lean, lean) != lean;
        let wait: f64 = if timing.visible && style.drift { 1.0 / 15.0 } else { 0.2 };
        Due { fast: (timing.fast || leans) && !shot.still, wait: timing.next_event.filter(|_| !shot.still).map_or(wait, |n| wait.min(n)).max(0.016) }
    }

    /// Draws the words where they were last placed, as far `away` as that, for a screen with
    /// `scale` pixels to a point.
    pub fn draw(&mut self, s: &gtk::Snapshot, away: Lean, scale: f64) {
        s.save();
        let (x, y, w, h) = self.area;
        s.translate(&gtk::graphene::Point::new(x, y));
        let view = lean::View::new(self.lean.and(away, 1.0), (w, h), self.base);
        self.items.iter().for_each(|item| self.masks.draw(s, item, view.as_ref(), scale as f32));
        self.masks.sweep();
        s.restore();
    }

    /// Lets go of the song.
    pub fn clear(&mut self) {
        self.song = None;
        self.items.clear();
        self.masks = render::Masks::default();
    }
}

/// The time at which the line of `at` has all its words out and still, or is gone.
fn settled(words: &Lyrics, at: f64) -> f64 {
    let Some(i) = words.line_index_at(at) else { return at };
    let line = &words.lines[i];
    if at < line.end {
        return line.end - 0.001;
    }
    let next = words.lines.get(i + 1).map_or(f64::INFINITY, |n| n.start - 0.001);
    at.max((line.end + 1.0).min(next))
}
