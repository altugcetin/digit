//! What the scene is drawn by.

#[derive(Debug, Clone)]
pub struct StyleCfg {
    /// "auto" or a preset name.
    pub style: String,
    /// Presets used by `auto`. Empty = all.
    pub mix: Vec<String>,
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
        Self { style: "auto".into(), mix: Vec::new(), icons: true, drift: true, opacity: 0.95, shadow: true }
    }
}
