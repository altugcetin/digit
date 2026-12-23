//! Words as outlines, laid out by Pango.
//!
//! Text is shaped once per (word, weight) into a path measured in em units
//! (font size 1.0, baseline at y = 0, y pointing down) and cached; animation
//! then only changes the transform, so scaling and rotating stay crisp.

use super::geom::{Path, UNIT};
use super::scene::StarLetter;
use gtk::pango;
use std::collections::HashMap;
use std::sync::Arc;

pub const W_LIGHT: u16 = 300;
pub const W_REGULAR: u16 = 400;
pub const W_BOLD: u16 = 700;
pub const W_HEAVY: u16 = 800;
pub const W_BLACK: u16 = 900;

/// A shaped word in em units.
#[derive(Debug)]
pub struct Shaped {
    pub path: Option<Path>,
    pub advance: f32,
    /// Cap height (positive, em units) used to center words optically.
    pub cap: f32,
}

/// One glyph of a word, centered on its own cap-height box (em units).
#[derive(Debug)]
pub struct Glyph {
    pub path: Option<Arc<Path>>,
    /// Center of the glyph relative to the word's center.
    pub cx: f32,
}

/// A word split into individually animatable glyphs.
#[derive(Debug)]
pub struct Letters {
    pub glyphs: Vec<Glyph>,
    pub advance: f32,
    pub cap: f32,
}

pub struct Fonts {
    context: pango::Context,
    pub families: String,
    caps: HashMap<u16, f32>,
    /// By the text, the weight asked for and the one it has.
    cache: HashMap<(String, u16, u16), Arc<Shaped>>,
    letter_cache: HashMap<(String, u16, u16), Arc<Letters>>,
    star_cache: HashMap<(String, u16), Arc<Vec<StarLetter>>>,
    dot_cache: HashMap<(String, u16), Dots>,
    /// How much heavier than asked for the words are.
    heft: f32,
    /// The font's heaviest weight, or 0 when it can't change it little by little.
    most: Option<u16>,
}

/// The least a word's weight changes by, too little to be seen as a step. Each weight is laid out
/// and drawn anew.
const HEFT: f32 = 10.0;

/// Spots around the middle of a word.
type Dots = Arc<Vec<(f32, f32)>>;

/// Pango's units to an em.
const EM: f32 = UNIT * pango::SCALE as f32;

/// How many times as wide as it is something `now` wide has to be, to be `asked` wide.
fn squeeze(asked: f32, now: f32) -> f32 {
    if now > 1e-3 && asked > 1e-3 { asked / now } else { 1.0 }
}

/// Whether the letters of the script `c` is in join hands.
fn joins(c: char) -> bool {
    matches!(c, '\u{600}'..='\u{8ff}' | '\u{1800}'..='\u{18af}' | '\u{fb50}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}')
}

impl Fonts {
    pub fn new(context: pango::Context, families: String) -> Fonts {
        Fonts { context, families, caps: HashMap::new(), cache: HashMap::new(), letter_cache: HashMap::new(), star_cache: HashMap::new(), dot_cache: HashMap::new(), heft: 0.0, most: None }
    }

    pub fn set_families(&mut self, families: &str) {
        self.families = families.to_string();
        self.caps.clear();
        self.cache.clear();
        self.letter_cache.clear();
        self.star_cache.clear();
        self.dot_cache.clear();
        self.most = None;
    }

    /// Makes the words heavier or lighter, from -1 to 1, in fonts that have all the weights.
    pub fn set_heft(&mut self, heft: f32) {
        self.heft = heft * if heft < 0.0 { 170.0 } else { 100.0 };
    }

    /// The weight a word asked for in `weight` gets.
    fn weight(&mut self, weight: u16) -> u16 {
        if self.heft.abs() < HEFT / 2.0 {
            return weight;
        }
        let most = *self.most.get_or_insert_with(|| {
            let wide = |weight| Self::layout_in(&self.context, &self.families, "Hamburg", weight).extents().1.width();
            if wide(625) == wide(675) { 0 } else if wide(700) == wide(900) { 700 } else { 900 }
        });
        if most == 0 {
            return weight;
        }
        let to = (weight.min(most) as f32 + self.heft).clamp(200.min(weight) as f32, most as f32);
        ((to / HEFT).round() * HEFT) as u16
    }

    fn layout(&self, text: &str, weight: u16) -> pango::Layout {
        Self::layout_in(&self.context, &self.families, text, weight)
    }

    fn layout_in(context: &pango::Context, families: &str, text: &str, weight: u16) -> pango::Layout {
        let mut font = pango::FontDescription::new();
        font.set_family(families);
        font.set_absolute_size(EM as f64);
        font.set_weight(pango::Weight::__Unknown(weight as i32));
        font.set_variations(Some(&format!("wght={weight}")));
        let l = pango::Layout::new(context);
        l.set_font_description(Some(&font));
        l.set_single_paragraph_mode(true);
        l.set_text(text);
        l
    }

    fn cap(&mut self, weight: u16) -> f32 {
        if let Some(cap) = self.caps.get(&weight) {
            return *cap;
        }
        let cap = self.layout("H", weight).extents().0.height() as f32 / EM;
        let cap = if cap > 0.3 && cap < 1.2 { cap } else { 0.7 };
        self.caps.insert(weight, cap);
        cap
    }

    /// How wide `text` is at `weight`.
    fn wide(&self, text: &str, weight: u16) -> f32 {
        self.layout(text, weight).extents().1.width() as f32 / EM
    }

    /// Shape `text` at `weight`, cached. However heavy the music makes it, it takes as much room
    /// as it would at that weight, for the lines not to move and break anew with each change.
    pub fn shape(&mut self, text: &str, weight: u16) -> Arc<Shaped> {
        let own = self.weight(weight);
        let key = (text.to_string(), weight, own);
        if let Some(s) = self.cache.get(&key) {
            return s.clone();
        }
        let l = self.layout(text, own);
        let advance = self.wide(text, weight);
        let shaped = Arc::new(Shaped { path: Path::of_text(&l, own, squeeze(advance, l.extents().1.width() as f32 / EM)), advance, cap: self.cap(weight) });
        if self.cache.len() > 4000 {
            self.cache.clear();
        }
        self.cache.insert(key, shaped.clone());
        shaped
    }

    /// Shape `text` into separately positioned glyphs, cached.
    pub fn letters(&mut self, text: &str, weight: u16) -> Arc<Letters> {
        let own = self.weight(weight);
        self.letters_at(text, weight, own)
    }

    fn letters_at(&mut self, text: &str, weight: u16, own: u16) -> Arc<Letters> {
        let key = (text.to_string(), weight, own);
        if let Some(l) = self.letter_cache.get(&key) {
            return l.clone();
        }
        let letters = Arc::new(self.letters_uncached(text, weight, own));
        if self.letter_cache.len() > 2000 {
            self.letter_cache.clear();
        }
        self.letter_cache.insert(key, letters.clone());
        letters
    }

    /// The letters of `text` as stars, cached. They stay where they are, however loud it is.
    pub fn stars(&mut self, text: &str, weight: u16) -> Arc<Vec<StarLetter>> {
        let letters = self.letters_at(text, weight, weight);
        let key = (text.to_string(), weight);
        if self.star_cache.len() > 300 {
            self.star_cache.clear();
        }
        self.star_cache.entry(key).or_insert_with(|| Arc::new(letters.glyphs.iter().map(|g| StarLetter::new(g.path.as_deref(), g.cx)).collect())).clone()
    }

    /// Spots along the outlines of `text`, from its middle, to make it of dust with. Cached.
    pub fn dots(&mut self, text: &str, weight: u16) -> Dots {
        const MOST: usize = 130;
        let letters = self.letters_at(text, weight, weight);
        if self.dot_cache.len() > 100 {
            self.dot_cache.clear();
        }
        let key = (text.to_string(), weight);
        let made = || {
            let all: Vec<(f32, f32)> = letters.glyphs.iter().filter_map(|g| Some((g.cx, g.path.as_ref()?))).flat_map(|(cx, p)| p.points(0.13).into_iter().flatten().map(move |(x, y)| (x + cx, y))).collect();
            let every = all.len().div_ceil(MOST).max(1);
            Arc::new(all.into_iter().step_by(every).collect())
        };
        self.dot_cache.entry(key).or_insert_with(made).clone()
    }

    fn letters_uncached(&mut self, text: &str, weight: u16, own: u16) -> Letters {
        let cap = self.cap(weight);
        let l = self.layout(text, own);
        let advance = self.wide(text, weight);
        let k = squeeze(advance, l.extents().1.width() as f32 / EM);
        // Where each cluster of letters starts in the text, and its left edge and width.
        let mut found: Vec<(usize, f32, f32)> = Vec::new();
        let mut iter = l.iter();
        loop {
            let (at, room) = (iter.index().max(0) as usize, iter.cluster_extents().1);
            if at < text.len() && found.last().is_none_or(|f| f.0 != at) {
                found.push((at, room.x() as f32 / EM * k, room.width() as f32 / EM * k));
            }
            if !iter.next_cluster() {
                break;
            }
        }
        let mut starts: Vec<usize> = found.iter().map(|f| f.0).collect();
        starts.sort_unstable();
        let glyphs = found
            .into_iter()
            .map(|(at, x, w)| {
                let end = starts.iter().copied().find(|s| *s > at).unwrap_or(text.len());
                let letter = &text[at..end];
                // Alone, a letter would lose the shape it has among its neighbors.
                let before = text[..at].chars().next_back().is_some_and(joins) && letter.starts_with(joins);
                let after = text[end..].chars().next().is_some_and(joins) && letter.ends_with(joins);
                let joiner = |on: bool| if on { "\u{200d}" } else { "" };
                let alone = self.layout(&format!("{}{letter}{}", joiner(before), joiner(after)), own);
                let path = Path::of_text(&alone, own, k).map(|mut p| {
                    p.at.0 -= w / 2.0 * UNIT;
                    p.at.1 += cap / 2.0 * UNIT;
                    Arc::new(p)
                });
                Glyph { path, cx: x + w / 2.0 - advance / 2.0 }
            })
            .collect();
        Letters { glyphs, advance, cap }
    }
}
