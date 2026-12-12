//! One-shot OpenRGB CLI calls shared by Settings and the shell.
use futures_util::future::{Either, select};
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const KEY: &str = "rgb_lighting";
pub const LOGIN: &str = "rgb_on_login";
/// RGB lighting is off until turned on in Settings; nothing runs OpenRGB before that.
pub const ENABLED: &str = "rgb_enabled";
/// Digit keeps OpenRGB's local server running, so each change skips a hardware scan.
pub const SERVER: &str = "rgb_server";
/// The user service Digit starts the server as. Only this one is ever stopped.
const UNIT: &str = "digit-openrgb.service";
const PORT: u16 = 6742;

pub fn enabled() -> bool {
    crate::prefs::flag(&crate::prefs::read(), ENABLED, false)
}

/// Some OpenRGB server accepts connections on this computer, whoever started it.
pub fn server_listening() -> bool {
    ["/proc/net/tcp", "/proc/net/tcp6"].iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| listens(&t)))
}

fn listens(table: &str) -> bool {
    let port = format!(":{PORT:04X}");
    table.lines().skip(1).any(|l| {
        let mut cols = l.split_whitespace().skip(1);
        // The local address, then the remote one, then the state; 0A is listening.
        cols.next().is_some_and(|local| local.ends_with(&port)) && cols.nth(1) == Some("0A")
    })
}

/// An OpenRGB server runs, perhaps still scanning before it listens.
fn server_process() -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| std::fs::read(e.path().join("cmdline")).is_ok_and(|c| {
        let mut args = c.split(|b| *b == 0);
        args.next().is_some_and(|p| p.ends_with(b"openrgb")) && args.any(|a| a == b"--server")
    }))
}

pub fn server_running() -> bool {
    server_listening() || server_process()
}

// A CLI call while the server is still scanning would scan the hardware beside it.
async fn settle_server() {
    for _ in 0..80 {
        if server_listening() || !server_process() { return }
        glib::timeout_future(Duration::from_millis(250)).await;
    }
}

async fn systemd(args: &[&str]) -> Result<(), String> {
    let p = gio::Subprocess::newv(&args.iter().map(std::ffi::OsStr::new).collect::<Vec<_>>(), gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_PIPE)
        .map_err(|e| e.to_string())?;
    let (_, err) = p.communicate_utf8_future(None).await.map_err(|e| e.to_string())?;
    if p.is_successful() { return Ok(()) }
    Err(err.as_deref().and_then(|e| e.lines().last()).unwrap_or("systemd failed").chars().take(160).collect())
}

/// Starts the server as a user service of its own, not a child of Digit, unless one runs.
pub async fn start_server() -> Result<(), String> {
    if server_running() { return Ok(()) }
    let program = glib::find_program_in_path(crate::optional::OPENRGB.program).ok_or("OpenRGB isn't installed")?;
    let program = program.to_str().ok_or("OpenRGB's path isn't valid")?;
    systemd(&["systemd-run", "--user", "--quiet", "--collect", "--unit", UNIT, "--description", "OpenRGB server started by Digit",
        "--", program, "--server", "--server-host", "127.0.0.1"]).await
}

/// Stops the server Digit started, if it runs; one started some other way keeps running.
pub async fn stop_server() {
    let _ = systemd(&["systemctl", "--user", "--quiet", "stop", UNIT]).await;
}

/// Follow the wallpaper lighting sample unless the user chose a fixed accent or monochrome.
pub fn accent() -> String {
    if let Some(custom) = crate::style::look().accent { return custom }
    if let Some(theme) = crate::theme::load() && theme.scheme != "monochrome"
        && let Some(color) = wallpaper_color(&theme.lighting).or_else(|| wallpaper_color(&theme.source)) {
        return color;
    }
    crate::style::ink().accent
}

fn wallpaper_color(source: &str) -> Option<String> {
    let c = crate::palette::Rgb::hex(source)?;
    let low = c.r.min(c.g).min(c.b);
    let high = c.r.max(c.g).max(c.b);
    let range = high - low;
    // Fade in the boost between 12 and 80 levels of channel separation.
    // This avoids turning gray or almost-black images into vivid lights.
    let blend = ((range * 255.0 - 12.0) / 68.0).clamp(0.0, 1.0);
    if blend == 0.0 { return Some(source.into()) }
    let peak = high + (1.0 - high) * blend;
    // Reduce white spill without forcing every pastel to the same saturation.
    let floor = low / high * peak * (1.0 - 0.55 * blend);
    // A linear transform shared by all channels preserves the hue.
    let channel = |v: f64| ((floor + (v - low) / range * (peak - floor)) * 255.0).round() as u8;
    Some(format!("#{:02X}{:02X}{:02X}", channel(c.r), channel(c.g), channel(c.b)))
}

#[derive(Default, Clone, Debug)]
pub struct Device {
    pub index: u32,
    pub name: String,
    pub kind: String,
    pub modes: Vec<String>,
    pub zones: Vec<String>,
    pub active: String,
    serial: String,
    by_name: bool,
}

impl Device {
    // Device indexes and /dev/hidraw paths can change between invocations.
    pub fn id(&self) -> String {
        format!("{}|{}|{}", self.kind, self.name, self.serial)
    }

    pub fn solid(&self) -> Option<&str> {
        ["Direct", "Static"].into_iter().find_map(|name| self.modes.iter().find(|m| m.eq_ignore_ascii_case(name)).map(String::as_str))
    }
}

fn numbered(line: &str) -> Option<(u32, &str)> {
    let (index, name) = line.trim().trim_start_matches('*').split_once(": ")?;
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) { return None }
    Some((index.parse().ok()?, name))
}

// Multi-word names are quoted. Brackets surround the active mode, including its quotes.
fn names(mut text: &str) -> (Vec<String>, String) {
    let mut items = Vec::new();
    let mut active = String::new();
    while !text.trim_start().is_empty() {
        text = text.trim_start();
        let selected = text.starts_with('[');
        let (item, rest) = if selected {
            let Some(pair) = text[1..].split_once(']') else { break };
            pair
        } else if let Some(quoted) = text.strip_prefix('\'') {
            let Some(pair) = quoted.split_once('\'') else { break };
            pair
        } else {
            text.split_once(char::is_whitespace).unwrap_or((text, ""))
        };
        let item = item.trim_matches('\'');
        if selected { active = item.to_string(); }
        items.push(item.to_string());
        text = rest;
    }
    (items, active)
}

fn parse(text: &str) -> Vec<Device> {
    let mut devices = Vec::new();
    for line in text.lines() {
        if let Some((index, name)) = numbered(line) {
            devices.push(Device { index, name: name.into(), ..Device::default() });
        } else if let Some(device) = devices.last_mut() && let Some((field, value)) = line.trim().split_once(':') {
            match field {
                "Type" => device.kind = value.trim().into(),
                "Serial" => device.serial = value.trim().into(),
                "Modes" => (device.modes, device.active) = names(value),
                "Zones" => device.zones = names(value).0,
                _ => {}
            }
        }
    }
    // OpenRGB treats a leading number as an index and other selectors as
    // case-insensitive substrings. Only use unambiguous whole names.
    let labels: Vec<_> = devices.iter().map(|d| d.name.to_ascii_lowercase()).collect();
    for (d, label) in devices.iter_mut().zip(&labels) {
        d.by_name = label.len() >= 3 && !label.starts_with(['-', '+']) && !label.as_bytes()[0].is_ascii_digit()
            && labels.iter().filter(|other| other.contains(label)).count() == 1;
    }
    devices.retain(|d| !d.modes.is_empty());
    devices
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Light {
    pub id: String,
    pub mode: String,
    pub zone: Option<String>,
    pub color: String,
    pub accent: bool,
    pub brightness: u8,
    pub speed: u8,
}

#[derive(Default, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Scene {
    pub lights: Vec<Light>,
    pub profile: Option<String>,
}

impl Scene {
    pub fn load() -> Self {
        crate::prefs::read().remove(KEY).and_then(|v| v.try_into().ok()).unwrap_or_default()
    }

    fn save(&self) -> Result<(), String> {
        crate::prefs::set(KEY, toml::Value::try_from(self).map_err(|e| e.to_string())?)
    }

    pub fn update(&mut self, lights: Vec<Light>) {
        self.profile = None;
        // A whole-device change replaces all zone overrides. Individual
        // Direct zones are replayed in order on top of a Direct base.
        self.lights.retain(|old| !lights.iter().any(|new| new.id == old.id
            && (new.zone.is_none() || old.mode != new.mode || old.zone == new.zone)));
        self.lights.extend(lights);
    }
}

fn valid_profile(name: &str) -> bool {
    !name.is_empty() && name.len() <= 120 && !name.starts_with(['-', '.'])
        && !name.contains(['/', '\\']) && !name.chars().any(char::is_control)
}

pub fn accepts_color(mode: &str) -> bool {
    !matches!(mode, "Off" | "Autonomous" | "Rainbow") && !mode.starts_with("Spectrum Cycle")
}

fn arguments(devices: &[Device], lights: &[Light], accent: &str, strict: bool) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    for light in lights {
        let mut matching = devices.iter().filter(|d| d.id() == light.id);
        let Some(d) = matching.next() else {
            if strict { return Err("Device disconnected. Refresh devices.".into()) }
            continue;
        };
        if matching.next().is_some() {
            return Err(format!("OpenRGB cannot distinguish two {} devices", d.name));
        }
        if !d.modes.contains(&light.mode) || light.mode.starts_with('-') || light.mode.is_empty() {
            return Err("Effect unavailable. Refresh devices.".into());
        }
        args.extend(["--device".into(), if d.by_name { d.name.clone() } else { d.index.to_string() }]);
        if let Some(zone) = &light.zone {
            let index = d.zones.iter().position(|z| z == zone).ok_or("Lighting zone unavailable")?;
            args.extend(["--zone".into(), index.to_string()]);
        }
        args.extend(["--mode".into(), light.mode.clone()]);
        if !matches!(light.mode.as_str(), "Off" | "Autonomous") {
            let color = if light.accent { accent } else { &light.color }.trim_start_matches('#');
            if color.len() != 6 || !color.bytes().all(|b| b.is_ascii_hexdigit()) { return Err("Invalid RGB color".into()) }
            let mut brightness = light.brightness.min(100);
            // Direct mode often lacks a hardware dimmer. Scale each channel
            // and request full hardware brightness to avoid double dimming.
            let color = if light.mode == "Direct" {
                let scaled = (0..6).step_by(2).map(|i| {
                    let value = u16::from_str_radix(&color[i..i + 2], 16).unwrap();
                    format!("{:02X}", (value * u16::from(brightness) + 50) / 100)
                }).collect::<String>();
                brightness = 100;
                scaled
            } else { color.to_string() };
            if accepts_color(&light.mode) { args.extend(["--color".into(), color]); }
            args.extend(["--brightness".into(), brightness.to_string()]);
            if !matches!(light.mode.as_str(), "Direct" | "Static") {
                args.extend(["--speed".into(), light.speed.min(100).to_string()]);
            }
        }
    }
    Ok(args)
}

async fn run(guard: &std::fs::File, args: &[String]) -> Result<String, String> {
    let mut argv: Vec<&std::ffi::OsStr> = vec![crate::optional::OPENRGB.program.as_ref()];
    argv.extend(args.iter().map(std::ffi::OsStr::new));
    // Keep the flock alive if Settings closes before its child finishes.
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE);
    launcher.take_fd(guard.try_clone().map_err(|e| e.to_string())?.into(), guard);
    let p = launcher.spawn(&argv)
        .map_err(|e| format!("Cannot start OpenRGB. {e}"))?;
    let result = select(p.communicate_utf8_future(None), glib::timeout_future(Duration::from_secs(25))).await;
    let (out, err) = match result {
        Either::Left((result, _)) => result.map_err(|e| e.to_string())?,
        Either::Right(_) => {
            p.force_exit();
            return Err("OpenRGB timed out".into());
        }
    };
    let out = out.unwrap_or_default().to_string();
    let err = err.unwrap_or_default();
    let error = out.lines().chain(err.lines()).find(|l| l.starts_with("Error:") || l.starts_with("Wrong number of colors"));
    if !p.is_successful() || error.is_some() {
        return Err(error.or_else(|| err.lines().last()).unwrap_or("OpenRGB failed").chars().take(160).collect());
    }
    Ok(out)
}

// Serialize hardware discovery and writes across Settings and the shell.
async fn lock() -> Result<std::fs::File, String> {
    let file = std::fs::OpenOptions::new().write(true).create(true).truncate(false)
        .open(glib::user_runtime_dir().join("digit-openrgb.lock")).map_err(|e| e.to_string())?;
    for _ in 0..300 {
        if file.try_lock().is_ok() {
            settle_server().await;
            return Ok(file);
        }
        glib::timeout_future(Duration::from_millis(100)).await;
    }
    Err("OpenRGB is busy. Try again.".into())
}

fn cache_path() -> std::path::PathBuf {
    glib::user_runtime_dir().join("digit-openrgb-v1.json")
}

pub fn invalidate() {
    let _ = std::fs::remove_file(cache_path());
}

// USB device numbers change even on a reconnect to the same port.
pub fn usb_snapshot() -> Option<Vec<String>> {
    #[cfg(test)]
    if let Some(dir) = std::env::var_os("DIGIT_RGB_TEST") {
        return Some(vec![std::fs::read_to_string(std::path::PathBuf::from(dir).join("usb")).unwrap_or_default()]);
    }
    let mut ids = Vec::new();
    for node in std::fs::read_dir("/sys/bus/usb/devices").ok()? {
        let node = node.ok()?;
        let name = node.file_name();
        let name = name.to_str()?;
        if name.contains(':') { continue }
        let number = std::fs::read_to_string(node.path().join("devnum")).ok()?;
        ids.push(format!("{name}:{}", number.trim()));
    }
    ids.sort_unstable();
    Some(ids)
}

#[derive(Serialize, Deserialize)]
struct Cache {
    usb: Vec<String>,
    listing: String,
}

// Check after acquiring the lock so concurrent requests share the first scan.
async fn detect(guard: &std::fs::File, cached: bool) -> Result<Vec<Device>, String> {
    let usb = usb_snapshot();
    let path = cache_path();
    if cached && let Ok(bytes) = std::fs::read(&path)
        && let Ok(cache) = serde_json::from_slice::<Cache>(&bytes)
        && Some(&cache.usb) == usb.as_ref() {
        return Ok(parse(&cache.listing));
    }
    let listing = run(guard, &["--list-detailed".into()]).await?;
    let devices = parse(&listing);
    if let Some(usb) = usb {
        if usb_snapshot().as_ref() != Some(&usb) {
            return Err("USB devices changed. Refresh devices.".into());
        }
        if !devices.is_empty() && let Ok(bytes) = serde_json::to_vec(&Cache { usb, listing }) {
            let _ = crate::atomic::write(&path, bytes);
        } else {
            invalidate();
        }
    }
    Ok(devices)
}

async fn profiles(guard: &std::fs::File) -> Result<Vec<String>, String> {
    let out = run(guard, &["--nodetect".into(), "--list-profiles".into()]).await?;
    Ok(out.lines().filter_map(numbered).map(|(_, name)| name.to_owned()).filter(|name| valid_profile(name)).collect())
}

pub async fn scan() -> Result<(Vec<Device>, Vec<String>), String> {
    let guard = lock().await?;
    Ok((detect(&guard, true).await?, profiles(&guard).await?))
}

pub async fn apply(mut devices: Vec<Device>, lights: Vec<Light>) -> Result<(), String> {
    if lights.is_empty() { return Err("No compatible lighting devices".into()) }
    let guard = lock().await?;
    if devices.iter().any(|d| !d.by_name) {
        devices = detect(&guard, false).await?;
    }
    let args = arguments(&devices, &lights, &accent(), true)?;
    run(&guard, &args).await?;
    let mut scene = Scene::load();
    scene.update(lights);
    scene.save()
}

pub async fn profile(name: String, save: bool) -> Result<(), String> {
    if !valid_profile(&name) { return Err("Choose a profile name without paths or leading punctuation".into()) }
    let guard = lock().await?;
    let exists = profiles(&guard).await?.iter().any(|n| n.eq_ignore_ascii_case(&name));
    if save {
        if exists { return Err("A profile with this name already exists".into()) }
        run(&guard, &["--save-profile".into(), name.clone()]).await?;
        if !profiles(&guard).await?.contains(&name) { return Err("OpenRGB did not save the profile".into()) }
    } else {
        if !exists { return Err("Profile no longer available".into()) }
        run(&guard, &["--profile".into(), name.clone()]).await?;
        Scene { profile: Some(name), lights: Vec::new() }.save()?;
    }
    Ok(())
}

// The cached list serves when it has every light's device under a name OpenRGB can't mix up,
// so following the accent scans nothing. Otherwise it's a fresh scan; at login a server that
// just started may list some devices late, so it waits for them a little.
async fn devices_for(guard: &std::fs::File, lights: &[Light], login: bool) -> Result<Vec<Device>, String> {
    let has = |devices: &[Device], named: bool| lights.iter().all(|l| devices.iter().any(|d| d.id() == l.id && (d.by_name || !named)));
    let devices = detect(guard, true).await?;
    if has(&devices, true) { return Ok(devices) }
    let mut devices = detect(guard, false).await?;
    for _ in 0..if login { 3 } else { 0 } {
        if has(&devices, false) { break }
        glib::timeout_future(Duration::from_secs(5)).await;
        devices = detect(guard, false).await?;
    }
    Ok(devices)
}

pub async fn restore(login: bool) -> Result<(), String> {
    let guard = lock().await?;
    let scene = Scene::load();
    if login && !crate::prefs::flag(&crate::prefs::read(), LOGIN, false) { return Ok(()) }
    if let Some(name) = scene.profile {
        if login && profiles(&guard).await?.contains(&name) {
            run(&guard, &["--profile".into(), name]).await?;
        }
        return Ok(());
    }
    let lights: Vec<_> = scene.lights.into_iter().filter(|l| login || l.accent).collect();
    if lights.is_empty() { return Ok(()) }
    let args = arguments(&devices_for(&guard, &lights, login).await?, &lights, &accent(), false)?;
    if !args.is_empty() { run(&guard, &args).await?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "OpenRGB 1.1\n0: Mouse\n  Type: Mouse\n  Serial: abc   \n  Modes: Direct ['Spectrum Cycle'] Static Off\n  Zones: 'Scroll Wheel' Logo\n\n2: Board\n  Type: Motherboard\n  Modes: [Static] Rainbow\n";
    fn light(d: &Device) -> Light {
        Light { id: d.id(), mode: "Direct".into(), zone: Some("Logo".into()), color: "#aabbcc".into(), accent: true, brightness: 75, speed: 20 }
    }

    #[test]
    fn wallpaper_lighting_preserves_hue_and_leaves_neutrals_alone() {
        for color in ["#000000", "#FFFFFF", "#88858A", "#08000A", "#FF0000"] {
            assert_eq!(wallpaper_color(color).as_deref(), Some(color));
        }
        assert_eq!(wallpaper_color("#a744ba").as_deref(), Some("#DD2AFF"));
        assert_eq!(wallpaper_color("invalid"), None);
    }

    #[test]
    fn a_server_counts_only_while_it_listens_on_its_port() {
        let head = "  sl  local_address rem_address   st tx_queue rx_queue\n";
        assert!(listens(&format!("{head}   0: 0100007F:1A56 00000000:0000 0A 00000000:00000000\n")));
        // A connection to the server, or another port listening, is no server here.
        assert!(!listens(&format!("{head}   0: 0100007F:B2C4 0100007F:1A56 01 00000000:00000000\n")));
        assert!(!listens(&format!("{head}   0: 0100007F:1A57 00000000:0000 0A 00000000:00000000\n")));
        assert!(!listens(head));
    }

    #[test]
    fn reads_device_modes_zones_and_active_multiword_mode() {
        let list = parse(LIST);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].active, "Spectrum Cycle");
        assert_eq!(list[0].modes, ["Direct", "Spectrum Cycle", "Static", "Off"]);
        assert_eq!(list[0].zones, ["Scroll Wheel", "Logo"]);
        assert_eq!(list[1].solid(), Some("Static"));
        assert_eq!(numbered(" *3: My profile"), Some((3, "My profile")));
        assert!(parse("No devices found").is_empty());
    }

    #[test]
    fn rematches_after_reordering_and_rejects_ambiguous_devices() {
        let mut devices = parse(LIST);
        let l = light(&devices[0]);
        devices[0].index = 4;
        devices[0].by_name = false;
        let args = arguments(&devices, std::slice::from_ref(&l), "#FA1122", true).unwrap();
        assert_eq!(args, ["--device", "4", "--zone", "1", "--mode", "Direct", "--color", "BC0D1A", "--brightness", "100"]);
        devices.push(devices[0].clone());
        assert!(arguments(&devices, std::slice::from_ref(&l), "#FA1122", true).is_err());
        assert!(arguments(&[], std::slice::from_ref(&l), "#FA1122", true).is_err());
        assert!(arguments(&[], &[l], "#FA1122", false).unwrap().is_empty());
    }

    #[test]
    fn scene_preserves_other_devices_and_round_trips() {
        let devices = parse(LIST);
        let mut scene = Scene { lights: Vec::new(), profile: Some("Work".into()) };
        let mut l = light(&devices[0]);
        let mut board = light(&devices[1]);
        board.mode = "Rainbow".into();
        board.zone = None;
        scene.update(vec![l.clone(), board]);
        l.brightness = 20;
        scene.update(vec![l]);
        assert!(scene.profile.is_none());
        assert_eq!(scene.lights.len(), 2);
        let saved = toml::to_string(&scene).unwrap();
        assert_eq!(toml::from_str::<Scene>(&saved).unwrap(), scene);
        let args = arguments(&devices, &scene.lights, "#123456", true).unwrap();
        assert_eq!(args.iter().filter(|s| *s == "--device").count(), 2);
        assert!(args.windows(2).any(|a| a == ["--speed", "20"]));
    }

    #[test]
    fn zone_updates_preserve_siblings_until_a_whole_device_change() {
        let devices = parse(LIST);
        let mut scene = Scene::default();
        let mut l = light(&devices[0]);
        scene.update(vec![l.clone()]);
        l.zone = Some("Scroll Wheel".into());
        scene.update(vec![l.clone()]);
        scene.update(vec![l.clone()]);
        assert_eq!(scene.lights.len(), 2);
        l.zone = None;
        scene.update(vec![l]);
        assert_eq!(scene.lights.len(), 1);
    }

    #[test]
    fn only_unique_nonnumeric_names_can_skip_redetection() {
        let devices = parse("0: Mouse\n Modes: Direct\n1: Mouse Pro\n Modes: Direct\n2: 3D Light\n Modes: Direct");
        assert!(!devices[0].by_name);
        assert!(devices[1].by_name);
        assert!(!devices[2].by_name);
    }

    #[test]
    fn rejects_invalid_effects_colors_and_profile_paths() {
        let devices = parse(LIST);
        let mut l = light(&devices[0]);
        assert!(arguments(&devices, std::slice::from_ref(&l), "#zzzzzz", true).is_err());
        l.mode = "--server".into();
        assert!(arguments(&devices, &[l], "#112233", true).is_err());
        assert!(valid_profile("Evening lights"));
        for name in ["", "--gui", "../secret", "bad/name", "bad\\name", "two\nlines"] {
            assert!(!valid_profile(name));
        }
    }
}

#[cfg(test)]
mod integration {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn apply_restore_and_profiles_use_an_isolated_cli() {
        const CASE: &str = "rgb::integration::apply_restore_and_profiles_use_an_isolated_cli";
        if let Some(dir) = std::env::var_os("DIGIT_RGB_TEST") {
            let dir = std::path::PathBuf::from(dir);
            assert_eq!(glib::find_program_in_path("openrgb").unwrap(), dir.join("openrgb"));
            glib::MainContext::new().block_on(async {
                let (devices, names) = scan().await.unwrap();
                assert_eq!(names, ["Gaming"]);
                let count = || std::fs::read_to_string(dir.join("scans")).unwrap().len();
                assert_eq!(count(), 1);
                scan().await.unwrap();
                assert_eq!(count(), 1);
                invalidate();
                let (a, b) = futures_util::join!(scan(), scan());
                a.unwrap();
                b.unwrap();
                assert_eq!(count(), 2);
                std::fs::write(cache_path(), "broken").unwrap();
                scan().await.unwrap();
                assert_eq!(count(), 3);
                std::fs::write(dir.join("usb"), "1-2:5").unwrap();
                scan().await.unwrap();
                assert_eq!(count(), 4);
                let light = Light {
                    id: devices[0].id(), mode: "Direct".into(), zone: None, color: "#112233".into(),
                    accent: true, brightness: 100, speed: 50,
                };
                crate::theme::save(&crate::theme::Theme {
                    source: "#092329".into(), lighting: "#a744ba".into(), scheme: "content".into(),
                    roles: [("primary".into(), "#f7acff".into())].into(),
                    ..Default::default()
                }).unwrap();
                assert_eq!(accent(), "#DD2AFF");
                let last = || std::fs::read_to_string(dir.join("args")).unwrap();
                apply(devices.clone(), vec![light.clone()]).await.unwrap();
                assert!(last().contains("DD2AFF"));
                crate::prefs::set("ui_accent", "#445566".into()).unwrap();
                apply(devices.clone(), vec![light.clone()]).await.unwrap();
                assert_eq!(last(), "--device\nTest Mouse\n--mode\nDirect\n--color\n445566\n--brightness\n100\n");
                crate::prefs::set("ui_accent", "#abcdef".into()).unwrap();
                let scans = count();
                restore(false).await.unwrap();
                assert!(last().contains("ABCDEF"));
                assert_eq!(count(), scans, "following the accent uses the listing already made");
                invalidate();
                restore(false).await.unwrap();
                assert_eq!(count(), scans + 1);
                let before = Scene::load();
                std::fs::write(dir.join("fail"), "").unwrap();
                assert!(apply(devices, vec![Light { brightness: 20, ..light }]).await.is_err());
                assert_eq!(Scene::load(), before);
                std::fs::remove_file(dir.join("fail")).unwrap();
                profile("Evening".into(), true).await.unwrap();
                assert!(profile("Evening".into(), true).await.is_err());
                profile("Gaming".into(), false).await.unwrap();
                assert!(Scene::load().lights.is_empty());
                std::fs::write(dir.join("args"), "").unwrap();
                restore(true).await.unwrap();
                assert_eq!(last(), "");
                crate::prefs::set(LOGIN, true.into()).unwrap();
                restore(true).await.unwrap();
                assert_eq!(last(), "--profile\nGaming\n");
            });
            return;
        }
        let dir = std::env::temp_dir().join(format!("digit-rgb-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mock = dir.join("openrgb");
        std::fs::write(&mock, r#"#!/bin/sh
cd "$DIGIT_RGB_TEST" || exit 1
[ ! -e fail ] || exit 1
case "$1" in
    --list-detailed) printf x >> scans; printf '2: Test Mouse\n  Type: Mouse\n  Modes: [Direct] Off\n' ;;
    --nodetect) echo '0: Gaming'; if [ -e saved ]; then echo '1: Evening'; fi ;;
    --save-profile) : > saved ;;
    *) printf '%s\n' "$@" > args ;;
esac
"#).unwrap();
        std::fs::set_permissions(&mock, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CASE, "--nocapture"]).env("DIGIT_RGB_TEST", &dir).env("PATH", &dir)
            .env("XDG_CONFIG_HOME", &dir).env("XDG_RUNTIME_DIR", &dir).env("XDG_STATE_HOME", &dir).output().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(result.status.success(), "{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    }
}
