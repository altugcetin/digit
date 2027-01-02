//! What compositors make of the wallpaper behind windows that let something through: how far they
//! blur it and what becomes of its colors, for pictures of such windows to have the same behind them.

/// How a compositor's blur is set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Blur {
    Niri { passes: i32, offset: f64, saturation: f32 },
    Hyprland { passes: i32, size: f64, contrast: f32, brightness: f32, vibrancy: f32, darkness: f32 },
}

impl Blur {
    /// As far as a Gauss curve of this deviation, in the screen's pixels. Both go down to ever
    /// smaller pictures and up again, and read a few pixels around each time.
    pub fn deviation(self) -> f64 {
        // What reading between pixels adds, as measured.
        const BETWEEN: f64 = 1.16;
        let levels = |from: i32, to: i32| (from..=to).map(|i| 4f64.powi(i)).sum::<f64>();
        // Corners at a distance going down count half of its square, and going up 4/3.
        let wide = match self {
            Self::Niri { passes, offset, .. } => (0.5 + 4.0 / 3.0) * (offset * 0.5).powi(2) * levels(1, passes),
            Self::Hyprland { passes, size, .. } => 0.5 * size.powi(2) * levels(0, passes - 1) + 4.0 / 3.0 * (size * 0.25).powi(2) * levels(1, passes),
        };
        (wide * BETWEEN).sqrt()
    }

    /// What becomes of a color, red, green and blue from 0 to 1.
    pub fn color(self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Niri { saturation, .. } => {
                let light = rgb[0] * 0.2126 + rgb[1] * 0.7152 + rgb[2] * 0.0722;
                rgb.map(|c| (light + (c - light) * saturation).clamp(0.0, 1.0))
            }
            Self::Hyprland { contrast, brightness, vibrancy, darkness, .. } => {
                let gain = |c: f32| {
                    let half = |y: f32| 0.5 * (2.0 * y).powf(contrast);
                    if c < 0.5 { half(c) } else { 1.0 - half(1.0 - c) }
                };
                vibrant(rgb.map(|c| (gain(c) * brightness.max(1.0)).clamp(0.0, 1.0)), vibrancy, darkness).map(|c| c * brightness.min(1.0))
            }
        }
    }
}

/// Hyprland makes colors stronger as it blurs, dark ones less.
fn vibrant(rgb: [f32; 3], vibrancy: f32, darkness: f32) -> [f32; 3] {
    const A: f32 = 0.93;
    const B: f32 = 0.11;
    const C: f32 = 0.66;
    let (most, least) = (rgb.into_iter().fold(0.0, f32::max), rgb.into_iter().fold(1.0, f32::min));
    let light = (most + least) / 2.0;
    if most - least < 1e-5 || light <= 0.0 || light >= 1.0 {
        return rgb;
    }
    let room = 2.0 * light.min(1.0 - light);
    let strong = (most - least) / room;
    let bright = (rgb[0] * rgb[0] * 0.299 + rgb[1] * rgb[1] * 0.587 + rgb[2] * rgb[2] * 0.114).sqrt();
    let knee = (0.8 * (1.0 - darkness)).clamp(0.0, 1.0);
    let bright = if bright <= knee { knee - (knee * knee - bright * bright).max(0.0).sqrt() } else { knee + ((1.0 - knee).powi(2) - (bright - 1.0).powi(2)).max(0.0).sqrt() };
    let from = B * (1.0 - darkness);
    let x = 1.0 - ((1.0 - strong * A.cos()).powi(2) + (1.0 - bright * A.sin()).powi(2));
    let t = ((x - (from - C * 0.5)) / C).clamp(0.0, 1.0);
    let boosted = (strong + t * t * (3.0 - 2.0 * t) * vibrancy).clamp(0.0, 1.0);
    // The same hue and lightness, as strong as that.
    rgb.map(|c| (light + (c - light) * boosted / strong).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niris_blur_is_as_measured_on_its_screen() {
        // Fitted to a picture of it with digit's medium strength.
        let blur = Blur::Niri { passes: 3, offset: 3.0, saturation: 1.5 };
        assert!((blur.deviation() - 20.0).abs() < 1.0, "{}", blur.deviation());
        let [r, g, b] = blur.color([0.253, 0.341, 0.439]);
        assert!((r - 0.216).abs() < 0.01 && (g - 0.347).abs() < 0.01 && (b - 0.497).abs() < 0.01, "{r} {g} {b}");
    }

    #[test]
    fn hyprlands_blur_is_darker_and_keeps_greys_grey() {
        let blur = Blur::Hyprland { passes: 3, size: 8.0, contrast: 0.8916, brightness: 0.8172, vibrancy: 0.1696, darkness: 0.0 };
        let [r, g, b] = blur.color([0.4; 3]);
        assert!(r == g && g == b && r < 0.4);
        // Strong colors get stronger, pale ones are left.
        let [r, _, b] = blur.color([0.2, 0.5, 0.9]);
        let plain = Blur::Hyprland { passes: 3, size: 8.0, contrast: 0.8916, brightness: 0.8172, vibrancy: 0.0, darkness: 0.0 }.color([0.2, 0.5, 0.9]);
        assert!(b - r > plain[2] - plain[0]);
        for c in [[0.0; 3], [1.0; 3], [1.0, 0.0, 0.0], [0.02, 0.0, 0.01]] {
            assert!(blur.color(c).iter().all(|c| (0.0..=1.0).contains(c)), "{c:?}");
        }
    }

    #[test]
    fn stronger_settings_go_further() {
        let niri = |passes, offset| Blur::Niri { passes, offset, saturation: 1.5 }.deviation();
        assert!(niri(2, 2.0) < niri(3, 3.0) && niri(3, 3.0) < niri(4, 5.0));
    }
}
