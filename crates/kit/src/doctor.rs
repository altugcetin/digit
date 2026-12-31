//! Local diagnostics shared by the shell CLI and Settings. Only copy allowlisted fields.
use crate::wm::{self, Wm};
use gtk::{gio, glib};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write;

pub const COMMIT: Option<&str> = option_env!("DIGIT_COMMIT");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn version() -> String {
    match COMMIT {
        Some(hash) => format!("digit {VERSION} ({hash})"),
        None => format!("digit {VERSION}"),
    }
}

#[derive(Serialize)]
struct Display {
    width: u64,
    height: u64,
    scale: f64,
}

fn display(output: &Value) -> Option<Display> {
    let (mode, scale) = if let Some(index) = output["current_mode"].as_u64() {
        (&output["modes"][index as usize], &output["logical"]["scale"])
    } else {
        (output, &output["scale"])
    };
    Some(Display {
        width: mode["width"].as_u64()?,
        height: mode["height"].as_u64()?,
        scale: scale.as_f64()?,
    })
}

fn displays() -> Vec<Display> {
    match wm::which() {
        Wm::Hyprland => wm::hypr_outputs().iter().filter_map(display).collect(),
        Wm::Niri => wm::niri(Value::from("Outputs"))
            .and_then(|v| v["Outputs"].as_object().map(|m| m.values().filter_map(display).collect()))
            .unwrap_or_default(),
        Wm::Other => Vec::new(),
    }
}

type Checks = BTreeMap<&'static str, &'static str>;

fn services(checks: &mut Checks, bus: gio::BusType, names: &[(&'static str, &str)]) {
    let conn = gio::bus_get_sync(bus, gio::Cancellable::NONE).ok();
    let list = |method| {
        conn.as_ref()?.call_sync(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus",
            "org.freedesktop.DBus", method, None, None, gio::DBusCallFlags::NONE, 800,
            gio::Cancellable::NONE).ok()?.child_value(0).get::<Vec<String>>()
    };
    let active = list("ListNames");
    let available = list("ListActivatableNames");
    for &(label, name) in names {
        let has = |list: &Vec<String>| list.iter().any(|n| n == name);
        let state = match (&active, &available) {
            (Some(a), _) if has(a) => "running",
            (_, Some(a)) if has(a) => "on demand",
            (Some(_), Some(_)) => "unavailable",
            _ => "unknown",
        };
        checks.insert(label, state);
    }
}

/// Only numeric exit details are included in reports. Never copy shell log contents.
#[derive(Serialize, serde::Deserialize)]
pub struct ShellCrash {
    pub unix_time: i64,
    pub signal: Option<i32>,
    pub exit_code: Option<i32>,
    pub attempts: usize,
    pub limit_reached: bool,
}

impl ShellCrash {
    fn path() -> std::path::PathBuf {
        glib::user_cache_dir().join("digit/last-shell-crash.json")
    }

    fn load() -> Option<Self> {
        serde_json::from_slice(&std::fs::read(Self::path()).ok()?).ok()
    }
}

#[derive(Serialize)]
pub struct Report {
    version: &'static str,
    commit: Option<&'static str>,
    build_source: &'static str,
    distribution: String,
    kernel: String,
    architecture: &'static str,
    compositor: String,
    displays: Vec<Display>,
    graphics: Vec<String>,
    shell: &'static str,
    last_shell_crash: Option<ShellCrash>,
    configuration: Checks,
    services: Checks,
    tools: Checks,
    optional: Checks,
}

pub fn collect() -> Report {
    let mut checks = Checks::new();
    services(&mut checks, gio::BusType::Session, &[("Desktop portal", "org.freedesktop.portal.Desktop")]);
    services(&mut checks, gio::BusType::System, &[
        ("NetworkManager", "org.freedesktop.NetworkManager"), ("Bluetooth", "org.bluez"),
        ("PackageKit", "org.freedesktop.PackageKit"), ("Polkit", "org.freedesktop.PolicyKit1"),
        ("UPower", "org.freedesktop.UPower"), ("fwupd", "org.freedesktop.fwupd"),
        ("Power profiles", "org.freedesktop.UPower.PowerProfiles"),
    ]);
    let tools = |names: &[&'static str]| -> Checks {
        names.iter().map(|&name| (name, if glib::find_program_in_path(name).is_some() { "found" } else { "missing" })).collect()
    };
    let connected = std::os::unix::net::UnixStream::connect(glib::user_runtime_dir().join("digit.sock")).is_ok();
    Report {
        version: VERSION,
        commit: COMMIT,
        build_source: match option_env!("DIGIT_BUILD_SOURCE") {
            Some("Arch") => "Arch package",
            Some("RPM") => "RPM",
            _ => "source",
        },
        distribution: crate::distro::release().remove("PRETTY_NAME").unwrap_or_else(crate::distro::name),
        kernel: std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim().into(),
        architecture: std::env::consts::ARCH,
        compositor: match wm::which() {
            Wm::Other => "unknown".into(),
            _ => wm::version().filter(|v| !v.is_empty()).unwrap_or_else(|| wm::name().into()),
        },
        displays: displays(),
        graphics: crate::gpu::gpus().iter().map(|g| format!("{} {} ({})", g.vendor, g.name, g.driver).trim().to_owned()).collect(),
        shell: if connected { "reachable" } else { "unreachable" },
        last_shell_crash: ShellCrash::load(),
        configuration: crate::prefs::diagnostics().into_iter().collect(),
        services: checks,
        tools: tools(&["digitctl", "digit-settings", "digit-files", "digit-snap", "digit-store", "curl", "slurp", "wtype", "playerctl"]),
        optional: tools(&["7z", "adb", "bwrap", "cava", "flatpak", "gpu-screen-recorder", "kdeconnect-cli", "openrgb", "pw-dump", "scrcpy", "tesseract", "unsquashfs", "unzip", "wl-copy", "xwayland-satellite", "zip"]),
    }
}

impl Report {
    pub fn json(&self) -> String {
        serde_json::to_string_pretty(self).expect("diagnostic fields are serializable")
    }

    pub fn text(&self) -> String {
        let mut out = format!("{} · {}\n{} · Linux {} · {}\nShell: {}\nCompositor: {}\n",
            version(), self.build_source, self.distribution, self.kernel, self.architecture, self.shell, self.compositor);
        if let Some(c) = &self.last_shell_crash {
            let when = glib::DateTime::from_unix_local(c.unix_time).ok().and_then(|d| d.format("%F %T").ok()).unwrap_or_default();
            let cause = c.signal.map_or_else(|| format!("exit {}", c.exit_code.unwrap_or_default()), |s| format!("signal {s}"));
            let action = if c.limit_reached { "restart limit reached" } else { "restart requested" };
            let _ = writeln!(out, "Last shell crash: {when}, {cause}, {action}");
        }
        for gpu in &self.graphics {
            let _ = writeln!(out, "GPU: {gpu}");
        }
        for d in &self.displays {
            let _ = writeln!(out, "Display: {}×{} at {}%", d.width, d.height, d.scale * 100.0);
        }
        for (label, checks) in [("Configuration", &self.configuration), ("Services", &self.services), ("Programs", &self.tools), ("Optional programs", &self.optional)] {
            let _ = writeln!(out, "\n{label}");
            for (item, state) in checks {
                let _ = writeln!(out, "  {item:<20} {state}");
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn display_reports_only_mode_and_scale_on_both_compositors() {
        let mode = json!({"width":1920,"height":1080,"scale":1.25});
        let hypr = json!({"width":1920,"height":1080,"scale":1.25,"serial":"private","activeWorkspace":{"name":"personal"}});
        let niri = json!({"current_mode":1,"modes":[{},mode],"logical":{"scale":1.25},"serial":"private"});
        for output in [hypr, niri] {
            assert_eq!(serde_json::to_value(display(&output)).unwrap(), mode);
        }
        assert!(display(&json!({"current_mode":null})).is_none());
    }
}
