//! The style catalogue. A preset is a combination of a layout engine, a word
//! entrance, a per-letter animation, a decoration and an exit.

use crate::lyricwall::config::StyleCfg;
use crate::lyricwall::lyrics::Line;
use crate::lyricwall::text::{W_BLACK, W_BOLD, W_HEAVY, W_LIGHT, W_REGULAR};

use super::{Deco, mix64, rand01};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Vertical column; words flow up continuously.
    Column,
    /// Words ride the top of a turning wheel.
    Arc,
    /// Newest word in the middle, older ones spiral out.
    Spiral,
    /// Staircase going up and left.
    Diagonal,
    /// The line wrapped into centered rows.
    Rows,
    /// Justified rows, each scaled to the full width (kinetic poster).
    Poster,
    /// Each word written top to bottom.
    Vertical,
    /// One big word at a time.
    Focus,
    Sticker,
    Marquee,
    // These are drawn in `wild.rs`.
    /// The letters of a line fly off to make the next one.
    Morph,
    /// Words drawn out of stars, under the sky of those before.
    Stars,
    /// The lines run in the grooves of a record.
    Vinyl,
    /// Two voices, each from its side.
    Duet,
    /// A single word, dropped on the empty screen.
    Solo,
    /// Typed into a chat bubble, sent and seen (`chat.rs`).
    Message,
    // These are drawn in `moves.rs`.
    /// A camera goes from word to word along a wall.
    Camera,
    /// The words come from far away and go by.
    Tunnel,
    /// The line is carried off to the left, up and down waves.
    Ribbon,
    /// Dust gathers to make each word.
    Dust,
    // These are drawn in `wheel.rs`.
    /// The words come round on a drum, bent to it.
    Drum,
    /// They go by behind a lens.
    Lens,
    /// The word with a small one before and after it, some on labels.
    Trio,
    /// They turn round a pole on their way down.
    Torque,
    /// They swing by along a circle.
    Orbit,
    /// A word or two as wide as the screen.
    Wide,
    // These are drawn in `cuts.rs`.
    /// Each word is in a letter of the one before.
    Dive,
    /// Each is pulled out into a streak, and the next one comes out of it.
    Warp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enter {
    Rise,
    Fade,
    Drop,
    ZoomBig,
    ZoomSmall,
    SlideLeft,
    SlideRight,
    SlideAlt,
    Spin,
    Flip,
    Elastic,
    Bounce,
    Stamp,
    Swing,
    Curtain,
    Skew,
    Neon,
    Glitch,
    Punch,
    Ticker,
    /// Camera-flash burst behind the word.
    Flash,
    /// Colorful rings shooting out behind the word.
    Burst,
    /// Two-beat heart pulse.
    Heartbeat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Letter {
    None,
    Drop,
    Rise,
    Rain,
    Typewriter,
    Scramble,
    Assemble,
    Spin,
    Accordion,
    Wave,
    Jelly,
    Ripple,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Center,
    Left,
    Zigzag,
    /// Alternating sides per line, like a chat.
    Chat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Up,
    Fall,
    Zoom,
    Explode,
    Left,
}

/// Slot table of a column: (scale, alpha) for slots -1..=5 and spacing.
#[derive(Debug)]
pub struct StackParams {
    pub w_passive: u16,
    pub size: f32,
    pub slots: [(f32, f32); 7],
    pub leading: f32,
    pub max_slot: f32,
    pub jitter: f32,
    pub box_prob: f32,
    pub preview: f64,
    /// Push the active word below the anchor (in sizes) so the stack centers.
    pub drop: f32,
}

impl StackParams {
    pub fn sample(&self, s: f32) -> (f32, f32) {
        let s = s.clamp(-1.0, 5.0);
        let i = (s.floor() as i32 + 1).clamp(0, 6) as usize;
        let j = (i + 1).min(6);
        let f = s - s.floor();
        let (a, b) = (self.slots[i], self.slots[j]);
        (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f)
    }
}

pub const STACK: StackParams = StackParams {
    w_passive: W_BOLD,
    size: 1.0,
    slots: [(1.9, 0.0), (1.0, 1.0), (0.66, 0.9), (0.6, 0.75), (0.56, 0.45), (0.52, 0.0), (0.5, 0.0)],
    leading: 1.0,
    max_slot: 3.0,
    jitter: 0.0,
    box_prob: 0.0,
    preview: 0.0,
    drop: 0.55,
};

pub const THIN: StackParams = StackParams {
    w_passive: W_LIGHT,
    size: 1.75,
    slots: [(0.3, 0.85), (1.0, 0.92), (0.92, 0.82), (0.35, 0.0), (0.3, 0.0), (0.3, 0.0), (0.3, 0.0)],
    leading: 0.74,
    max_slot: 1.0,
    jitter: 0.0,
    box_prob: 0.0,
    preview: 0.2,
    drop: 0.15,
};

pub const ROCK: StackParams = StackParams {
    w_passive: W_REGULAR,
    size: 1.6,
    slots: [(0.32, 0.9), (1.0, 1.0), (0.94, 0.95), (0.4, 0.0), (0.3, 0.0), (0.3, 0.0), (0.3, 0.0)],
    leading: 0.8,
    max_slot: 1.0,
    jitter: 0.0,
    box_prob: 0.0,
    preview: 0.2,
    drop: 0.2,
};

pub const SCATTER: StackParams = StackParams {
    w_passive: W_BOLD,
    size: 1.12,
    slots: [(2.3, 0.0), (1.0, 1.0), (0.8, 0.95), (0.72, 0.9), (0.66, 0.85), (0.6, 0.65), (0.56, 0.0)],
    leading: 1.08,
    max_slot: 4.0,
    jitter: 1.9,
    box_prob: 0.28,
    preview: 0.0,
    drop: 1.1,
};

pub const CARDS: StackParams = StackParams {
    w_passive: W_HEAVY,
    size: 0.9,
    slots: [(1.8, 0.0), (1.0, 1.0), (0.9, 0.95), (0.82, 0.9), (0.76, 0.6), (0.7, 0.0), (0.7, 0.0)],
    leading: 1.35,
    max_slot: 3.0,
    jitter: 0.5,
    box_prob: 0.0,
    preview: 0.0,
    drop: 0.9,
};

pub const BUBBLES: StackParams = StackParams {
    w_passive: W_BOLD,
    size: 0.68,
    slots: [(0.9, 0.0), (1.0, 1.0), (1.0, 0.95), (1.0, 0.9), (1.0, 0.75), (1.0, 0.0), (1.0, 0.0)],
    leading: 1.7,
    max_slot: 4.0,
    jitter: 0.0,
    box_prob: 0.0,
    preview: 0.0,
    drop: 1.6,
};

pub const FLUSH: StackParams = StackParams {
    w_passive: W_HEAVY,
    size: 1.0,
    slots: [(1.15, 0.0), (1.0, 1.0), (0.8, 0.9), (0.7, 0.75), (0.62, 0.45), (0.55, 0.0), (0.5, 0.0)],
    leading: 1.0,
    max_slot: 3.0,
    jitter: 0.0,
    box_prob: 0.0,
    preview: 0.0,
    drop: 0.6,
};

pub const PATH: StackParams = StackParams {
    w_passive: W_BOLD,
    size: 1.0,
    slots: [(1.3, 0.0), (1.0, 1.0), (0.78, 0.9), (0.64, 0.75), (0.56, 0.5), (0.5, 0.0), (0.5, 0.0)],
    leading: 1.0,
    max_slot: 4.0,
    jitter: 0.0,
    box_prob: 0.0,
    preview: 0.0,
    drop: 0.0,
};

#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub name: &'static str,
    pub layout: Layout,
    pub col: &'static StackParams,
    pub enter: Enter,
    pub letter: Letter,
    pub deco: Deco,
    pub weight: u16,
    pub size: f32,
    /// Whole block rocks left/right on every word (degrees).
    pub rock: f32,
    /// Per-word tilt (degrees, random or alternating by layout).
    pub tilt: f32,
    pub align: Align,
    /// Small context of the previous words (focus layouts).
    pub caption: bool,
    pub mirror: bool,
    pub outline: bool,
    pub ghosts: bool,
    pub extrude: bool,
    pub glow: bool,
    pub exit: Exit,
    /// Can be a song's main preset (flows across lines).
    pub main: bool,
    pub min_words: usize,
    pub max_words: usize,
    /// Only for lines sung slower than this many words per second.
    pub max_pace: f64,
    /// Signature animation: used by song/album profiles or when chosen
    /// explicitly, never by the general `auto` mix.
    pub signature: bool,
}

impl Preset {
    const fn new(name: &'static str, layout: Layout) -> Preset {
        Preset {
            name,
            layout,
            col: &STACK,
            enter: Enter::Rise,
            letter: Letter::None,
            deco: Deco::None,
            weight: W_HEAVY,
            size: 1.0,
            rock: 0.0,
            tilt: 0.0,
            align: Align::Center,
            caption: false,
            mirror: false,
            outline: false,
            ghosts: false,
            extrude: false,
            glow: false,
            exit: Exit::Up,
            main: false,
            min_words: 1,
            max_words: 99,
            max_pace: 99.0,
            signature: false,
        }
    }
    const fn signature(mut self) -> Self {
        self.signature = true;
        self
    }
    const fn col(mut self, c: &'static StackParams) -> Self {
        self.col = c;
        self
    }
    const fn enter(mut self, e: Enter) -> Self {
        self.enter = e;
        self
    }
    const fn letter(mut self, l: Letter) -> Self {
        self.letter = l;
        self
    }
    const fn deco(mut self, d: Deco) -> Self {
        self.deco = d;
        self
    }
    const fn weight(mut self, w: u16) -> Self {
        self.weight = w;
        self
    }
    const fn size(mut self, s: f32) -> Self {
        self.size = s;
        self
    }
    const fn rock(mut self, r: f32) -> Self {
        self.rock = r;
        self
    }
    const fn tilt(mut self, t: f32) -> Self {
        self.tilt = t;
        self
    }
    const fn align(mut self, a: Align) -> Self {
        self.align = a;
        self
    }
    const fn caption(mut self) -> Self {
        self.caption = true;
        self
    }
    const fn mirror(mut self) -> Self {
        self.mirror = true;
        self
    }
    const fn outline(mut self) -> Self {
        self.outline = true;
        self
    }
    const fn ghosts(mut self) -> Self {
        self.ghosts = true;
        self
    }
    const fn extrude(mut self) -> Self {
        self.extrude = true;
        self
    }
    const fn glow(mut self) -> Self {
        self.glow = true;
        self
    }
    const fn exit(mut self, e: Exit) -> Self {
        self.exit = e;
        self
    }
    const fn main(mut self) -> Self {
        self.main = true;
        self
    }
    const fn words(mut self, min: usize, max: usize) -> Self {
        self.min_words = min;
        self.max_words = max;
        self
    }
    const fn slow(mut self, pace: f64) -> Self {
        self.max_pace = pace;
        self
    }

    /// Consecutive lines with this preset continue one column.
    pub fn flows(&self) -> bool {
        matches!(self.layout, Layout::Column | Layout::Arc | Layout::Spiral | Layout::Diagonal)
    }

    /// Animates even when no word is entering.
    pub fn always_moving(&self) -> bool {
        self.rock != 0.0
            || self.glow
            || matches!(self.layout, Layout::Spiral | Layout::Vinyl | Layout::Camera | Layout::Tunnel | Layout::Ribbon | Layout::Dust | Layout::Wide | Layout::Dive | Layout::Warp)
            || self.rolls()
            || matches!(self.letter, Letter::Wave | Letter::Jelly | Letter::Ripple | Letter::Typewriter | Letter::Scramble)
            || matches!(self.enter, Enter::Swing | Enter::Neon | Enter::Glitch | Enter::Heartbeat)
    }

    /// The words come round one after the other, those of consecutive lines too.
    pub fn rolls(&self) -> bool {
        matches!(self.layout, Layout::Drum | Layout::Lens | Layout::Trio | Layout::Torque | Layout::Orbit)
    }

    /// Consecutive lines turn into each other, and are drawn by the one that's on.
    pub fn runs(&self) -> bool {
        matches!(self.layout, Layout::Morph | Layout::Stars | Layout::Vinyl | Layout::Duet)
    }

    /// Shows all of a line at once, for those whose words have no times of their own. The others
    /// go from word to word.
    pub fn whole(&self) -> bool {
        match self.layout {
            Layout::Rows => self.deco == Deco::None && self.letter != Letter::Typewriter,
            Layout::Poster | Layout::Vertical | Layout::Morph | Layout::Stars | Layout::Duet => true,
            // Each word comes in as the one would.
            Layout::Focus => self.deco == Deco::None && self.letter == Letter::None && !matches!(self.enter, Enter::Punch | Enter::Glitch | Enter::Flash | Enter::Burst),
            _ => false,
        }
    }

    /// Leaves all of a line standing on the screen. Where it's known when each word is sung, the
    /// line comes a few words at a time instead (`story::pieces`).
    pub fn stands(&self) -> bool {
        matches!(self.layout, Layout::Rows | Layout::Poster | Layout::Vertical | Layout::Morph | Layout::Stars | Layout::Duet | Layout::Wide)
    }

    /// The line itself is on the move while it's sung.
    pub fn travels(&self) -> bool {
        self.rolls() || matches!(self.layout, Layout::Marquee | Layout::Camera | Layout::Tunnel | Layout::Ribbon | Layout::Wide | Layout::Dive | Layout::Warp)
    }

    /// Strong enough to be kept for a chorus.
    pub fn loud(&self) -> bool {
        LOUD.contains(&self.name)
    }

    pub fn suits(&self, line: &Line) -> bool {
        self.fits(line, pace(line))
    }

    fn fits(&self, line: &Line, pace: f64) -> bool {
        let n = line.words.len();
        // One word at a time or all of them in rows isn't as many.
        let most = match line.whole {
            true if self.layout == Layout::Focus => 10,
            // In pieces it's never too many, nor one by one while each has its time.
            false if self.stands() || (self.layout == Layout::Focus && pace < 3.2) => usize::MAX,
            _ => self.max_words,
        };
        let least = if !line.whole && self.stands() { 1 } else { self.min_words };
        n >= least && n <= most && pace <= self.max_pace && (!line.whole || self.whole())
    }
}

/// The styles kept for the chorus, in songs that have one.
const LOUD: &[&str] = &[
    "scatter", "sticker", "punch", "glitch", "rock", "cards", "skew", "spin", "arc", "spin-letters", "jelly", "outline", "poster", "assemble", "explode",
    "zoom", "flip", "elastic", "bounce", "stamp", "neon", "echo", "flash", "rings", "tunnel", "torque", "orbit", "wide", "warp",
];

use Layout as L;

pub static PRESETS: &[Preset] = &[
    // --- from the reference videos ---
    Preset::new("stack", L::Column).main(),
    Preset::new("thin", L::Column).col(&THIN).enter(Enter::ZoomSmall).weight(W_LIGHT).main(),
    Preset::new("scatter", L::Column).col(&SCATTER).enter(Enter::ZoomBig).main(),
    Preset::new("sticker", L::Sticker).words(1, 6).slow(3.2),
    Preset::new("marquee", L::Marquee).exit(Exit::Left).words(3, 99),
    Preset::new("letters", L::Rows).letter(Letter::Drop).words(1, 9),
    Preset::new("wave", L::Rows).letter(Letter::Wave).words(1, 8),
    Preset::new("punch", L::Focus).enter(Enter::Punch).weight(W_BLACK).extrude().exit(Exit::Zoom).words(1, 6),
    Preset::new("glitch", L::Focus).enter(Enter::Glitch).weight(W_BLACK).caption().words(1, 7),
    // --- rocking & tilting columns ---
    Preset::new("rock", L::Column).col(&ROCK).enter(Enter::ZoomSmall).weight(W_REGULAR).rock(7.0).main(),
    Preset::new("sway", L::Column).rock(4.0).main(),
    Preset::new("zigzag", L::Column).enter(Enter::SlideAlt).align(Align::Zigzag).tilt(6.0).main(),
    Preset::new("cards", L::Column).col(&CARDS).enter(Enter::ZoomBig).deco(Deco::Card).tilt(7.0).main(),
    Preset::new("bubbles", L::Column).col(&BUBBLES).enter(Enter::Rise).weight(W_BOLD).deco(Deco::Pill).align(Align::Chat).main(),
    Preset::new("flush", L::Column).col(&FLUSH).enter(Enter::SlideLeft).align(Align::Left).exit(Exit::Left).main(),
    Preset::new("skew", L::Column).col(&FLUSH).enter(Enter::Skew).weight(W_BLACK).align(Align::Left).main(),
    Preset::new("spin", L::Column).enter(Enter::Spin).main(),
    Preset::new("ghost", L::Column).enter(Enter::Rise).ghosts().main(),
    Preset::new("fall", L::Column).enter(Enter::Drop).weight(W_BOLD).main(),
    // --- paths ---
    Preset::new("arc", L::Arc).col(&PATH).enter(Enter::ZoomSmall).main(),
    Preset::new("spiral", L::Spiral).col(&PATH).enter(Enter::ZoomSmall).words(1, 10),
    Preset::new("diagonal", L::Diagonal).col(&PATH).enter(Enter::SlideRight).tilt(-10.0).main(),
    // --- rows ---
    Preset::new("typewriter", L::Rows).letter(Letter::Typewriter).weight(W_BOLD).words(1, 10),
    Preset::new("decode", L::Rows).letter(Letter::Scramble).words(1, 9),
    Preset::new("rain", L::Rows).letter(Letter::Rain).exit(Exit::Fall).words(1, 9),
    Preset::new("rise", L::Rows).letter(Letter::Rise).words(1, 9),
    Preset::new("spin-letters", L::Rows).letter(Letter::Spin).words(1, 8),
    Preset::new("jelly", L::Rows).letter(Letter::Jelly).words(1, 8),
    Preset::new("ripple", L::Rows).letter(Letter::Ripple).words(1, 8),
    Preset::new("highlight", L::Rows).deco(Deco::Highlight).words(1, 9),
    Preset::new("underline", L::Rows).deco(Deco::Underline).weight(W_BOLD).words(1, 9),
    Preset::new("outline", L::Rows).outline().weight(W_BLACK).words(1, 8),
    Preset::new("poster", L::Poster).enter(Enter::ZoomSmall).weight(W_BLACK).words(2, 10),
    Preset::new("vertical", L::Vertical).letter(Letter::Drop).words(1, 5).slow(3.0),
    // --- one word at a time ---
    Preset::new("assemble", L::Focus).letter(Letter::Assemble).weight(W_BLACK).caption().exit(Exit::Explode).words(1, 6),
    Preset::new("explode", L::Focus).enter(Enter::ZoomBig).weight(W_BLACK).exit(Exit::Explode).words(1, 6),
    Preset::new("accordion", L::Focus).letter(Letter::Accordion).caption().words(1, 6),
    Preset::new("cinema", L::Focus).enter(Enter::ZoomBig).weight(W_LIGHT).size(0.85).caption().exit(Exit::Zoom).words(1, 7),
    Preset::new("zoom", L::Focus).enter(Enter::ZoomSmall).weight(W_BLACK).exit(Exit::Zoom).words(1, 6),
    Preset::new("flip", L::Focus).enter(Enter::Flip).deco(Deco::Card).size(0.75).words(1, 6),
    Preset::new("elastic", L::Focus).enter(Enter::Elastic).weight(W_BLACK).exit(Exit::Zoom).words(1, 6),
    Preset::new("bounce", L::Focus).enter(Enter::Bounce).weight(W_BLACK).mirror().exit(Exit::Fall).words(1, 6),
    Preset::new("stamp", L::Focus).enter(Enter::Stamp).weight(W_BLACK).deco(Deco::Stamp).size(0.8).words(1, 6),
    Preset::new("pendulum", L::Focus).enter(Enter::Swing).deco(Deco::Tag).size(0.7).words(1, 6).slow(3.5),
    Preset::new("curtain", L::Focus).enter(Enter::Curtain).caption().words(1, 7),
    Preset::new("neon", L::Focus).enter(Enter::Neon).weight(W_BOLD).glow().caption().size(0.85).words(1, 7),
    Preset::new("echo", L::Focus).enter(Enter::ZoomSmall).weight(W_BLACK).ghosts().exit(Exit::Zoom).words(1, 6),
    Preset::new("mirror", L::Focus).enter(Enter::Rise).mirror().caption().size(0.85).words(1, 7),
    Preset::new("calm", L::Focus).enter(Enter::Fade).weight(W_LIGHT).caption().size(0.8).words(1, 8),
    // --- signature animations for song/album profiles ---
    Preset::new("flash", L::Focus).enter(Enter::Flash).weight(W_BLACK).exit(Exit::Zoom).words(1, 7).signature(),
    Preset::new("rings", L::Focus).enter(Enter::Burst).weight(W_BLACK).exit(Exit::Zoom).words(1, 7),
    Preset::new("heartbeat", L::Focus).enter(Enter::Heartbeat).weight(W_HEAVY).caption().words(1, 8).signature(),
    Preset::new("ticker", L::Focus).enter(Enter::Ticker).deco(Deco::Card).size(0.7).words(1, 8),
    // --- digit's own: lines that turn into each other, and what a song's story asks for ---
    Preset::new("morph", L::Morph).words(1, 11).slow(4.5),
    Preset::new("constellation", L::Stars).weight(W_REGULAR).words(1, 9).slow(3.5),
    Preset::new("vinyl", L::Vinyl).weight(W_BOLD).words(2, 12).slow(4.5),
    Preset::new("duet", L::Duet).signature(),
    Preset::new("solo", L::Solo).weight(W_BLACK).exit(Exit::Zoom).signature(),
    Preset::new("message", L::Message).weight(W_BOLD).signature(),
    // --- and those where the line is on the move ---
    Preset::new("camera", L::Camera).weight(W_BLACK).exit(Exit::Zoom).words(2, 99).slow(5.5),
    Preset::new("tunnel", L::Tunnel).weight(W_BLACK).exit(Exit::Zoom).words(2, 99).slow(4.2),
    Preset::new("ribbon", L::Ribbon).exit(Exit::Left).words(2, 99),
    Preset::new("dust", L::Dust).weight(W_BLACK).slow(2.8),
    Preset::new("drum", L::Drum).weight(W_BLACK).slow(5.5),
    Preset::new("lens", L::Lens).weight(W_BLACK).exit(Exit::Zoom).slow(4.5),
    Preset::new("trio", L::Trio).weight(W_BLACK).slow(4.8),
    Preset::new("torque", L::Torque).weight(W_BLACK).slow(5.0),
    Preset::new("orbit", L::Orbit).weight(W_BLACK).exit(Exit::Zoom).slow(3.2),
    Preset::new("wide", L::Wide).weight(W_BLACK).exit(Exit::Left).slow(5.5),
    Preset::new("dive", L::Dive).weight(W_BLACK).exit(Exit::Zoom).words(2, 99).slow(4.4),
    Preset::new("warp", L::Warp).weight(W_BLACK).exit(Exit::Zoom).words(2, 99).slow(4.4),
];

#[cfg(test)]
pub fn preset_names() -> Vec<&'static str> {
    PRESETS.iter().map(|p| p.name).collect()
}

pub fn by_name(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}

/// Words per second of a line (how fast it is sung).
fn pace(line: &Line) -> f64 {
    let span = (line.sung - line.start).max(0.3);
    line.words.len() as f64 / span
}

/// The preset called `name`, or the first there is.
pub fn named(name: &str) -> Preset {
    *by_name(name).unwrap_or(&PRESETS[0])
}

/// The presets `auto` picks a line's from.
pub fn pool(cfg: &StyleCfg) -> Vec<&'static Preset> {
    let pool: Vec<&Preset> = if cfg.mix.is_empty() {
        PRESETS.iter().filter(|p| !p.signature && !p.runs()).collect()
    } else {
        cfg.mix.iter().filter_map(|n| by_name(n)).filter(|p| !p.runs()).collect()
    };
    if pool.is_empty() { vec![&PRESETS[0]] } else { pool }
}

/// Those it gives to several lines in a row.
pub fn runs(cfg: &StyleCfg) -> impl Iterator<Item = &'static Preset> {
    PRESETS.iter().filter(|p| p.runs() && if cfg.mix.is_empty() { !p.signature } else { cfg.mix.iter().any(|n| n.eq_ignore_ascii_case(p.name)) })
}

/// The preset for `line`, the song's `idx`th, out of `pool`: one main (flowing) preset per song
/// and fitting accent presets for the other lines.
pub fn pick(pool: &[&'static Preset], line: &Line, idx: usize, seed: u64) -> Preset {
    let mains: Vec<&&Preset> = pool.iter().filter(|p| p.main).collect();
    let main = if mains.is_empty() { pool[0] } else { mains[(mix64(seed) % mains.len() as u64) as usize] };
    let p = pace(line);
    if line.whole {
        let any = PRESETS.iter().filter(|p| !p.signature && !p.runs() && !p.loud());
        let fit = |all: Vec<&'static Preset>| -> Vec<&'static Preset> { all.into_iter().filter(|pr| pr.fits(line, p)).collect() };
        let mut fits = fit(pool.to_vec());
        if fits.is_empty() {
            fits = fit(any.collect());
        }
        return if fits.is_empty() { named("rise") } else { *fits[(mix64(seed ^ (idx as u64).wrapping_mul(0x9E3779B1)) % fits.len() as u64) as usize] };
    }
    // A few lines in a row have one that's on the move, also in songs some styles were picked for,
    // and now and then there's something else.
    let block = (idx / 3) as u64;
    let what = rand01(seed, block + 4242);
    if what < 0.12 {
        return *main;
    }
    let loud = pool.iter().all(|p| p.loud());
    let moving: Vec<&Preset> = PRESETS.iter().filter(|pr| pr.travels() && loud == pr.loud()).collect();
    let from = mix64(seed ^ 0x51ED) as usize % moving.len() + block as usize;
    if let Some(pr) = (0..moving.len()).map(|k| moving[(from + k) % moving.len()]).find(|pr| what < 0.82 && pr.fits(line, p)) {
        return *pr;
    }
    let eligible: Vec<&&Preset> = pool.iter().filter(|pr| !pr.main && pr.fits(line, p)).collect();
    if eligible.is_empty() {
        return *main;
    }
    **eligible[(mix64(seed ^ (idx as u64).wrapping_mul(0x9E3779B1)) % eligible.len() as u64) as usize]
}
