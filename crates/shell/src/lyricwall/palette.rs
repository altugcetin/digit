//! The words' colors.

use super::color::{Hsl, Rgba};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// Current word.
    pub active: Rgba,
    /// Older / context words.
    pub passive: Rgba,
    pub box_fill: Rgba,
    pub box_text: Rgba,
    /// 3D offset color for giant words.
    pub extrude: Rgba,
    pub shadow: Rgba,
    /// What flies about behind the words: some colors that go with the accent.
    pub tints: [Rgba; 4],
    /// Background under the text is dark.
    pub dark: bool,
}

impl Theme {
    /// From the `accent`, and the `ink` of the other words, over `behind`. The boxes are deep in
    /// the accent's hue over a dark background and pale over a light one, so that the words read
    /// on them in the accent too. Without
    /// an `active` color that's the accent, as light or dark as it takes to read.
    pub fn new(accent: Rgba, active: Option<Rgba>, passive: Rgba, behind: Rgba) -> Self {
        let (white, black) = (Rgba::new(1.0, 1.0, 1.0, 1.0), Rgba::new(0.0, 0.0, 0.0, 1.0));
        let dark = behind.contrast(white) >= behind.contrast(black);
        let hue = accent.to_hsl();
        let box_fill = Hsl::new(hue.h, hue.s.min(0.7), if dark { 0.3 } else { 0.84 }).to_rgba();
        Self {
            active: active.unwrap_or_else(|| ensure_contrast(accent, behind, 3.0, dark)),
            passive,
            box_fill,
            box_text: if dark { white } else { ensure_contrast(accent, box_fill, 4.5, false) },
            extrude: if dark { Hsl::new(hue.h, hue.s.min(0.6), 0.24).to_rgba() } else { Hsl::new(hue.h, hue.s, 0.66).to_rgba() },
            shadow: black.with_alpha(if dark { 0.4 } else { 0.14 }),
            tints: {
                let near = |turn: f32, l: f32| ensure_contrast(Hsl::new(hue.h + turn, hue.s.max(0.35), l).to_rgba(), behind, 1.8, dark);
                [near(0.0, 0.6), near(28.0, 0.68), near(-32.0, 0.55), near(8.0, 0.8)]
            },
            dark,
        }
    }
}

/// Lighten (on dark backgrounds) or darken until the contrast target is met.
fn ensure_contrast(c: Rgba, bg: Rgba, target: f32, lighten: bool) -> Rgba {
    let mut hsl = c.to_hsl();
    for _ in 0..30 {
        let rgb = hsl.to_rgba().with_alpha(c.a);
        if rgb.contrast(bg) >= target {
            return rgb;
        }
        hsl.l = (hsl.l + if lighten { 0.025 } else { -0.025 }).clamp(0.0, 1.0);
    }
    hsl.to_rgba().with_alpha(c.a)
}
