//! Profiles and their activation are edited together under the preferences lock.
//! Ordinary desktop preferences always remain the source of inherited values.
use serde::{Deserialize, Serialize};

const KEY: &str = "modes";

pub const ICONS: &[(&str, &str)] = &[
    ("work", "Work"),
    ("person", "Personal"),
    ("sports_esports", "Gaming"),
    ("bed", "Sleep"),
    ("bedtime", "Night"),
    ("movie", "Cinema"),
    ("present_to_all", "Presentation"),
    ("school", "Study"),
    ("headphones", "Music"),
    ("favorite", "Favorite"),
    ("star", "Star"),
];

#[derive(Clone, Debug, PartialEq, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Mode {
    pub name: String,
    pub icon: String,
    pub accent: Option<String>,
    pub wallpaper: Option<String>,
    pub dnd: Option<bool>,
    pub awake: Option<bool>,
    pub night: Option<bool>,
    pub power: Option<String>,
    pub allow: Vec<String>,
    pub pins: Option<Vec<String>>,
    pub triggers: Triggers,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Triggers {
    pub hours: Option<(u16, u16)>,
    pub weekdays: bool,
    pub apps: Vec<String>,
    pub wifi: String,
}

#[derive(Default)]
pub struct Context {
    pub minute: u16,
    pub day: i32,
    pub apps: Vec<String>,
    pub wifi: String,
}

impl Triggers {
    pub fn enabled(&self) -> bool {
        self.hours.is_some() || !self.apps.is_empty() || !self.wifi.is_empty()
    }

    pub fn matches(&self, c: &Context) -> bool {
        let time = self.hours.is_some_and(|(start, end)| {
            if start >= 1440 || end >= 1440 || start == end { return false; }
            // After midnight an overnight interval still belongs to its starting day.
            let late = start > end && c.minute < end;
            let day = if late { (c.day + 5) % 7 + 1 } else { c.day };
            let inside = if start < end { (start..end).contains(&c.minute) } else { late || c.minute >= start };
            inside && (!self.weekdays || (1..=5).contains(&day))
        });
        time || self.apps.iter().any(|a| c.apps.contains(a)) || (!self.wifi.is_empty() && self.wifi == c.wifi)
    }
}

impl Triggers {
    /// What turns the mode on, in a few words: "Weekdays 09:00–17:00 · On Office".
    pub fn summary(&self) -> Option<String> {
        let clock = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
        let mut parts = Vec::new();
        if let Some((from, to)) = self.hours {
            parts.push(format!("{} {}\u{2013}{}", if self.weekdays { "Weekdays" } else { "Daily" }, clock(from), clock(to)));
        }
        if !self.wifi.is_empty() { parts.push(format!("On {}", self.wifi)); }
        if !self.apps.is_empty() { parts.push("With an app open".into()); }
        (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
    }
}

impl Mode {
    pub fn glyph(&self) -> &'static str {
        ICONS.iter().find(|(icon, _)| *icon == self.icon).map_or("star", |p| p.0)
    }
}

fn valid(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) { return Err("Enter a name".into()); }
    Ok(name)
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Modes {
    pub profiles: Vec<Mode>,
    pub active: Option<String>,
    pub last: Option<String>,
    pub until: Option<i64>,
    pub indicator: bool,
    pub automatic: bool,
    pub suppressed: Option<String>,
}

impl Default for Modes {
    fn default() -> Self {
        let gaming = Some(crate::power::PERFORMANCE);
        let profiles = [(0, Some(true), None, None), (1, None, None, None), (2, Some(true), Some(true), gaming), (3, Some(true), Some(false), None)]
            .into_iter().map(|(i, dnd, awake, power)| {
                let (icon, name) = ICONS[i];
                Mode { name: name.into(), icon: icon.into(), dnd, awake, power: power.map(str::to_string), ..Default::default() }
            }).collect();
        Self { profiles, active: None, last: None, until: None, indicator: true, automatic: false, suppressed: None }
    }
}

pub fn now() -> i64 {
    gtk::glib::real_time() / 1_000_000
}

pub fn accent(t: &toml::Table) -> String {
    let base = t.get("ui_accent").and_then(toml::Value::as_str).unwrap_or("wallpaper");
    if !t.contains_key(KEY) { return base.into(); }
    Modes::read(t).map_or_else(|_| base.into(), |m| m.accent(base).into())
}

impl Modes {
    pub fn accent<'a>(&'a self, base: &'a str) -> &'a str {
        self.current().and_then(|m| m.accent.as_deref()).unwrap_or(base)
    }

    pub fn clear(&mut self) {
        self.automatic = false;
        self.active = None;
        self.until = None;
    }

    pub fn read(t: &toml::Table) -> Result<Self, String> {
        let Some(value) = t.get(KEY) else {
            return Ok(Self::default());
        };
        value.clone().try_into().map_err(|e| format!("Invalid modes: {e}"))
    }

    pub fn find(&self, name: &str) -> Option<&Mode> {
        let key = name.to_lowercase();
        self.profiles.iter().find(|m| m.name.to_lowercase() == key)
    }

    pub fn current(&self) -> Option<&Mode> {
        if self.until.is_some_and(|t| t <= now()) {
            return None;
        }
        self.current_raw()
    }

    pub fn current_raw(&self) -> Option<&Mode> {
        let name = self.active.as_ref()?;
        self.profiles.iter().find(|m| &m.name == name)
    }

    pub fn allows_notification(&self, id: &str, quiet: bool, urgent: bool) -> bool {
        !quiet || urgent || self.current_raw().is_some_and(|m| m.allow.iter().any(|app|
            app.trim_end_matches(".desktop").eq_ignore_ascii_case(id.trim_end_matches(".desktop"))))
    }

    /// A manual choice wins. Closing an automatic mode suppresses it until its trigger clears.
    pub fn evaluate(&mut self, c: &Context) -> bool {
        if self.current().is_some() && !self.automatic { return false; }
        let winner = self.profiles.iter().find(|p| p.triggers.matches(c)).map(|p| p.name.clone());
        let dismissed = self.suppressed.as_deref().and_then(|name| self.find(name))
            .is_some_and(|p| p.triggers.matches(c));
        let winner = winner.filter(|name| Some(name) != self.suppressed.as_ref());
        if self.active == winner && self.automatic == winner.is_some() && (dismissed || self.suppressed.is_none()) { return false; }
        if !dismissed { self.suppressed = None; }
        self.clear();
        self.active = winner;
        self.automatic = self.active.is_some();
        true
    }

    pub fn select(&mut self, name: Option<&str>, until: Option<i64>) -> Result<(), String> {
        if let Some(name) = name {
            let m = self.find(name).ok_or("Unknown mode")?;
            self.active = Some(m.name.clone());
            self.automatic = false;
            self.suppressed = None;
            self.last = self.active.clone();
            self.until = until;
        } else {
            if self.automatic { self.suppressed = self.active.clone(); }
            self.clear();
        }
        Ok(())
    }

    pub fn toggle(&mut self, name: Option<&str>) -> Result<(), String> {
        let target = name
            .or(self.active.as_deref())
            .or(self.last.as_deref())
            .or_else(|| self.profiles.first().map(|p| p.name.as_str()))
            .ok_or("Create a mode in Settings")?;
        let selected = self.find(target).ok_or("Unknown mode")?;
        let name = (self.current() != Some(selected)).then(|| selected.name.clone());
        self.select(name.as_deref(), None)
    }

    pub fn rename(&mut self, old: &str, new: &str) -> Result<(), String> {
        let new = valid(new)?;
        if self.find(new).is_some_and(|m| m.name != old) { return Err("That name is already in use".into()); }
        let mode = self.profiles.iter_mut().find(|m| m.name == old).ok_or("This mode was removed")?;
        mode.name = new.into();
        for slot in [&mut self.active, &mut self.last, &mut self.suppressed] {
            if slot.as_deref() == Some(old) { *slot = Some(new.into()); }
        }
        Ok(())
    }

    pub fn remove(&mut self, name: &str) {
        self.profiles.retain(|m| m.name != name);
        if self.active.as_deref() == Some(name) { self.clear(); }
        for slot in [&mut self.last, &mut self.suppressed] {
            if slot.as_deref() == Some(name) { *slot = None; }
        }
    }

    /// Adds a blank mode under the first free "New mode" name and returns that name.
    pub fn add(&mut self) -> String {
        let name = (1..).map(|n| if n == 1 { "New mode".to_string() } else { format!("New mode {n}") })
            .find(|n| self.find(n).is_none()).unwrap_or_default();
        self.profiles.push(Mode { name: name.clone(), icon: "star".into(), ..Default::default() });
        name
    }
}

/// Changes one profile, found by its name, under the preferences lock.
pub fn update(name: &str, change: impl FnOnce(&mut Mode)) -> Result<(), String> {
    edit(|m| {
        change(m.profiles.iter_mut().find(|p| p.name == name).ok_or("This mode was removed")?);
        Ok(())
    })
}

pub fn edit(change: impl FnOnce(&mut Modes) -> Result<(), String>) -> Result<(), String> {
    let mut result = Ok(());
    crate::prefs::edit(|t| {
        let updated = Modes::read(t).and_then(|mut modes| {
            change(&mut modes)?;
            toml::Value::try_from(modes).map_err(|e| e.to_string())
        });
        match updated {
            Ok(value) if t.get(KEY) == Some(&value) => false,
            Ok(value) => {
                t.insert(KEY.into(), value);
                true
            }
            Err(e) => {
                result = Err(e);
                false
            }
        }
    })?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renaming_preserves_deadline_and_deleting_deactivates() {
        let mut modes = Modes::default();
        let end = Some(now() + 3600);
        modes.select(Some("work"), end).unwrap();
        modes.rename("Work", " Deep work ").unwrap();
        assert_eq!(modes.current().map(|m| m.name.as_str()), Some("Deep work"));
        assert_eq!((modes.last.as_deref(), modes.until), (Some("Deep work"), end));
        modes.remove("Deep work");
        assert_eq!((modes.active, modes.last, modes.until), (None, None, None));
    }

    #[test]
    fn allowed_and_urgent_notifications_pass_do_not_disturb() {
        let mut m = Modes::default();
        m.profiles[0].allow.push("org.example.Chat.desktop".into());
        m.select(Some("Work"), None).unwrap();
        assert!(m.allows_notification("org.example.Chat", true, false));
        assert!(!m.allows_notification("Mail", true, false));
        assert!(m.allows_notification("Mail", true, true));
        assert!(m.allows_notification("Mail", false, false));
    }

    #[test]
    fn modes_round_trip_apps_rules_and_empty_custom_dock() {
        let mut modes = Modes::default();
        let m = &mut modes.profiles[0];
        m.triggers.hours = Some((540, 1020));
        m.triggers.apps.push("editor.desktop".into());
        m.pins = Some(Vec::new());
        let text = toml::to_string_pretty(&modes).unwrap();
        assert_eq!(toml::from_str::<Modes>(&text).unwrap(), modes);
    }

    #[test]
    fn overnight_weekdays_belong_to_the_day_the_interval_started() {
        let t = Triggers { hours: Some((1320, 360)), weekdays: true, ..Default::default() };
        assert!(t.matches(&Context { minute: 359, day: 6, ..Default::default() }));
        assert!(!t.matches(&Context { minute: 360, day: 6, ..Default::default() }));
        assert!(!t.matches(&Context { minute: 35, day: 1, ..Default::default() }));
    }

    #[test]
    fn manual_choices_and_dismissal_override_automation() {
        let mut m = Modes::default();
        m.profiles[0].triggers.wifi = "Office".into();
        m.profiles[1].triggers.wifi = "Office".into();
        let on = Context { wifi: "Office".into(), ..Default::default() };
        assert!(m.evaluate(&on));
        assert_eq!(m.active.as_deref(), Some("Work"));
        m.select(None, None).unwrap();
        assert!(!m.evaluate(&on));
        assert!(m.evaluate(&Context::default()));
        assert!(m.evaluate(&on));
        m.select(Some("Sleep"), None).unwrap();
        assert!(!m.evaluate(&on));
        assert_eq!(m.active.as_deref(), Some("Sleep"));
    }

    #[test]
    fn a_manual_timer_that_expired_while_offline_does_not_block_automation() {
        let mut m = Modes::default();
        m.profiles[0].triggers.wifi = "Office".into();
        m.select(Some("Sleep"), Some(now() - 1)).unwrap();
        assert!(m.evaluate(&Context { wifi: "Office".into(), ..Default::default() }));
        assert_eq!(m.active.as_deref(), Some("Work"));
        assert!(m.automatic);
        assert_eq!(m.until, None);
    }

    #[test]
    fn a_dismissed_mode_stays_off_across_a_higher_priority_trigger() {
        let mut m = Modes::default();
        m.profiles[0].triggers.apps.push("editor.desktop".into());
        m.profiles[1].triggers.wifi = "Home".into();
        let mut c = Context { wifi: "Home".into(), ..Default::default() };
        assert!(m.evaluate(&c));
        m.select(None, None).unwrap();
        c.apps.push("editor.desktop".into());
        assert!(m.evaluate(&c));
        c.apps.clear();
        assert!(m.evaluate(&c));
        assert_eq!(m.active, None);
        assert!(!m.evaluate(&c));
    }

    #[test]
    fn duplicates_and_blank_names_leave_the_list_unchanged() {
        let mut modes = Modes::default();
        assert!(modes.rename("Personal", "wOrK").is_err());
        assert!(modes.rename("Personal", "  ").is_err());
        assert!(modes.rename("Gone", "Other").is_err());
        assert_eq!(modes, Modes::default());
        modes.rename("Work", "WORK").unwrap();
        assert_eq!(modes.profiles[0].name, "WORK");
    }

    #[test]
    fn new_modes_get_the_first_free_name_and_a_rule_summary() {
        let mut modes = Modes::default();
        assert_eq!(modes.add(), "New mode");
        assert_eq!(modes.add(), "New mode 2");
        let mut t = Triggers { hours: Some((540, 1020)), weekdays: true, ..Default::default() };
        assert_eq!(t.summary().as_deref(), Some("Weekdays 09:00\u{2013}17:00"));
        t.wifi = "Office".into();
        assert_eq!(t.summary().as_deref(), Some("Weekdays 09:00\u{2013}17:00 \u{b7} On Office"));
        assert_eq!(Triggers::default().summary(), None);
    }

    #[test]
    fn expired_profile_inherits_the_base_accent() {
        let mut modes = Modes::default();
        modes.profiles[0].accent = Some("#ff6b6b".into());
        let mut t = toml::Table::new();
        t.insert("ui_accent".into(), "#4fb3ff".into());
        for (until, want) in [(None, "#ff6b6b"), (Some(now() - 1), "#4fb3ff")] {
            modes.select(Some("Work"), until).unwrap();
            t.insert("modes".into(), toml::Value::try_from(&modes).unwrap());
            assert_eq!(accent(&t), want);
            assert_eq!(t["ui_accent"].as_str(), Some("#4fb3ff"));
        }
    }
}
