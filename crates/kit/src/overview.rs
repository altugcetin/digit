//! How large workspaces are in the overview, digit's and niri's own.

pub const SIZE: &str = "overview_size";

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
    fn the_size_set_for_niri_still_counts_until_another_is_chosen() {
        let t = |s: &str| s.parse::<toml::Table>().unwrap();
        assert_eq!(Size::read(&t("")), Size::Medium);
        assert_eq!(Size::read(&t("niri_overview_zoom = \"large\"")), Size::Large);
        assert_eq!(Size::read(&t("niri_overview_zoom = \"large\"\noverview_size = \"small\"")), Size::Small);
    }
}
