//! What Control Center shows and in which order, as arranged in its edit mode. Stored as lists
//! of names: `control_buttons` and `control_sections` in their order, and those hidden in
//! `control_buttons_hidden` and `control_sections_hidden`. A name that isn't stored, such as one
//! added in an update, goes where it is by default.

use crate::prefs;

/// The buttons, as they are by default.
pub const BUTTONS: [&str; 8] = ["network", "bluetooth", "quiet", "awake", "night", "keyboard", "power", "modes"];
/// The parts of the panel from its top, as they are by default.
pub const SECTIONS: [&str; 7] = ["weather", "buttons", "system", "batteries", "agents", "volume", "notifications"];

/// One list: everything there is in its order, and which of it is hidden.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    names: Vec<&'static str>,
    hidden: Vec<&'static str>,
}

impl Order {
    fn new(stored: &[String], hidden: &[String], all: &'static [&'static str]) -> Self {
        let mut names: Vec<&'static str> = Vec::with_capacity(all.len());
        for name in stored.iter().filter_map(|s| all.iter().find(|a| *a == s)) {
            if !names.contains(name) {
                names.push(name);
            }
        }
        for (i, name) in all.iter().enumerate() {
            if !names.contains(name) {
                // After the one it follows by default.
                let at = all[..i].last().and_then(|before| names.iter().position(|n| n == before)).map_or(0, |at| at + 1);
                names.insert(at, name);
            }
        }
        let mut hidden: Vec<&'static str> = all.iter().filter(|a| hidden.iter().any(|h| h == *a)).copied().collect();
        hidden.sort_unstable();
        Self { names, hidden }
    }

    /// The one stored in `t` under `keys`, its names and those hidden. `off`: hidden by default.
    pub(crate) fn read(t: &toml::Table, [names, hidden]: [&str; 2], all: &'static [&'static str], off: &[&str]) -> Self {
        let hidden = if t.contains_key(hidden) { crate::hidden::list(t, hidden) } else { off.iter().map(|s| s.to_string()).collect() };
        Self::new(&crate::hidden::list(t, names), &hidden, all)
    }

    /// Stores it in `t`, but for what is as it comes.
    pub(crate) fn put(&self, t: &mut toml::Table, keys: [&str; 2], all: &'static [&'static str], off: &[&str]) {
        let default = Self::read(&toml::Table::new(), keys, all, off);
        for (key, value, default) in [(keys[0], &self.names, &default.names), (keys[1], &self.hidden, &default.hidden)] {
            if value == default {
                t.remove(key);
            } else {
                t.insert(key.into(), toml::Value::Array(value.iter().map(|n| toml::Value::String((*n).into())).collect()));
            }
        }
    }

    pub fn names(&self) -> &[&'static str] {
        &self.names
    }

    pub fn shows(&self, name: &str) -> bool {
        !self.hidden.contains(&name)
    }

    /// Hides `name`, or shows it again.
    pub fn toggle(&mut self, name: &'static str) {
        if self.shows(name) { self.hidden.push(name) } else { self.hidden.retain(|h| *h != name) }
        // As it is stored and read back.
        self.hidden.sort_unstable();
    }

    /// Moves `name` to place `to` among those of `seen`, the ones there are on this computer. The
    /// others keep their places beside their neighbours.
    pub fn place(&mut self, name: &'static str, to: usize, seen: &[&'static str]) {
        let rest: Vec<&'static str> = self.names.iter().filter(|n| **n != name && seen.contains(n)).copied().collect();
        self.names.retain(|n| *n != name);
        let at = match rest.get(to) {
            Some(next) => self.names.iter().position(|n| n == next),
            None => rest.last().and_then(|last| self.names.iter().position(|n| n == last)).map(|at| at + 1),
        };
        self.names.insert(at.unwrap_or(0), name);
    }
}

/// The parts that are hidden until they're asked for. They came after others had been hidden and
/// stored, so one that shows is stored too, as "+name".
const ASKED: [&str; 1] = ["agents"];

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub buttons: Order,
    pub sections: Order,
}

impl Default for Layout {
    fn default() -> Self {
        read(&toml::Table::new())
    }
}

const KEYS: [[&str; 2]; 2] = [["control_buttons", "control_buttons_hidden"], ["control_sections", "control_sections_hidden"]];

pub fn read(t: &toml::Table) -> Layout {
    let mut sections = Order::read(t, KEYS[1], &SECTIONS, &ASKED);
    let stored = crate::hidden::list(t, KEYS[1][1]);
    for name in ASKED {
        if sections.shows(name) && !stored.contains(&format!("+{name}")) { sections.toggle(name); }
    }
    Layout { buttons: Order::read(t, KEYS[0], &BUTTONS, &[]), sections }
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
    layout.buttons.put(t, KEYS[0], &BUTTONS, &[]);
    layout.sections.put(t, KEYS[1], &SECTIONS, &ASKED);
    if let Some(hidden) = t.get_mut(KEYS[1][1]).and_then(toml::Value::as_array_mut) {
        hidden.extend(ASKED.iter().filter(|n| layout.sections.shows(n)).map(|n| toml::Value::String(format!("+{n}"))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn a_layout_reads_back_as_it_was_stored() {
        let mut layout = Layout::default();
        layout.buttons.place("modes", 0, &BUTTONS);
        layout.buttons.toggle("night");
        layout.buttons.toggle("awake");
        layout.sections.toggle("system");
        let mut t = table("font = 'Own'");
        put(&mut t, &layout);
        assert_eq!(read(&t), layout);
        assert_eq!(layout.buttons.names()[..2], ["modes", "network"]);
        assert!(!layout.buttons.shows("night") && layout.buttons.shows("modes"));
        // Back to how it comes, the file is as it was.
        put(&mut t, &Layout::default());
        assert_eq!(t, table("font = 'Own'"));
    }

    #[test]
    fn a_part_that_has_to_be_asked_for_stays_hidden_until_then() {
        let mut layout = Layout::default();
        assert!(!layout.sections.shows("agents"));
        // Also for who hid another part before there was this one.
        let mut old = table("control_sections_hidden = ['weather']");
        let read_old = read(&old);
        assert!(!read_old.sections.shows("agents") && !read_old.sections.shows("weather") && read_old.sections.shows("system"));
        put(&mut old, &read_old);
        assert_eq!(read(&old), read_old);
        layout.sections.toggle("agents");
        for hide in [None, Some("weather")] {
            if let Some(name) = hide { layout.sections.toggle(name); }
            let mut t = toml::Table::new();
            put(&mut t, &layout);
            assert_eq!(read(&t), layout);
            assert!(layout.sections.shows("agents"));
        }
    }

    #[test]
    fn unknown_names_go_and_missing_ones_join_where_they_belong() {
        let t = table("control_buttons = ['modes', 'network', 'gone', 'modes', 'quiet']\ncontrol_sections = 'broken'");
        let layout = read(&t);
        assert_eq!(layout.buttons.names(), ["modes", "network", "bluetooth", "quiet", "awake", "night", "keyboard", "power"]);
        assert_eq!(layout.sections, Layout::default().sections);
    }

    #[test]
    fn what_this_computer_lacks_keeps_its_place() {
        let mut order = Layout::default().buttons;
        let seen = ["network", "quiet", "night", "modes"];
        order.place("modes", 1, &seen);
        assert_eq!(order.names(), ["network", "bluetooth", "modes", "quiet", "awake", "night", "keyboard", "power"]);
        order.place("network", 3, &seen);
        assert_eq!(order.names(), ["bluetooth", "modes", "quiet", "awake", "night", "network", "keyboard", "power"]);
    }
}
