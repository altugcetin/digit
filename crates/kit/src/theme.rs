use crate::palette::{Rgb, Roles};
use gtk::gdk_pixbuf::Pixbuf;
use material_colors::color::Rgb as Argb;
use material_colors::dynamic_color::{DynamicColor, DynamicScheme, MaterialDynamicColors as M};
use material_colors::hct::Hct;
use material_colors::scheme::variant::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SCHEMES: [&str; 9] = ["content", "tonal-spot", "monochrome", "neutral", "expressive", "fidelity", "vibrant", "rainbow", "fruit-salad"];

type Role = fn() -> DynamicColor<'static>;

const ROLES: [(&str, Role); 37] = [
    ("background", M::background),
    ("on_background", M::on_background),
    ("surface", M::surface),
    ("surface_dim", M::surface_dim),
    ("surface_bright", M::surface_bright),
    ("surface_container_lowest", M::surface_container_lowest),
    ("surface_container_low", M::surface_container_low),
    ("surface_container", M::surface_container),
    ("surface_container_high", M::surface_container_high),
    ("surface_container_highest", M::surface_container_highest),
    ("on_surface", M::on_surface),
    ("surface_variant", M::surface_variant),
    ("on_surface_variant", M::on_surface_variant),
    ("inverse_surface", M::inverse_surface),
    ("inverse_on_surface", M::inverse_on_surface),
    ("outline", M::outline),
    ("outline_variant", M::outline_variant),
    ("shadow", M::shadow),
    ("scrim", M::scrim),
    ("primary", M::primary),
    ("on_primary", M::on_primary),
    ("primary_container", M::primary_container),
    ("on_primary_container", M::on_primary_container),
    ("inverse_primary", M::inverse_primary),
    ("secondary", M::secondary),
    ("on_secondary", M::on_secondary),
    ("secondary_container", M::secondary_container),
    ("on_secondary_container", M::on_secondary_container),
    ("tertiary", M::tertiary),
    ("on_tertiary", M::on_tertiary),
    ("tertiary_container", M::tertiary_container),
    ("on_tertiary_container", M::on_tertiary_container),
    ("error", M::error),
    ("on_error", M::on_error),
    ("error_container", M::error_container),
    ("on_error_container", M::on_error_container),
    ("surface_tint", M::surface_tint),
];

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Theme {
    pub wallpaper: String,
    pub scheme: String,
    pub source: String,
    #[serde(default)]
    pub lighting: String,
    pub roles: BTreeMap<String, String>,
}

impl Theme {
    pub fn role(&self, name: &str) -> Option<Rgb> {
        Rgb::hex(self.roles.get(name)?)
    }

    pub fn hex(&self, name: &str) -> String {
        self.roles.get(name).cloned().unwrap_or_else(|| "#ff00ff".into())
    }

    pub fn shell_roles(&self) -> Option<Roles> {
        Some(Roles {
            surface: self.role("surface_container_low")?,
            surface_high: self.role("surface_container_high")?,
            on_surface: self.role("on_surface")?,
            primary: self.role("primary")?,
            accent_container: self.role("primary_container")?,
            on_accent: self.role("on_primary")?,
            error: self.role("error")?,
        })
    }
}

pub fn state_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| gtk::glib::home_dir().join(".local/state"))
        .join("digit")
}

pub fn path() -> PathBuf {
    state_dir().join("theme.json")
}

pub fn load() -> Option<Theme> {
    serde_json::from_str(&std::fs::read_to_string(path()).ok()?).ok()
}

pub fn save(theme: &Theme) -> std::io::Result<()> {
    crate::atomic::write(&path(), serde_json::to_string_pretty(theme).unwrap_or_default())
}

fn source_colors(image: &Path) -> Option<(Argb, String)> {
    let pixbuf = Pixbuf::from_file_at_scale(image, 128, 128, true).ok()?;
    let n = pixbuf.n_channels() as usize;
    let stride = pixbuf.rowstride() as usize;
    let alpha = pixbuf.has_alpha();
    let bytes = pixbuf.read_pixel_bytes();
    let mut pixels = Vec::with_capacity((pixbuf.width() * pixbuf.height()) as usize);
    for y in 0..pixbuf.height() as usize {
        for x in 0..pixbuf.width() as usize {
            let i = y * stride + x * n;
            if alpha && bytes[i + 3] < 255 {
                continue;
            }
            pixels.push(Argb::new(bytes[i], bytes[i + 1], bytes[i + 2]));
        }
    }
    (!pixels.is_empty()).then(|| (material_colors::image::extract_color(&pixels), lighting_color(&pixels)))
}

// Use the existing thumbnail. Each pixel votes for a hue family, with less
// weight for deep shadows and washed-out highlights. Only blend related hues.
fn lighting_color(pixels: &[Argb]) -> String {
    use crate::color::Color;
    let mut bins = [[0.0; 4]; 36];
    let mut total = 0.0;
    for p in pixels {
        let color = Color { r: p.red as f64 / 255.0, g: p.green as f64 / 255.0, b: p.blue as f64 / 255.0, a: 1.0 };
        let (hue, saturation, value) = color.hsv();
        total += (color.r + color.g + color.b) / 3.0;
        let weight = (saturation * value - 0.045).max(0.0) * value.sqrt();
        let i = (hue / 10.0).round() as usize;
        // Smooth across bin boundaries, including reds around 0/360°.
        for (offset, factor) in [(34, 0.25), (35, 0.75), (36, 1.0), (37, 0.75), (38, 0.25)] {
            let bin = &mut bins[(i + offset) % 36];
            let w = weight * factor;
            bin[0] += w;
            bin[1] += w * color.r;
            bin[2] += w * color.g;
            bin[3] += w * color.b;
        }
    }
    let [weight, r, g, b] = bins.into_iter().max_by(|a, b| a[0].total_cmp(&b[0])).unwrap();
    if weight <= pixels.len() as f64 * 0.008 {
        // A tiny colored logo on a neutral image should not tint the room.
        let gray = total / pixels.len().max(1) as f64;
        return Color { r: gray, g: gray, b: gray, a: 1.0 }.hex();
    }
    Color { r: r / weight, g: g / weight, b: b / weight, a: 1.0 }.hex()
}

fn scheme(name: &str, source: Hct) -> DynamicScheme {
    match name {
        "tonal-spot" => SchemeTonalSpot::new(source, true, None).scheme,
        "monochrome" => SchemeMonochrome::new(source, true, None).scheme,
        "neutral" => SchemeNeutral::new(source, true, None).scheme,
        "expressive" => SchemeExpressive::new(source, true, None).scheme,
        "fidelity" => SchemeFidelity::new(source, true, None).scheme,
        "vibrant" => SchemeVibrant::new(source, true, None).scheme,
        "rainbow" => SchemeRainbow::new(source, true, None).scheme,
        "fruit-salad" => SchemeFruitSalad::new(source, true, None).scheme,
        _ => SchemeContent::new(source, true, None).scheme,
    }
}

/// A scheme's look for a preview, from the wallpaper's source color: its surface, then its
/// primary, secondary and tertiary colors.
pub fn preview(source: &str, name: &str) -> Option<[Rgb; 4]> {
    let c = Rgb::hex(source)?;
    let argb = Argb::new((c.r * 255.0).round() as u8, (c.g * 255.0).round() as u8, (c.b * 255.0).round() as u8);
    let dynamic = scheme(name, Hct::new(argb));
    let get = |role: Role| {
        let v = dynamic.get_rgb(role());
        Rgb::new(v.red as f64 / 255.0, v.green as f64 / 255.0, v.blue as f64 / 255.0)
    };
    Some([get(M::surface_container_high), get(M::primary), get(M::secondary), get(M::tertiary)])
}

fn hex(c: Argb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.red, c.green, c.blue)
}

pub fn generate(image: &Path, name: &str) -> Option<Theme> {
    let (source, lighting) = source_colors(image)?;
    let dynamic = scheme(name, Hct::new(source));
    let roles = ROLES.iter().map(|(k, role)| (k.to_string(), hex(dynamic.get_rgb(role())))).collect();
    Some(Theme {
        wallpaper: image.to_string_lossy().into_owned(),
        scheme: if SCHEMES.contains(&name) { name.into() } else { "content".into() },
        source: hex(source),
        lighting,
        roles,
    })
}

#[test]
fn lighting_favors_broad_visible_colors_and_wraps_red_hues() {
    let mut pixels = vec![Argb::new(8, 28, 40); 700];
    pixels.extend(vec![Argb::new(200, 230, 140); 300]);
    assert_eq!(lighting_color(&pixels), "#c8e68c");
    let mut pixels = vec![Argb::new(100, 100, 100); 1000];
    pixels.push(Argb::new(0, 255, 0));
    assert_eq!(lighting_color(&pixels), "#646464");
    let reds = [Argb::new(255, 0, 40), Argb::new(255, 40, 0), Argb::new(0, 255, 0)];
    assert_eq!(lighting_color(&reds), "#ff1414");
}
