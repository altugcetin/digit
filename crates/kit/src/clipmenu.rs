//! Where the clipboard history opens, and whether picking from it pastes, there or in Spotlight:
//! shared by Settings and the shell.

use crate::{prefs, terminal, wm};

/// "spotlight" or "pointer".
pub const AT: &str = "clipboard_at";
pub const PASTE: &str = "clipboard_paste";

/// Whether there's a choice here: only Hyprland says where the pointer is.
pub fn offered() -> bool {
    wm::which() == wm::Wm::Hyprland
}

pub fn at_pointer(t: &toml::Table) -> bool {
    offered() && prefs::text(t, AT, "spotlight") == "pointer"
}

pub fn pastes(t: &toml::Table) -> bool {
    offered() && prefs::flag(t, PASTE, true)
}

/// The keys that paste in the app `id`. None for a picture in a terminal, which takes only text.
pub fn paste_keys(id: &str, picture: bool) -> Option<&'static str> {
    match (terminal::is(id), picture) {
        (true, true) => None,
        (true, false) => Some("ctrl+shift+v"),
        _ => Some("ctrl+v"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_paste_text_with_shift_and_no_pictures() {
        for id in ["kitty", "com.mitchellh.ghostty", "footclient", "Alacritty", "org.wezfurlong.wezterm", "org.kde.konsole", "gnome-terminal-server", "org.gnome.Terminal", "org.gnome.Ptyxis", "st-256color"] {
            assert_eq!((paste_keys(id, false), paste_keys(id, true)), (Some("ctrl+shift+v"), None), "{id}");
        }
        for id in ["firefox", "org.telegram.desktop", "org.example.footage", "code", ""] {
            assert_eq!((paste_keys(id, false), paste_keys(id, true)), (Some("ctrl+v"), Some("ctrl+v")), "{id}");
        }
    }
}
