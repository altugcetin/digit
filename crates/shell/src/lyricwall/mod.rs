//! The animated lyrics of lyricwall: 53 styles of moving words, mixed for each song, with the
//! effects some words and some songs have of their own. The choreography (`scene`, `fx`, `icons`,
//! `profiles`) is lyricwall's. Here GTK draws it: Pango shapes the words (`text`), and the
//! GPU moves, turns, sizes and colors them (`geom`, `render`), in digit's colors.

mod color;
mod config;
mod fx;
mod geom;
#[allow(clippy::needless_update)]
mod icons;
pub mod lrc;
pub mod lyrics;
mod palette;
mod player;
mod profiles;
mod render;
// Kept as lyricwall has it, so that its changes can be brought over as they are.
#[allow(clippy::arc_with_non_send_sync, clippy::collapsible_if, clippy::manual_is_multiple_of, clippy::some_filter, clippy::unnecessary_lazy_evaluations)]
mod scene;
#[allow(clippy::arc_with_non_send_sync)]
mod text;

pub use color::Rgba;
pub use config::StyleCfg;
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

/// What a song's words are drawn with.
pub struct Stage {
    fonts: text::Fonts,
    song: Option<(Arc<Song>, Vec<String>)>,
    items: Vec<scene::Item>,
    area: (f32, f32),
    masks: render::Masks,
}

impl Stage {
    pub fn new(context: pango::Context) -> Self {
        Self { fonts: text::Fonts::new(context, String::new()), song: None, items: Vec::new(), area: (0.0, 0.0), masks: render::Masks::default() }
    }

    /// Sets the font families, the first there is counting, separated by commas.
    pub fn set_families(&mut self, families: &str) {
        if self.fonts.families != families {
            self.fonts.set_families(families);
        }
    }

    /// Places the words of `song` as `shot` has it.
    pub fn place(&mut self, song: &Arc<Song>, shot: Shot) -> Due {
        // A song or an album some styles were picked for.
        if self.song.as_ref().is_none_or(|(s, _)| !Arc::ptr_eq(s, song)) {
            let mix = profiles::profile_for(&song.track).map(|p| p.styles).unwrap_or_default();
            self.song = Some((song.clone(), mix));
        }
        let mut style = shot.style;
        style.mix = self.song.as_ref().map(|(_, mix)| mix.clone()).unwrap_or_default();
        let at = if shot.still { settled(&song.words, shot.at) } else { shot.at };
        let (x, y, w, h) = shot.area;
        self.area = (x, y);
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
        };
        let snap = player::Snapshot { track: Some(song.track.clone()), lyrics: Some(song.words.clone()) };
        let timing = scene::build(&snap, &ctx, &mut self.fonts, &mut self.items);
        let wait: f64 = if timing.visible && style.drift { 1.0 / 15.0 } else { 0.2 };
        Due { fast: timing.fast && !shot.still, wait: timing.next_event.filter(|_| !shot.still).map_or(wait, |n| wait.min(n)).max(0.016) }
    }

    /// Draws the words where they were last placed, for a screen with `scale` pixels to a point.
    pub fn draw(&mut self, s: &gtk::Snapshot, scale: f64) {
        s.save();
        s.translate(&gtk::graphene::Point::new(self.area.0, self.area.1));
        self.items.iter().for_each(|item| self.masks.draw(s, item, scale as f32));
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
