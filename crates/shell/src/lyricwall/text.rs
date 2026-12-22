//! Words as outlines, laid out by Pango.
//!
//! Text is shaped once per (word, weight) into a path measured in em units
//! (font size 1.0, baseline at y = 0, y pointing down) and cached; animation
//! then only changes the transform, so scaling and rotating stay crisp.

use super::geom::{Path, UNIT};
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
    cache: HashMap<(String, u16), Arc<Shaped>>,
    letter_cache: HashMap<(String, u16), Arc<Letters>>,
}

/// Pango's units to an em.
const EM: f32 = UNIT * pango::SCALE as f32;

/// Whether the letters of the script `c` is in join hands.
fn joins(c: char) -> bool {
    matches!(c, '\u{600}'..='\u{8ff}' | '\u{1800}'..='\u{18af}' | '\u{fb50}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}')
}

impl Fonts {
    pub fn new(context: pango::Context, families: String) -> Fonts {
        Fonts { context, families, caps: HashMap::new(), cache: HashMap::new(), letter_cache: HashMap::new() }
    }

    pub fn set_families(&mut self, families: &str) {
        self.families = families.to_string();
        self.caps.clear();
        self.cache.clear();
        self.letter_cache.clear();
    }

    fn layout(&self, text: &str, weight: u16) -> pango::Layout {
        let mut font = pango::FontDescription::new();
        font.set_family(&self.families);
        font.set_absolute_size(EM as f64);
        font.set_weight(pango::Weight::__Unknown(weight as i32));
        font.set_variations(Some(&format!("wght={weight}")));
        let l = pango::Layout::new(&self.context);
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

    /// Shape `text` at `weight`, cached.
    pub fn shape(&mut self, text: &str, weight: u16) -> Arc<Shaped> {
        let key = (text.to_string(), weight);
        if let Some(s) = self.cache.get(&key) {
            return s.clone();
        }
        let l = self.layout(text, weight);
        let shaped = Arc::new(Shaped { path: Path::of_text(&l, weight), advance: l.extents().1.width() as f32 / EM, cap: self.cap(weight) });
        if self.cache.len() > 4000 {
            self.cache.clear();
        }
        self.cache.insert(key, shaped.clone());
        shaped
    }

    /// Shape `text` into separately positioned glyphs, cached.
    pub fn letters(&mut self, text: &str, weight: u16) -> Arc<Letters> {
        let key = (text.to_string(), weight);
        if let Some(l) = self.letter_cache.get(&key) {
            return l.clone();
        }
        let letters = Arc::new(self.letters_uncached(text, weight));
        if self.letter_cache.len() > 2000 {
            self.letter_cache.clear();
        }
        self.letter_cache.insert(key, letters.clone());
        letters
    }

    fn letters_uncached(&mut self, text: &str, weight: u16) -> Letters {
        let cap = self.cap(weight);
        let l = self.layout(text, weight);
        let advance = l.extents().1.width() as f32 / EM;
        // Where each cluster of letters starts in the text, and its left edge and width.
        let mut found: Vec<(usize, f32, f32)> = Vec::new();
        let mut iter = l.iter();
        loop {
            let (at, room) = (iter.index().max(0) as usize, iter.cluster_extents().1);
            if at < text.len() && found.last().is_none_or(|f| f.0 != at) {
                found.push((at, room.x() as f32 / EM, room.width() as f32 / EM));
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
                let own = &text[at..end];
                // Alone, a letter would lose the shape it has among its neighbors.
                let before = text[..at].chars().next_back().is_some_and(joins) && own.starts_with(joins);
                let after = text[end..].chars().next().is_some_and(joins) && own.ends_with(joins);
                let joiner = |on: bool| if on { "\u{200d}" } else { "" };
                let alone = self.layout(&format!("{}{own}{}", joiner(before), joiner(after)), weight);
                let path = Path::of_text(&alone, weight).map(|mut p| {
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
