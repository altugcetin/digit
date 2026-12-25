//! What the open notch shows and in which order, as arranged in its edit mode. Stored as Control
//! Center's layout is (see `control`), under `notch_buttons`, `notch_sections` and `notch_tabs`.

use crate::control::Order;
use crate::prefs;

/// The buttons there are to choose from, as they are by default, and those hidden until chosen.
pub const BUTTONS: [&str; 12] = ["screenshot", "color", "quiet", "awake", "night", "record", "replay", "replay-save", "mic", "clipboard", "wallpaper", "lock"];
const EXTRA: [&str; 8] = ["night", "record", "replay", "replay-save", "mic", "clipboard", "wallpaper", "lock"];
/// How many of them fit.
pub const FIT: usize = 6;
/// The parts of the Nook tab from its left, as they are by default.
pub const SECTIONS: [&str; 3] = ["media", "calendar", "buttons"];
/// The tabs after Nook, which always shows.
pub const TABS: [&str; 2] = ["tray", "phone"];

const KEYS: [[&str; 2]; 3] = [["notch_buttons", "notch_buttons_hidden"], ["notch_sections", "notch_sections_hidden"], ["notch_tabs", "notch_tabs_hidden"]];

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub buttons: Order,
    pub sections: Order,
    pub tabs: Order,
}

impl Default for Layout {
    fn default() -> Self {
        read(&toml::Table::new())
    }
}

pub fn read(t: &toml::Table) -> Layout {
    Layout { buttons: Order::read(t, KEYS[0], &BUTTONS, &EXTRA), sections: Order::read(t, KEYS[1], &SECTIONS, &[]), tabs: Order::read(t, KEYS[2], &TABS, &[]) }
}

/// Stores the layout; one that is as it comes leaves nothing behind.
pub fn save(layout: &Layout) -> Result<(), String> {
    prefs::edit(|t| {
        let before = t.clone();
        put(t, layout);
        *t != before
    })
}

fn put(t: &mut toml::Table, layout: &Layout) {
    layout.buttons.put(t, KEYS[0], &BUTTONS, &EXTRA);
    layout.sections.put(t, KEYS[1], &SECTIONS, &[]);
    layout.tabs.put(t, KEYS[2], &TABS, &[]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_with_the_first_four_buttons() {
        let layout = Layout::default();
        let shown: Vec<&str> = layout.buttons.names().iter().copied().filter(|n| layout.buttons.shows(n)).collect();
        assert_eq!(shown, ["screenshot", "color", "quiet", "awake"]);
        assert!(SECTIONS.iter().all(|s| layout.sections.shows(s)) && TABS.iter().all(|t| layout.tabs.shows(t)));
    }

    #[test]
    fn a_layout_reads_back_as_it_was_stored() {
        let mut layout = Layout::default();
        // Every button shown is not how it comes either.
        EXTRA.iter().for_each(|n| layout.buttons.toggle(n));
        layout.buttons.place("lock", 0, &BUTTONS);
        layout.sections.toggle("calendar");
        layout.tabs.place("phone", 0, &TABS);
        let mut t: toml::Table = "font = 'Own'".parse().unwrap();
        put(&mut t, &layout);
        assert_eq!(read(&t), layout);
        put(&mut t, &Layout::default());
        assert_eq!(t, "font = 'Own'".parse().unwrap());
    }
}
