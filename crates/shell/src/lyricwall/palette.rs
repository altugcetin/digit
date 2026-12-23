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
    /// What flies about behind the words: the colors of the wallpaper, or else some that go with
    /// the accent.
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

    /// With the `colors` of the wallpaper, if it has any, as light or dark as it takes to see
    /// them over `behind`.
    pub fn with_tints(mut self, colors: &[Rgba], behind: Rgba) -> Self {
        if colors.is_empty() {
            return self;
        }
        for (i, c) in self.tints.iter_mut().enumerate() {
            // One that comes again is lighter, or darker, than before, and a little off.
            let mut hsl = colors[i % colors.len()].to_hsl();
            let again = (i / colors.len()) as f32 * 0.13;
            hsl.h += again * 110.0;
            hsl.l = (hsl.l + if self.dark { again } else { -again }).clamp(0.12, 0.88);
            *c = ensure_contrast(hsl.to_rgba(), behind, 2.6, self.dark);
        }
        self
    }

    /// With the words in the wallpaper's colors too, and what goes with them.
    pub fn in_tints(mut self, behind: Rgba) -> Self {
        let hue = self.tints[0].to_hsl();
        let own = Self::new(self.tints[0], None, self.passive, behind);
        self.active = ensure_contrast(self.tints[0], behind, 4.0, self.dark);
        self.passive = ensure_contrast(self.tints[1].lerp(self.passive, 0.5), behind, 4.5, self.dark).with_alpha(self.passive.a);
        self.box_text = own.box_text;
        self.extrude = own.extrude;
        self.box_fill = Hsl::new(hue.h, hue.s.min(0.7), if self.dark { 0.27 } else { 0.86 }).to_rgba();
        self
    }

    /// `k` of the way to another one: what another wallpaper changes comes little by little.
    pub fn toward(mut self, to: &Self, k: f32) -> Self {
        let of = |a: &mut Rgba, b: Rgba| *a = if (a.r - b.r).abs().max((a.g - b.g).abs()).max((a.b - b.b).abs()).max((a.a - b.a).abs()) < 0.004 { b } else { a.lerp(b, k) };
        for (a, b) in [(&mut self.active, to.active), (&mut self.passive, to.passive), (&mut self.box_fill, to.box_fill), (&mut self.box_text, to.box_text), (&mut self.extrude, to.extrude), (&mut self.shadow, to.shadow)] {
            of(a, b);
        }
        self.tints.iter_mut().zip(to.tints).for_each(|(a, b)| of(a, b));
        self.dark = to.dark;
        self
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wallpapers_colors_can_be_seen() {
        let grey = |v: f32| Rgba::new(v, v, v, 1.0);
        for behind in [grey(0.04), grey(0.95)] {
            let plain = Theme::new(Rgba::new(0.3, 0.5, 0.9, 1.0), None, grey(0.5), behind);
            assert_eq!(plain.with_tints(&[], behind), plain);
            let own = plain.with_tints(&[Rgba::new(0.05, 0.0, 0.12, 1.0), Rgba::new(1.0, 0.98, 0.7, 1.0)], behind);
            assert!(own.tints.iter().chain(&plain.tints).all(|c| c.contrast(behind) > 1.75), "{:?}", own.tints);
            let words = own.in_tints(behind);
            assert!(words.active.contrast(behind) > 3.9 && words.passive.contrast(behind) > 4.4 && words.tints == own.tints);
            assert!((0..200).fold(plain, |t, _| t.toward(&words, 0.1)) == words, "it gets there");
            assert!(own.tints.iter().enumerate().all(|(i, c)| own.tints[..i].iter().all(|o| o != c)), "four that differ");
        }
    }
}
