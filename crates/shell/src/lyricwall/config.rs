//! What the scene is drawn by.

use super::script::Script;

#[derive(Clone)]
pub struct StyleCfg {
    /// "auto" or a preset name.
    pub style: String,
    /// Presets used by `auto`. Empty = all.
    pub mix: Vec<String>,
    /// What the song's own words do, and the styles of its lines, for `auto`.
    pub script: Option<&'static Script>,
    /// Little vector icons next to some words (eyes, night, sea, heart, ...).
    pub icons: bool,
    /// Slow floating motion of the whole text block.
    pub drift: bool,
    /// Global text opacity.
    pub opacity: f32,
    /// Soft drop shadow under text.
    pub shadow: bool,
}

impl Default for StyleCfg {
    fn default() -> Self {
        Self { style: "auto".into(), mix: Vec::new(), script: None, icons: true, drift: true, opacity: 0.95, shadow: true }
    }
}
