//! The terminal digit opens: Super+Return, Open Terminal Here in Files, commands from Settings
//! and Store. One choice in Settings > Apps decides it everywhere.

use crate::art::Style;
use gio_unix::DesktopAppInfo;
use gtk::{gio, prelude::*};

/// Terminals digit knows how to start, as (program, name), in the order "Automatic" tries them.
pub const KNOWN: [(&str, &str); 10] = [
    ("kitty", "Kitty"),
    ("ghostty", "Ghostty"),
    ("foot", "Foot"),
    ("alacritty", "Alacritty"),
    ("wezterm", "WezTerm"),
    ("konsole", "Konsole"),
    ("gnome-terminal", "GNOME Terminal"),
    ("ptyxis", "Ptyxis"),
    ("xfce4-terminal", "Xfce Terminal"),
    ("xterm", "XTerm"),
];

const DRAWN: [(&str, &[&str]); 11] = [
    ("kitty", &["kitty"]),
    ("ghostty", &["ghostty"]),
    ("foot", &["foot"]),
    ("alacritty", &["alacritty"]),
    ("wezterm", &["wezterm"]),
    ("konsole", &["konsole"]),
    ("gnome-terminal", &["gnome.terminal", "gnome-terminal"]),
    ("gnome-console", &["gnome.console", "kgx"]),
    ("ptyxis", &["ptyxis"]),
    ("xfce4-terminal", &["xfce4-terminal"]),
    ("xterm", &["xterm"]),
];

/// Terminals digit doesn't start itself, by the last part of their id.
const OTHER: [&str; 14] = ["footclient", "gnome-terminal-server", "console", "terminal", "st", "st-256color", "urxvt", "rxvt", "terminator", "tilix", "yakuake", "guake", "cosmicterm", "warp"];

/// Whether the app `id` is a terminal.
pub fn is(id: &str) -> bool {
    let low = id.to_ascii_lowercase();
    let last = low.rsplit('.').next().unwrap_or_default();
    if last.is_empty() { return false; }
    DRAWN.iter().any(|(name, ids)| *name == last || ids.contains(&last)) || OTHER.contains(&last)
        || DesktopAppInfo::new(&format!("{id}.desktop")).is_some_and(|d| terminal(&d))
}

fn terminal(info: &DesktopAppInfo) -> bool {
    info.categories().is_some_and(|c| c.split(';').any(|c| c == "TerminalEmulator"))
}

fn drawn(id: &str) -> String {
    let id = id.to_ascii_lowercase();
    match DRAWN.iter().find(|(_, ids)| ids.iter().any(|i| id.contains(i))) {
        Some((name, _)) => format!("dev.digit.Terminal.{name}"),
        None => "dev.digit.Terminal".into(),
    }
}

pub fn icon(info: &impl IsA<gio::AppInfo>) -> Option<gio::Icon> {
    let own = info.as_ref().icon();
    let terminal = info.dynamic_cast_ref::<DesktopAppInfo>().is_some_and(terminal);
    let themed = own.as_ref().and_then(|i| i.downcast_ref::<gio::ThemedIcon>());
    if !terminal || own.is_some() && themed.is_none() || Style::parse(&crate::prefs::text(&crate::prefs::read(), "dock_icons", "")) == Style::Native {
        return own;
    }
    let mut names = vec![gtk::glib::GString::from(drawn(&info.as_ref().id().unwrap_or_default()))];
    names.extend(themed.map(|i| i.names()).unwrap_or_default());
    Some(gio::ThemedIcon::from_names(&names.iter().map(|n| n.as_str()).collect::<Vec<_>>()).upcast())
}

fn has(program: &str) -> bool {
    gtk::glib::find_program_in_path(program).is_some()
}

/// The known terminals that are installed.
pub fn installed() -> Vec<(&'static str, &'static str)> {
    KNOWN.into_iter().filter(|(p, _)| has(p)).collect()
}

/// The terminal picked in Settings, while it is still installed.
pub fn chosen(prefs: &toml::Table) -> Option<String> {
    Some(crate::prefs::text(prefs, "terminal", "")).filter(|t| !t.is_empty() && has(t))
}

/// What "Automatic" starts: $TERMINAL, then the first installed known terminal.
pub fn automatic() -> String {
    if let Ok(t) = std::env::var("TERMINAL") {
        let t = t.trim();
        if !t.is_empty() && t.split_whitespace().next().is_some_and(has) {
            return t.to_string();
        }
    }
    installed().first().map_or("kitty", |t| t.0).to_string()
}

/// The terminal command line to start, without arguments.
pub fn command() -> String {
    chosen(&crate::prefs::read()).unwrap_or_else(automatic)
}

/// Starts `argv` in the terminal, as `with_command` has it.
pub fn run(argv: &[&str]) -> Result<(), String> {
    let full = with_command(argv);
    if !full.first().is_some_and(|p| has(p)) { return Err("No terminal is installed, for example kitty".into()); }
    let os: Vec<&std::ffi::OsStr> = full.iter().map(std::ffi::OsStr::new).collect();
    gio::Subprocess::newv(&os, gio::SubprocessFlags::NONE).map(|_| ()).map_err(|e| e.to_string())
}

/// Runs `argv` in the terminal, keeping the window open afterwards where the terminal can.
pub fn with_command(argv: &[&str]) -> Vec<String> {
    let term = command();
    let mut full: Vec<String> = term.split_whitespace().map(str::to_string).collect();
    let program = full.first().and_then(|p| std::path::Path::new(p).file_name()).and_then(|n| n.to_str()).unwrap_or_default().to_string();
    match program.as_str() {
        "kitty" | "foot" => full.push("--hold".into()),
        "gnome-terminal" | "ptyxis" => full.push("--".into()),
        "wezterm" => full.extend(["start".into(), "--".into()]),
        _ => full.push("-e".into()),
    }
    full.extend(argv.iter().map(|s| s.to_string()));
    full
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_terminal_has_its_icon_and_the_others_share_one() {
        for (id, icon) in [
            ("kitty.desktop", "kitty"),
            ("com.mitchellh.ghostty.desktop", "ghostty"),
            ("footclient.desktop", "foot"),
            ("org.alacritty.Alacritty.desktop", "alacritty"),
            ("org.wezfurlong.wezterm.desktop", "wezterm"),
            ("org.kde.konsole.desktop", "konsole"),
            ("org.gnome.Terminal.desktop", "gnome-terminal"),
            ("org.gnome.Console.desktop", "gnome-console"),
            ("app.devsuite.Ptyxis.desktop", "ptyxis"),
            ("xfce4-terminal.desktop", "xfce4-terminal"),
            ("debian-uxterm.desktop", "xterm"),
        ] {
            assert_eq!(drawn(id), format!("dev.digit.Terminal.{icon}"), "{id}");
        }
        assert_eq!(drawn("com.gexperts.Tilix.desktop"), "dev.digit.Terminal");
        let icons = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/icons/hicolor/scalable/apps");
        for (name, _) in DRAWN {
            assert!(icons.join(format!("dev.digit.Terminal.{name}.svg")).is_file(), "{name}");
        }
    }
}
