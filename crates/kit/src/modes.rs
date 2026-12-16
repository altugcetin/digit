//! Profiles and their activation are edited together under the preferences lock.
//! Ordinary desktop preferences always remain the source of inherited values.
use serde::{Deserialize, Serialize};

const KEY: &str = "modes";

pub const ICONS: &[(&str, &str)] = &[
    ("work", "Work"),
    ("person", "Personal"),
    ("sports_esports", "Gaming"),
    ("bedtime", "Sleep"),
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
    pub color: String,
    pub accent: Option<String>,
    pub wallpaper: Option<String>,
    pub dnd: Option<bool>,
    pub awake: Option<bool>,
    pub night: Option<bool>,
    pub power: Option<String>,
    pub brightness: Option<u8>,
    pub display_off: Option<u16>,
    pub volume: Option<u8>,
    pub mute_mic: bool,
    pub output: Option<String>,
    pub allow: Vec<String>,
    pub privacy: bool,
    pub pins: Option<Vec<String>>,
    pub launch: Vec<String>,
    pub workspace: Option<u8>,
    pub focus: Option<u16>,
    pub rest: u16,
    pub triggers: Triggers,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Triggers {
    pub hours: Option<(u16, u16)>,
    pub weekdays: bool,
    pub apps: Vec<String>,
    pub wifi: String,
    pub external: bool,
    pub fullscreen: bool,
    pub battery: Option<u8>,
    pub recording: bool,
    pub sharing: bool,
}

#[derive(Default)]
pub struct Context {
    pub minute: u16,
    pub day: i32,
    pub apps: Vec<String>,
    pub wifi: String,
    pub external: bool,
    pub fullscreen: bool,
    pub battery: Option<u8>,
    pub recording: bool,
    pub sharing: bool,
}

impl Triggers {
    pub fn enabled(&self) -> bool {
        self.hours.is_some() || !self.apps.is_empty() || !self.wifi.is_empty() || self.external
            || self.fullscreen || self.battery.is_some() || self.recording || self.sharing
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
            || self.external && c.external || self.fullscreen && c.fullscreen || self.recording && c.recording
            || self.sharing && c.sharing || self.battery.zip(c.battery).is_some_and(|(limit, level)| level <= limit)
    }
}

impl Mode {
    pub fn glyph(&self) -> &'static str {
        ICONS.iter().find(|(icon, _)| *icon == self.icon).map_or("star", |p| p.0)
    }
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
    pub break_at: Option<i64>,
}

impl Default for Modes {
    fn default() -> Self {
        let profiles = [
            (0, 5, Some(true), None),
            (1, 4, None, None),
            (2, 6, Some(true), Some(true)),
            (3, 7, Some(true), Some(false)),
            (4, 2, Some(true), Some(true)),
            (5, 1, Some(true), Some(true)),
        ].into_iter().map(|(i, c, dnd, awake): (usize, usize, _, _)| {
            let (icon, name) = ICONS[i];
            Mode { name: name.into(), icon: icon.into(), color: crate::style::ACCENTS[c].0.into(), dnd, awake, ..Default::default() }
        }).collect();
        Self { profiles, active: None, last: None, until: None, indicator: true, automatic: false, suppressed: None, break_at: None }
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
        self.break_at = None;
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

    pub fn private(&self) -> bool {
        self.current_raw().is_some_and(|m| m.privacy)
    }

    pub fn allows_notification(&self, id: &str, quiet: bool, urgent: bool) -> bool {
        if self.private() { return false; }
        !quiet || urgent || self.current_raw().is_some_and(|m| m.allow.iter().any(|app|
            app.trim_end_matches(".desktop").eq_ignore_ascii_case(id.trim_end_matches(".desktop"))))
    }

    pub fn countdown(&self, at: i64) -> Option<(bool, i64)> {
        let pause = self.break_at?;
        let resting = at >= pause;
        let end = if resting { self.until? } else { pause };
        Some((resting, (end - at).max(0)))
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
            let name = m.name.clone();
            let pause = m.focus.filter(|_| until.is_none()).map(|n| now() + i64::from(n) * 60);
            let end = pause.map(|p| p + i64::from(m.rest) * 60);
            self.automatic = false;
            self.suppressed = None;
            self.break_at = pause;
            self.active = Some(name);
            self.last = self.active.clone();
            self.until = until.or(end);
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

    pub fn replace(&mut self, old: Option<&Mode>, new: Option<Mode>) -> Result<(), String> {
        if let Some(m) = &new {
            if m.name.trim().is_empty() || m.name.chars().any(char::is_control) {
                return Err("Enter a name".into());
            }
            if let Some(other) = self.find(&m.name)
                && Some(other) != old
            {
                return Err("That name is already in use".into());
            }
        }
        if let Some(old) = old {
            let i = self
                .profiles
                .iter()
                .position(|m| m == old)
                .ok_or("This mode changed. Reopen the editor.")?;
            let next = new.as_ref().map(|m| m.name.clone());
            if self.active.as_ref() == Some(&old.name) {
                self.active = next.clone();
                if next.is_none() { self.clear(); }
            }
            if self.suppressed.as_ref() == Some(&old.name) { self.suppressed = next.clone(); }
            if self.last.as_ref() == Some(&old.name) {
                self.last = next;
            }
            if let Some(new) = new {
                self.profiles[i] = new;
            } else {
                self.profiles.remove(i);
            }
        } else if let Some(new) = new {
            self.profiles.push(new);
        }
        Ok(())
    }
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
        let old = modes.current().unwrap().clone();
        let new = Mode {
            name: "Deep work".into(),
            ..old.clone()
        };
        modes.replace(Some(&old), Some(new.clone())).unwrap();
        assert_eq!(modes.current(), Some(&new));
        assert_eq!(modes.until, end);
        modes.replace(Some(&new), None).unwrap();
        assert_eq!((modes.active, modes.last, modes.until), (None, None, None));
    }
    #[test]
    fn privacy_wins_over_urgent_and_allowed_notifications() {
        let mut m = Modes::default();
        m.profiles[0].allow.push("org.example.Chat.desktop".into());
        m.select(Some("Work"), None).unwrap();
        assert!(m.allows_notification("org.example.Chat", true, false));
        assert!(!m.allows_notification("Mail", true, false));
        assert!(m.allows_notification("Mail", true, true));
        m.profiles[0].privacy = true;
        assert!(!m.allows_notification("org.example.Chat", false, true));
    }

    #[test]
    fn modes_round_trip_apps_rules_and_empty_custom_dock() {
        let mut modes = Modes::default();
        let m = &mut modes.profiles[0];
        m.triggers.hours = Some((540, 1020));
        m.triggers.apps.push("editor.desktop".into());
        m.pins = Some(Vec::new());
        m.volume = Some(0);
        m.launch.push("terminal.desktop".into());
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
        m.profiles[0].triggers.sharing = true;
        m.profiles[1].triggers.sharing = true;
        let on = Context { sharing: true, ..Default::default() };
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
        m.profiles[0].triggers.external = true;
        m.select(Some("Sleep"), Some(now() - 1)).unwrap();
        assert!(m.evaluate(&Context { external: true, ..Default::default() }));
        assert_eq!(m.active.as_deref(), Some("Work"));
        assert!(m.automatic);
        assert_eq!(m.until, None);
    }

    #[test]
    fn a_dismissed_mode_stays_off_across_a_higher_priority_trigger() {
        let mut m = Modes::default();
        m.profiles[0].triggers.recording = true;
        m.profiles[1].triggers.wifi = "Home".into();
        let mut c = Context { wifi: "Home".into(), ..Default::default() };
        assert!(m.evaluate(&c));
        m.select(None, None).unwrap();
        c.recording = true;
        assert!(m.evaluate(&c));
        c.recording = false;
        assert!(m.evaluate(&c));
        assert_eq!(m.active, None);
        assert!(!m.evaluate(&c));
    }

    #[test]
    fn focus_timer_has_one_break_and_an_explicit_duration_wins() {
        let mut m = Modes::default();
        m.profiles[0].focus = Some(25);
        m.profiles[0].rest = 5;
        m.select(Some("work"), None).unwrap();
        let pause = m.break_at.unwrap();
        assert_eq!(m.countdown(pause - 1), Some((false, 1)));
        assert_eq!(m.countdown(pause), Some((true, 300)));
        m.select(Some("work"), Some(pause)).unwrap();
        assert_eq!(m.countdown(pause), None);
    }

    #[test]
    fn duplicates_and_stale_edits_leave_the_list_unchanged() {
        let mut modes = Modes::default();
        let old = modes.profiles[0].clone();
        let duplicate = Mode {
            name: "wOrK".into(),
            ..old.clone()
        };
        assert!(modes.replace(None, Some(duplicate)).is_err());
        assert_eq!(modes, Modes::default());
        modes.replace(Some(&old), None).unwrap();
        let deleted = modes.clone();
        assert!(modes.replace(Some(&old), Some(old.clone())).is_err());
        assert_eq!(modes, deleted);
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
