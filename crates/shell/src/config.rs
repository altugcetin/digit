pub use kit::config::{Config, Dock};
use kit::config::SCREEN_CORNER;
use std::path::PathBuf;

/// The radius the screen corners are drawn with, in pixels; 0 when they're off.
fn screen_radius(c: &Config) -> f64 {
    if !c.screen_round {
        return 0.0;
    }
    let r = if c.screen_round_follow { SCREEN_CORNER * kit::style::roundness(c.ui_round) } else { c.screen_corners };
    r.clamp(4.0, 40.0).round()
}

#[derive(Clone, Debug, PartialEq)]
pub struct DockPrefs {
    pub mode: String,
    pub side: String,
    pub size: f64,
    pub magnify: f64,
    pub output: Option<String>,
    pub running: bool,
    pub drag_to_open: bool,
    pub trash: bool,
    pub recent: bool,
    pub trash_reveal: bool,
    pub badges: bool,
    pub icons: String,
    pub apps: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub modes: kit::modes::Modes,
    pub dock: DockPrefs,
    pub surface: String,
    pub hover: bool,
    pub switcher_pictures: bool,
    pub corners: [kit::corners::Panel; 4],
    pub primary_monitor: String,
    /// The screens whose hot corners are their own, by connector.
    pub monitor_corners: std::collections::BTreeMap<String, [kit::corners::Panel; 4]>,
    pub icon_theme: Option<String>,
    pub style: String,
    /// Extra space the shell reserves under the floating island when the compositor's own gap is
    /// smaller than the Tight preset's, so None and Tight leave windows the same distance below it.
    pub under: f64,
    /// The compositor's space between the screen edge and windows: Hyprland's outer gap, niri's
    /// single gap (twice the inner one).
    pub edge_gap: f64,
    pub menubar: bool,
    pub menubar_app_icon: bool,
    pub menubar_look: String,
    pub bar_hide: kit::barhide::Hide,
    /// The bar's left and right lie on a piece like the notch's own.
    pub bar_solid: bool,
    pub bar_spaces: bool,
    /// The workspace pill shows in the notch, in place of the clock, while switching.
    pub notch_spaces: bool,
    pub call: String,
    pub call_apps: Vec<String>,
    pub media: kit::players::Filter,
    pub idle_lock: f64,
    pub idle_off: f64,
    pub idle_sleep: f64,
    pub lock_on_sleep: bool,
    pub lock_at_login: bool,
    pub lock_keyring: bool,
    pub night_light: String,
    pub night_temp: f64,
    pub night_from: String,
    pub night_to: String,
    pub weather_city: String,
    pub weather_unit: String,
    pub clock: String,
    pub desktop_widget: String,
    pub desktop_icons: bool,
    pub desktop_folder_preview: bool,
    pub desktop_thumbnails: bool,
    pub desktop_battery: String,
    pub apps_hidden: Vec<String>,
    pub apps_shown: Vec<String>,
    pub desktop_media: String,
    pub desktop_weather: String,
    pub desktop_system: String,
    pub desktop_screentime: String,
    pub desktop_agents: String,
    pub desktop_lyrics: String,
    pub desktop_screens: toml::Table,
    /// What each desktop widget shows: the clock's date and weather, the batteries' levels and
    /// the media controls; and whether each sits on a card of its own.
    pub desktop_clock_date: bool,
    pub desktop_clock_weather: bool,
    pub desktop_battery_levels: bool,
    pub desktop_media_controls: bool,
    pub desktop_clock_bg: bool,
    /// Draws the desktop's text through cairo (see `draw::rasterized`). Off unless asked for.
    pub desktop_raster: bool,
    /// The clock's digits roll and the widgets' values glide as they change. On unless turned off.
    pub desktop_motion: bool,
    /// Unlocking clears the wallpaper and settles the clock onto the desktop. On unless turned off.
    pub lock_motion: bool,
    /// Counts how long each app has the focus (see `screentime`). On unless turned off.
    pub screen_time: bool,
    /// Keeps each device's battery level over time (see `batterylog`). On unless turned off.
    pub battery_history: bool,
    /// Keeps the last hour of the system's load (see `sysmon`). On unless turned off.
    pub system_history: bool,
    pub desktop_battery_bg: bool,
    pub desktop_media_bg: bool,
    pub desktop_weather_bg: bool,
    pub desktop_system_bg: bool,
    /// Which rings the System widget shows: CPU, memory, GPU and temperature, each on unless
    /// turned off.
    pub desktop_system_cpu: bool,
    pub desktop_system_memory: bool,
    pub desktop_system_gpu: bool,
    pub desktop_system_temp: bool,
    pub desktop_system_net: bool,
    pub desktop_screentime_bg: bool,
    pub desktop_agents_bg: bool,
    /// Looks each song's lyrics up on lrc.red, unless they're in a file beside it. On unless turned off.
    pub desktop_lyrics_online: bool,
    pub desktop_lyrics_beat: bool,
    pub desktop_lyrics_alone: bool,
    pub desktop_lyrics_tiled: bool,
    pub desktop_glow: bool,
    pub desktop_snow: bool,
    pub desktop_snow_weather: bool,
    pub desktop_clock_ink: String,
    pub desktop_battery_ink: String,
    pub desktop_media_ink: String,
    pub desktop_weather_ink: String,
    pub desktop_system_ink: String,
    pub desktop_screentime_ink: String,
    pub desktop_agents_ink: String,
    pub desktop_sizes: toml::Table,
    pub desktop_fonts: toml::Table,
    pub desktop_cards: toml::Table,
    /// The screen-corner radius in pixels, already resolved from on/off and roundness; 0 is off.
    pub screen_corners: f64,
    pub tray: bool,
    pub mic_guard: bool,
    pub fullscreen_edges: bool,
    /// Volume, brightness and other short notices come down over a fullscreen app.
    pub fullscreen_peeks: bool,
    /// The battery in the bar shows its percentage inside it.
    pub battery_percent: bool,
    /// Control Center opens under the bar button that opened it, not in its hot corner.
    pub control_follows_button: bool,
    /// Spotlight draws a caret that glides between positions and blinks softly.
    pub smooth_caret: bool,
    /// Settings > Apps: corner roundness and card surface, shared with the shell's panels.
    pub ui_round: f64,
    pub ui_surface: String,
    pub ui_accent: String,
    /// The notch follows the app roundness unless told otherwise.
    pub notch_round_follow: bool,
    pub notch_round: f64,
    /// How each panel closes: "leave" when the pointer leaves it, "click" on a click elsewhere.
    pub notch_close: String,
    pub spaces_close: String,
    /// How workspaces open: as `overview::Style` reads it, in a "panel", or in "niri"'s own overview.
    pub spaces_style: String,
    pub spaces_always: i64,
    pub control_close: String,
    pub calendar_close: String,
    pub calendars: Vec<String>,
}

impl From<&Config> for Prefs {
    fn from(c: &Config) -> Self {
        let dock = DockPrefs {
            mode: c.dock_mode.clone(),
            side: c.dock_side.clone(),
            size: c.dock_size,
            magnify: c.dock_magnify,
            output: c.dock_output.clone(),
            running: c.dock_running,
            drag_to_open: c.dock_drag_to_open,
            trash: c.dock_trash,
            recent: c.dock_recent,
            trash_reveal: c.dock_trash_reveal,
            badges: c.dock_badges,
            icons: c.dock_icons.clone(),
            apps: c.dock_apps,
        };
        let mut modes = c.modes.clone();
        // Discard an expired activation even if its cleanup write failed or the shell was stopped.
        if modes.current().is_none() { modes.clear(); }
        let ui_accent = modes.accent(&c.ui_accent).to_owned();
        Self {
            modes,
            dock,
            surface: c.surface.clone(),
            hover: c.hover,
            switcher_pictures: c.switcher_pictures,
            corners: kit::corners::read(&[
                ("corner_top_left".into(), toml::Value::String(c.corner_top_left.clone())),
                ("corner_top_right".into(), toml::Value::String(c.corner_top_right.clone())),
                ("corner_bottom_left".into(), toml::Value::String(c.corner_bottom_left.clone())),
                ("corner_bottom_right".into(), toml::Value::String(c.corner_bottom_right.clone())),
            ].into_iter().collect()),
            primary_monitor: c.primary_monitor.clone(),
            monitor_corners: kit::corners::monitors(&[(kit::corners::MONITORS.to_string(), toml::Value::Table(c.monitor_corners.clone()))].into_iter().collect()).into_iter().collect(),
            icon_theme: c.icon_theme.clone(),
            style: c.notch_style.clone(),
            under: under_island(c.hypr_gaps_in, c.hypr_gaps_out, kit::wm::which() == kit::wm::Wm::Niri),
            edge_gap: edge_gap(c.hypr_gaps_in, c.hypr_gaps_out, kit::wm::which() == kit::wm::Wm::Niri),
            menubar: c.menubar,
            menubar_app_icon: c.menubar_app_icon,
            menubar_look: c.menubar_look.clone(),
            bar_hide: kit::barhide::Hide::new(&c.menubar_mode, &c.menubar_hide),
            bar_solid: c.menubar_solid,
            bar_spaces: c.menubar_spaces == "always",
            notch_spaces: c.menubar_spaces == "notch",
            call: c.notch_call.clone(),
            call_apps: c.call_apps.clone(),
            media: kit::players::Filter::new(&c.media_filter, &c.media_blocked, &c.media_allowed),
            idle_lock: c.idle_lock,
            idle_off: c.idle_off,
            idle_sleep: c.idle_sleep,
            lock_on_sleep: c.lock_on_sleep,
            lock_at_login: c.lock_at_login,
            lock_keyring: c.lock_keyring,
            night_light: c.night_light.clone(),
            night_temp: c.night_temp,
            night_from: c.night_from.clone(),
            night_to: c.night_to.clone(),
            weather_city: c.weather_city.clone(),
            weather_unit: c.weather_unit.clone(),
            clock: c.clock.clone(),
            desktop_widget: c.desktop_widget.clone(),
            desktop_icons: c.desktop_icons,
            desktop_folder_preview: c.desktop_folder_preview,
            desktop_thumbnails: c.desktop_thumbnails,
            desktop_battery: c.desktop_battery.clone(),
            apps_hidden: c.apps_hidden.clone(),
            apps_shown: c.apps_shown.clone(),
            desktop_media: c.desktop_media.clone(),
            desktop_weather: c.desktop_weather.clone(),
            desktop_system: c.desktop_system.clone(),
            desktop_screentime: c.desktop_screentime.clone(),
            desktop_agents: c.desktop_agents.clone(),
            desktop_lyrics: c.desktop_lyrics.clone(),
            desktop_screens: c.desktop_screens.clone(),
            desktop_clock_date: c.desktop_clock_date,
            desktop_clock_weather: c.desktop_clock_weather,
            desktop_battery_levels: c.desktop_battery_levels,
            desktop_media_controls: c.desktop_media_controls,
            desktop_clock_bg: c.desktop_clock_bg,
            desktop_raster: c.desktop_raster,
            desktop_motion: c.desktop_motion,
            lock_motion: c.lock_motion,
            screen_time: c.screen_time,
            battery_history: c.battery_history,
            system_history: c.system_history,
            desktop_battery_bg: c.desktop_battery_bg,
            desktop_media_bg: c.desktop_media_bg,
            desktop_weather_bg: c.desktop_weather_bg,
            desktop_system_bg: c.desktop_system_bg,
            desktop_system_cpu: c.desktop_system_cpu,
            desktop_system_memory: c.desktop_system_memory,
            desktop_system_gpu: c.desktop_system_gpu,
            desktop_system_temp: c.desktop_system_temp,
            desktop_system_net: c.desktop_system_net,
            desktop_screentime_bg: c.desktop_screentime_bg,
            desktop_agents_bg: c.desktop_agents_bg,
            desktop_lyrics_online: c.desktop_lyrics_online,
            desktop_lyrics_beat: c.desktop_lyrics_beat,
            desktop_lyrics_alone: c.desktop_lyrics_alone,
            desktop_lyrics_tiled: c.desktop_lyrics_tiled,
            desktop_glow: c.desktop_glow,
            desktop_snow: c.desktop_snow,
            desktop_snow_weather: c.desktop_snow_weather,
            desktop_clock_ink: c.desktop_clock_ink.clone(),
            desktop_battery_ink: c.desktop_battery_ink.clone(),
            desktop_media_ink: c.desktop_media_ink.clone(),
            desktop_weather_ink: c.desktop_weather_ink.clone(),
            desktop_system_ink: c.desktop_system_ink.clone(),
            desktop_screentime_ink: c.desktop_screentime_ink.clone(),
            desktop_agents_ink: c.desktop_agents_ink.clone(),
            desktop_sizes: c.desktop_sizes.clone(),
            desktop_fonts: c.desktop_fonts.clone(),
            desktop_cards: c.desktop_cards.clone(),
            screen_corners: screen_radius(c),
            tray: c.tray,
            mic_guard: c.mic_guard,
            fullscreen_edges: c.fullscreen_edges,
            fullscreen_peeks: c.fullscreen_peeks,
            battery_percent: c.battery_percent,
            control_follows_button: c.control_follows_button,
            smooth_caret: c.smooth_caret,
            ui_round: c.ui_round,
            ui_surface: c.ui_surface.clone(),
            ui_accent,
            notch_round_follow: c.notch_round_follow,
            notch_round: c.notch_round,
            notch_close: c.notch_close.clone(),
            spaces_close: c.spaces_close.clone(),
            spaces_style: c.spaces_style.clone(),
            spaces_always: c.spaces_always.clamp(0, 10),
            control_close: c.control_close.clone(),
            calendar_close: c.calendar_close.clone(),
            calendars: c.calendars.clone(),
        }
    }
}

pub const VOICE: [&str; 24] = [
    "discord", "vesktop", "webcord", "legcord", "armcord", "equibop", "telegram", "signal", "zoom", "teams", "skype", "slack", "element", "whatsapp", "mumble", "teamspeak", "jitsi", "viber", "jami", "linphone", "dino", "fractal", "nheko", "revolt",
];

impl Prefs {
    /// The System widget's rings it shows, by their place in `syschart::RINGS`, the
    /// network (`syschart::NET`) last.
    pub fn system_rings(&self) -> Vec<usize> {
        [self.desktop_system_cpu, self.desktop_system_memory, self.desktop_system_gpu, self.desktop_system_temp, self.desktop_system_net].iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i).collect()
    }

    /// Where each desktop widget sits on the screen `output` (see `kit::deskwidget::places`).
    pub fn places_on(&self, output: &str, primary: bool) -> [String; 8] {
        let main = [&self.desktop_widget, &self.desktop_battery, &self.desktop_media, &self.desktop_weather, &self.desktop_system, &self.desktop_screentime, &self.desktop_lyrics, &self.desktop_agents].map(|p| p.clone());
        kit::deskwidget::places_from(&main, &self.desktop_screens, output, primary)
    }

    /// How much larger or smaller than as designed `widget` is drawn (see `kit::deskwidget`).
    pub fn size_of(&self, widget: &str) -> f64 {
        kit::deskwidget::size_from(&self.desktop_sizes, widget)
    }

    /// The family `widget`'s text is drawn in, "" for the shell's own (see `kit::deskwidget::FONTS`).
    pub fn font_of(&self, widget: &str) -> String {
        kit::deskwidget::font_from(&self.desktop_fonts, widget)
    }

    /// How light `widget`'s card is drawn (see `kit::deskwidget::CARDS`).
    pub fn tone_of(&self, widget: &str) -> kit::deskwidget::Tone {
        kit::deskwidget::tone_from(&self.desktop_cards, widget)
    }

    /// The hot corners of the screen `output`: its own, or the shared ones.
    pub fn corners_on(&self, output: &str) -> [kit::corners::Panel; 4] {
        self.monitor_corners.get(output).copied().unwrap_or(self.corners)
    }

    pub fn wide(&self, cfg: &Config) -> bool {
        cfg.dock == Dock::Screen && self.style == "bar"
    }

    pub fn voice(&self, who: &str) -> bool {
        let who = who.to_lowercase();
        if who.is_empty() {
            return false;
        }
        if !self.call_apps.is_empty() {
            return self.call_apps.iter().any(|a| !a.is_empty() && who.contains(&a.to_lowercase()));
        }
        VOICE.iter().any(|a| who.contains(a))
    }

    pub fn calls(&self, who: &str) -> bool {
        let who = who.to_lowercase();
        match self.call.as_str() {
            "off" => false,
            "any" => true,
            _ if !self.call_apps.is_empty() => self.call_apps.iter().any(|a| !a.is_empty() && who.contains(&a.to_lowercase())),
            _ => VOICE.iter().any(|a| who.contains(a)),
        }
    }
}

/// The smallest space between the floating island and windows: the Tight gap preset's.
pub const UNDER_ISLAND: f64 = 4.0;

/// What the shell adds under the island on top of the compositor's edge gap (Hyprland's outer
/// gap; niri's single gap, twice the inner one) so windows never come closer than `UNDER_ISLAND`.
pub fn under_island(gaps_in: f64, gaps_out: f64, niri: bool) -> f64 {
    let gap = if niri { gaps_in * 2.0 } else { gaps_out };
    if gap.is_finite() { (UNDER_ISLAND - gap.max(0.0)).max(0.0) } else { 0.0 }
}

/// How far the compositor keeps windows from the screen edge.
pub fn edge_gap(gaps_in: f64, gaps_out: f64, niri: bool) -> f64 {
    let gap = if niri { gaps_in * 2.0 } else { gaps_out };
    if gap.is_finite() { gap.max(0.0) } else { 0.0 }
}

pub fn dir() -> PathBuf {
    gtk::glib::user_config_dir().join("digit")
}

pub fn settings(page: &str, cfg: &Config) {
    let page = if page.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '/' | '-')) { page } else { "overview" };
    let argv: [&std::ffi::OsStr; 2] = ["digit-settings".as_ref(), page.as_ref()];
    if gtk::gio::Subprocess::newv(&argv, gtk::gio::SubprocessFlags::STDOUT_SILENCE | gtk::gio::SubprocessFlags::STDERR_SILENCE).is_err() {
        edit(cfg);
    }
}

pub fn edit(cfg: &Config) {
    use gtk::prelude::*;
    let path = dir().join("config.toml");
    if !path.exists() {
        if let Ok(text) = toml::to_string_pretty(cfg) {
            let _ = kit::atomic::write(&path, text);
        }
    }
    let uri = gtk::gio::File::for_path(&path).uri();
    let context = gtk::gio::AppLaunchContext::new();
    crate::apps::prepare(&context);
    let _ = gtk::gio::AppInfo::launch_default_for_uri(&uri, Some(&context));
}

thread_local! {
    static LAST: std::cell::RefCell<Config> = std::cell::RefCell::new(Config::default());
    /// The settings file as last loaded, for the settings `Config` has no field for.
    static TABLE: std::cell::RefCell<std::rc::Rc<toml::Table>> = std::cell::RefCell::new(std::rc::Rc::new(toml::Table::new()));
}

/// The settings as the shell last loaded them (see `load`), without reading the file again. Off
/// the main thread, where nothing is loaded, it reads the file.
pub fn table() -> std::rc::Rc<toml::Table> {
    if gtk::glib::MainContext::default().is_owner() {
        TABLE.with(|t| t.borrow().clone())
    } else {
        std::rc::Rc::new(kit::prefs::read())
    }
}

/// Saves one setting; [`table`] has it at once, before the change to the file is heard of.
pub fn put(key: &str, value: toml::Value) -> Result<(), String> {
    kit::prefs::set(key, value.clone())?;
    TABLE.with(|t| {
        let mut table = toml::Table::clone(&t.borrow());
        table.insert(key.into(), value);
        *t.borrow_mut() = std::rc::Rc::new(table);
    });
    Ok(())
}

#[cfg(test)]
fn update(last: &mut Config, text: &str) -> Result<(), toml::de::Error> {
    *last = toml::from_str(text)?;
    Ok(())
}

pub fn load() -> Config {
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        if let Some((config, table)) = kit::prefs::load() {
            *last = config;
            TABLE.with(|t| *t.borrow_mut() = std::rc::Rc::new(table));
        }
        last.clone()
    })
}

#[cfg(test)]
mod persistence_tests {
    use super::*;

    #[test]
    fn mode_overrides_expire_without_replacing_the_saved_accent() {
        let mut config: Config = toml::from_str("ui_accent = '#ff6b6b'").unwrap();
        config.modes.profiles[0].accent = Some("#4fb3ff".into());
        config.modes.select(Some("work"), None).unwrap();
        assert_eq!(Prefs::from(&config).ui_accent, "#4fb3ff");
        config.modes.until = Some(kit::modes::now() - 1);
        let restored = Prefs::from(&config);
        assert_eq!(restored.ui_accent, "#ff6b6b");
        assert!(restored.modes.current_raw().is_none());
        assert_eq!(restored.modes.last.as_deref(), Some("Work"));
    }

    #[test]
    fn dock_drag_to_open_is_off_until_turned_on() {
        let old: Config = toml::from_str("dock_side = 'left'").unwrap();
        assert!(!Prefs::from(&old).dock.drag_to_open);
        let on: Config = toml::from_str("dock_drag_to_open = true").unwrap();
        assert!(Prefs::from(&on).dock.drag_to_open);
    }

    #[test]
    fn no_gaps_keep_the_tight_space_under_the_island() {
        assert_eq!(under_island(0.0, 0.0, false), 4.0);
        assert_eq!(under_island(2.0, 4.0, false), 0.0);
        assert_eq!(under_island(4.0, 8.0, false), 0.0);
        assert_eq!(under_island(0.0, 0.0, true), 4.0);
        assert_eq!(under_island(2.0, 4.0, true), 0.0);
        assert_eq!(under_island(0.0, f64::NAN, false), 0.0);
    }

    #[test]
    fn screen_corners_toggle_follow_roundness_or_keep_their_own_radius() {
        let radius = |text: &str| screen_radius(&toml::from_str::<Config>(text).unwrap());
        assert_eq!(radius(""), 0.0);
        assert_eq!(radius("screen_round = true"), 12.0);
        assert_eq!(radius("screen_round = true\nui_round = 1.3"), 16.0);
        assert_eq!(radius("screen_round = true\nui_round = 1.6"), 16.0);
        assert_eq!(radius("screen_round = true\nui_round = 0.15"), 4.0);
        assert_eq!(radius("screen_round = true\nscreen_round_follow = false"), 12.0);
        assert_eq!(radius("screen_round = true\nscreen_round_follow = false\nscreen_corners = 18.0"), 18.0);
        assert_eq!(radius("screen_round = false\nscreen_corners = 18.0"), 0.0);
    }

    #[test]
    fn trash_and_recent_default_on_and_change_dock_preferences() {
        let mut config: Config = toml::from_str("").unwrap();
        let before = Prefs::from(&config).dock;
        assert!(config.dock_trash && config.dock_recent && before.trash && before.recent);
        update(&mut config, "dock_trash = false").unwrap();
        let trash_off = Prefs::from(&config).dock;
        assert!(!trash_off.trash && trash_off.recent);
        assert_ne!(before, trash_off);
        update(&mut config, "dock_recent = false").unwrap();
        let recent_off = Prefs::from(&config).dock;
        assert!(recent_off.trash && !recent_off.recent);
        assert_ne!(before, recent_off);
    }

    #[test]
    fn invalid_typed_value_keeps_previous_config() {
        let mut last = Config::default();
        update(&mut last, "idle_lock = 300.0\nfont = 'Saved font'").unwrap();
        let previous = toml::to_string(&last).unwrap();
        assert!(update(&mut last, "idle_lock = 'never'\nfont = 'Ignored font'").is_err());
        assert_eq!(toml::to_string(&last).unwrap(), previous);
        update(&mut last, "idle_lock = 600.0").unwrap();
        assert_eq!(last.idle_lock, 600.0);
    }

    #[test]
    fn set_preserves_broken_config() {
        if std::env::var_os("DIGIT_CONFIG_TEST").is_some() {
            assert_eq!(dir().join("config.toml"), kit::prefs::path());
            std::fs::create_dir_all(dir()).unwrap();
            for body in [b"dock_mode = [".as_slice(), b"dock_mode = \xff".as_slice()] {
                std::fs::write(kit::prefs::path(), body).unwrap();
                assert!(kit::prefs::set("dock_mode", "bar".into()).is_err());
                assert_eq!(std::fs::read(kit::prefs::path()).unwrap(), body);
            }
            return;
        }
        let root = std::env::temp_dir().join(format!("digit-config-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "config::persistence_tests::set_preserves_broken_config", "--nocapture"])
            .env("DIGIT_CONFIG_TEST", "1").env("XDG_CONFIG_HOME", &root).output().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
}
