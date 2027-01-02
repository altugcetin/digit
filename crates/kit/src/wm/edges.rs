//! What the compositor draws around windows: their borders and shadows, for pictures of windows to
//! have them too.

use super::blur::Blur;
use super::{Wm, hypr_json, which};

/// Red, green, blue and alpha, each from 0 to 1.
pub type Color = [f32; 4];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shadow {
    pub color: Color,
    pub offset: (f64, f64),
    /// As in CSS: twice the spread of the Gauss curve.
    pub blur: f64,
    pub spread: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    /// How wide borders are, outside the window.
    pub border: f64,
    pub active: Color,
    pub inactive: Color,
    pub shadow: Option<Shadow>,
    /// How what's behind windows that let something through is blurred, if it is.
    pub blur: Option<Blur>,
}

/// Hyprland is asked. niri doesn't tell: there it's what digit has it do.
pub fn edges() -> Edges {
    match which() {
        Wm::Hyprland => hyprland(|option| hypr_json(&format!("getoption {option}"))),
        Wm::Niri => crate::niriconf::edges(&crate::prefs::read(), crate::effects::reduced()),
        Wm::Other => Edges::default(),
    }
}

fn hyprland(ask: impl Fn(&str) -> Option<serde_json::Value>) -> Edges {
    let number = |option: &str| ask(option).and_then(|o| o["int"].as_f64().or_else(|| o["float"].as_f64()));
    let color = |option: &str| ask(option).and_then(|o| argb(o["gradient"].as_str()?));
    let flag = |option: &str| ask(option).is_some_and(|o| o["bool"] == true || o["int"] == 1);
    let on = flag("decoration:shadow:enabled");
    let shadow = || {
        let (range, power) = (number("decoration:shadow:range")?, number("decoration:shadow:render_power").unwrap_or(3.0).max(1.0));
        let offset = ask("decoration:shadow:offset").map_or((0.0, 0.0), |o| (o["vec2"][0].as_f64().unwrap_or(0.0), o["vec2"][1].as_f64().unwrap_or(0.0)));
        let (spread, blur) = soft(range, power);
        Some(Shadow { color: color("decoration:shadow:color")?, offset, blur, spread })
    };
    Edges {
        border: number("general:border_size").unwrap_or(0.0).max(0.0),
        active: color("general:col.active_border").unwrap_or_default(),
        inactive: color("general:col.inactive_border").unwrap_or_default(),
        shadow: if on { shadow() } else { None },
        blur: flag("decoration:blur:enabled").then(|| Blur::Hyprland {
            passes: number("decoration:blur:passes").unwrap_or(1.0).clamp(1.0, 8.0) as i32,
            size: number("decoration:blur:size").unwrap_or(8.0).max(1.0),
            contrast: number("decoration:blur:contrast").unwrap_or(1.0) as f32,
            brightness: number("decoration:blur:brightness").unwrap_or(1.0) as f32,
            vibrancy: number("decoration:blur:vibrancy").unwrap_or(0.0) as f32,
            darkness: number("decoration:blur:vibrancy_darkness").unwrap_or(0.0) as f32,
        }),
    }
}

/// Hyprland's shadow goes out over `range` by a power, others by a Gauss curve: one that is half
/// and a tenth as dark at the same places. Its spread and blur.
fn soft(range: f64, power: f64) -> (f64, f64) {
    let at = |dark: f64| range * (1.0 - dark.powf(1.0 / power));
    (at(0.5), 2.0 * (at(0.1) - at(0.5)) / 1.2816)
}

/// The first color of a gradient as Hyprland tells it: "ff595959 0deg".
fn argb(text: &str) -> Option<Color> {
    let n = u32::from_str_radix(text.split_whitespace().next()?, 16).ok()?;
    let part = |shift: u32| (n >> shift & 0xff) as f32 / 255.0;
    Some([part(16), part(8), part(0), part(24)])
}

/// "#rrggbb" or "#rrggbbaa".
pub(crate) fn hex(text: &str) -> Color {
    let part = |i: usize| text.get(i..i + 2).and_then(|t| u8::from_str_radix(t, 16).ok()).map(|n| f32::from(n) / 255.0);
    [part(1).unwrap_or(0.0), part(3).unwrap_or(0.0), part(5).unwrap_or(0.0), part(7).unwrap_or(1.0)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hyprland_tells_its_borders_and_shadows() {
        let told = |option: &str| Some(match option {
            "general:border_size" => json!({ "int": 2 }),
            "general:col.active_border" => json!({ "gradient": "ff595959 ffaabbcc 45deg" }),
            "general:col.inactive_border" => json!({ "gradient": "1a595959 0deg" }),
            "decoration:shadow:enabled" => json!({ "bool": true }),
            "decoration:shadow:range" => json!({ "int": 14 }),
            "decoration:shadow:render_power" => json!({ "int": 3 }),
            "decoration:shadow:color" => json!({ "gradient": "66000000 0deg" }),
            "decoration:shadow:offset" => json!({ "vec2": [0, 4] }),
            _ => return None,
        });
        let e = hyprland(told);
        assert_eq!((e.border, e.active[3], e.inactive[3]), (2.0, 1.0, 26.0 / 255.0));
        let s = e.shadow.unwrap();
        assert_eq!((s.color, s.offset), ([0.0, 0.0, 0.0, 0.4], (0.0, 4.0)));
        // It's gone where Hyprland's is.
        assert!(s.spread > 0.0 && s.spread + s.blur < 14.0, "{s:?}");
        assert_eq!(hyprland(|o| if o == "decoration:shadow:enabled" { Some(json!({ "int": 0 })) } else { told(o) }).shadow, None);
        assert_eq!(hyprland(|_| None), Edges::default());
    }

    #[test]
    fn colors_are_read_with_and_without_their_alpha() {
        assert_eq!(hex("#ff0000"), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(hex("#00ff0033"), [0.0, 1.0, 0.0, 0.2]);
    }
}
