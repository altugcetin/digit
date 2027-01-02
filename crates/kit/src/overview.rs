//! How workspaces are shown in the overview: how large, digit's and niri's own, and for Spread which
//! way they go on and whether all of them are beside it too.

pub const SIZE: &str = "overview_size";
pub const DIRECTION: &str = "overview_direction";
pub const STRIP: &str = "overview_strip";
pub const LIVE: &str = "overview_live";

/// Whether Spread has workspaces below each other. Unless chosen they are on niri, as in its own.
pub fn vertical(t: &toml::Table, niri: bool) -> bool {
    match t.get(DIRECTION).and_then(toml::Value::as_str) {
        Some("vertical") => true,
        Some("horizontal") => false,
        _ => niri,
    }
}

/// Whether Spread has all workspaces small beside the large one.
pub fn strip(t: &toml::Table) -> bool {
    crate::prefs::flag(t, STRIP, true)
}

/// Whether the widgets and effects on the desktop go on moving there. Otherwise they're as they were
/// when it opened.
///
/// WIP: not in Settings, as opening isn't smooth enough with it yet. Only by hand, with
/// `overview_live = true` in config.toml.
pub fn live(t: &toml::Table) -> bool {
    crate::prefs::flag(t, LIVE, false)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Small,
    Medium,
    Large,
}

impl Size {
    pub fn now() -> Self {
        Self::read(&crate::prefs::read())
    }

    pub fn read(t: &toml::Table) -> Self {
        // It was niri's alone at first.
        match t.get(SIZE).or_else(|| t.get("niri_overview_zoom")).and_then(toml::Value::as_str) {
            Some("small") => Self::Small,
            Some("large") => Self::Large,
            _ => Self::Medium,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    /// As parts of the screen, where they lie below each other.
    pub fn zoom(self) -> f64 {
        match self {
            Self::Small => 0.35,
            Self::Medium => 0.5,
            Self::Large => 0.65,
        }
    }

    /// As parts of the room there is for them.
    pub fn share(self) -> f64 {
        match self {
            Self::Small => 0.7,
            Self::Medium => 0.85,
            Self::Large => 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spread_goes_down_on_niri_and_across_on_hyprland_unless_chosen() {
        let t = |s: &str| s.parse::<toml::Table>().unwrap();
        assert!(vertical(&t(""), true) && !vertical(&t(""), false));
        assert!(vertical(&t("overview_direction = \"vertical\""), false) && !vertical(&t("overview_direction = \"horizontal\""), true));
        assert!(strip(&t("")) && !strip(&t("overview_strip = false")));
        assert!(!live(&t("")) && live(&t("overview_live = true")));
    }

    #[test]
    fn the_size_set_for_niri_still_counts_until_another_is_chosen() {
        let t = |s: &str| s.parse::<toml::Table>().unwrap();
        assert_eq!(Size::read(&t("")), Size::Medium);
        assert_eq!(Size::read(&t("niri_overview_zoom = \"large\"")), Size::Large);
        assert_eq!(Size::read(&t("niri_overview_zoom = \"large\"\noverview_size = \"small\"")), Size::Small);
    }
}
