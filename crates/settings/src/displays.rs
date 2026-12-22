mod scale;

use crate::ui;
use gtk::{cairo, glib, prelude::*};
use serde_json::Value;
use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Mode {
    w: i32,
    h: i32,
    mhz: i32,
}

impl Mode {
    fn hz(&self) -> String {
        let hz = self.mhz as f64 / 1000.0;
        if (hz - hz.round()).abs() < 0.05 { format!("{:.0} Hz", hz.round()) } else { format!("{hz:.2} Hz") }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Out {
    name: String,
    label: String,
    modes: Vec<Mode>,
    mode: Mode,
    x: i32,
    y: i32,
    scale: f64,
    turn: u8,
    flip: bool,
    on: bool,
    /// 10 bits per color channel (Hyprland's `bitdepth = 10`).
    ten_bit: bool,
    /// HDR: off, in full screen (Hyprland's `cm_auto_hdr`) or always (`cm = "hdr"`).
    hdr: Hdr,
    /// What SDR content looks like while the display is always in HDR.
    sdr_brightness: f64,
    sdr_saturation: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hdr {
    Off,
    FullScreen,
    Always,
}

impl Out {
    fn size(&self) -> (f64, f64) {
        let (w, h) = ((self.mode.w as f64 / self.scale).round(), (self.mode.h as f64 / self.scale).round());
        if self.turn % 2 == 1 { (h, w) } else { (w, h) }
    }

    fn niri_transform(&self) -> String {
        let base = ["normal", "90", "180", "270"][self.turn as usize % 4];
        match (self.flip, self.turn) {
            (false, _) => base.to_string(),
            (true, 0) => "flipped".into(),
            (true, _) => format!("flipped-{base}"),
        }
    }

    fn hypr_transform(&self) -> u8 {
        self.turn % 4 + if self.flip { 4 } else { 0 }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Wm {
    Niri,
    Hypr,
    Other,
}

fn run(argv: &[&str]) -> Option<String> {
    let out = Command::new(argv[0]).args(&argv[1..]).stderr(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn read() -> (Wm, Vec<Out>) {
    if std::env::var_os("NIRI_SOCKET").is_some() {
        let Some(v) = run(&["niri", "msg", "-j", "outputs"]).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return (Wm::Niri, Vec::new()) };
        let mut outs: Vec<Out> = v
            .as_object()
            .map(|m| {
                m.values()
                    .filter_map(|o| {
                        let name = o.get("name")?.as_str()?.to_string();
                        let label = format!("{} {}", o.get("make").and_then(Value::as_str).unwrap_or(""), o.get("model").and_then(Value::as_str).unwrap_or("")).trim().to_string();
                        let modes: Vec<Mode> = o.get("modes")?.as_array()?.iter().filter_map(|m| Some(Mode { w: m.get("width")?.as_i64()? as i32, h: m.get("height")?.as_i64()? as i32, mhz: m.get("refresh_rate")?.as_i64()? as i32 })).collect();
                        let logical = o.get("logical");
                        let on = logical.is_some_and(|l| !l.is_null());
                        let mode = o.get("current_mode").and_then(Value::as_u64).and_then(|i| modes.get(i as usize).copied()).or_else(|| modes.first().copied())?;
                        let t = logical.and_then(|l| l.get("transform")).and_then(Value::as_str).unwrap_or("Normal");
                        let turn = if t.contains("90") { 1 } else if t.contains("180") { 2 } else if t.contains("270") { 3 } else { 0 };
                        Some(Out {
                            name,
                            label,
                            modes,
                            mode,
                            x: logical.and_then(|l| l.get("x")).and_then(Value::as_i64).unwrap_or(0) as i32,
                            y: logical.and_then(|l| l.get("y")).and_then(Value::as_i64).unwrap_or(0) as i32,
                            scale: logical.and_then(|l| l.get("scale")).and_then(Value::as_f64).unwrap_or(1.0),
                            turn,
                            flip: t.starts_with("Flipped"),
                            on,
                            ten_bit: false,
                            hdr: Hdr::Off,
                            sdr_brightness: 1.0,
                            sdr_saturation: 1.0,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        outs.sort_by_key(|o| (o.x, o.y));
        return (Wm::Niri, outs);
    }
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        let Some(v) = run(&["hyprctl", "-j", "monitors", "all"]).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return (Wm::Hypr, Vec::new()) };
        let full_screen_hdr = crate::prefs::get_bool(&crate::prefs::read(), "hdr_fullscreen", false);
        let mut outs: Vec<Out> = v
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|o| {
                        let name = o.get("name")?.as_str()?.to_string();
                        let label = format!("{} {}", o.get("make").and_then(Value::as_str).unwrap_or(""), o.get("model").and_then(Value::as_str).unwrap_or("")).trim().to_string();
                        let mut modes: Vec<Mode> = o
                            .get("availableModes")
                            .and_then(Value::as_array)
                            .map(|l| {
                                l.iter()
                                    .filter_map(|m| {
                                        let s = m.as_str()?;
                                        let (res, hz) = s.trim_end_matches("Hz").split_once('@')?;
                                        let (w, h) = res.split_once('x')?;
                                        Some(Mode { w: w.parse().ok()?, h: h.parse().ok()?, mhz: (hz.parse::<f64>().ok()? * 1000.0).round() as i32 })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let current = Mode { w: o.get("width")?.as_i64()? as i32, h: o.get("height")?.as_i64()? as i32, mhz: (o.get("refreshRate")?.as_f64()? * 1000.0).round() as i32 };
                        let mode = modes.iter().copied().min_by_key(|m| (m.w - current.w).abs() + (m.h - current.h).abs() + (m.mhz - current.mhz).abs() / 100).unwrap_or(current);
                        if modes.is_empty() {
                            modes.push(current);
                        }
                        let t = o.get("transform").and_then(Value::as_u64).unwrap_or(0) as u8;
                        Some(Out {
                            name,
                            label,
                            modes,
                            mode,
                            x: o.get("x").and_then(Value::as_i64).unwrap_or(0) as i32,
                            y: o.get("y").and_then(Value::as_i64).unwrap_or(0) as i32,
                            scale: o.get("scale").and_then(Value::as_f64).unwrap_or(1.0),
                            turn: t % 4,
                            flip: t >= 4,
                            on: !o.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                            // Formats such as XRGB2101010 carry 10 bits a channel.
                            ten_bit: o.get("currentFormat").and_then(Value::as_str).is_some_and(|f| f.contains("2101010")),
                            // Full screen is one switch for every display in 10-bit color.
                            hdr: match o.get("colorManagementPreset").and_then(Value::as_str) {
                                Some(p) if p.starts_with("hdr") => Hdr::Always,
                                _ if full_screen_hdr => Hdr::FullScreen,
                                _ => Hdr::Off,
                            },
                            sdr_brightness: o.get("sdrBrightness").and_then(Value::as_f64).unwrap_or(1.0),
                            sdr_saturation: o.get("sdrSaturation").and_then(Value::as_f64).unwrap_or(1.0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        outs.sort_by_key(|o| (o.x, o.y));
        return (Wm::Hypr, outs);
    }
    (Wm::Other, Vec::new())
}

fn trim(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn apply_now(wm: Wm, outs: &[Out]) -> Result<(), String> {
    if wm != Wm::Niri {
        return Err("Display settings work on niri and Hyprland".into());
    }
    for o in outs.iter().filter(|o| o.on) {
        let mode = format!("{}x{}@{:.3}", o.mode.w, o.mode.h, o.mode.mhz as f64 / 1000.0);
        let (x, y) = (o.x.to_string(), o.y.to_string());
        for argv in [
            vec!["niri", "msg", "output", &o.name, "on"],
            vec!["niri", "msg", "output", &o.name, "mode", &mode],
            vec!["niri", "msg", "output", &o.name, "scale", &o.scale.to_string()],
            vec!["niri", "msg", "output", &o.name, "transform", &o.niri_transform()],
            vec!["niri", "msg", "output", &o.name, "position", "set", &x, &y],
        ] {
            run(&argv).ok_or_else(|| format!("niri refused: {}", argv[3..].join(" ")))?;
        }
    }
    for o in outs.iter().filter(|o| !o.on) {
        run(&["niri", "msg", "output", &o.name, "off"]).ok_or_else(|| format!("niri couldn't turn off {}", o.name))?;
    }
    Ok(())
}

// hl.monitor({...}) blocks in an existing monitors.lua, keyed by output, so
// rules for screens that are unplugged right now survive a rewrite.
fn lua_monitor_blocks(text: &str) -> Vec<(&str, &str)> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("hl.monitor(") {
        let commented = rest[..i].rsplit('\n').next().is_some_and(|l| l.trim_start().starts_with("--"));
        let tail = &rest[i..];
        let Some(j) = tail.find("})") else { break };
        let block = &tail[..j + 2];
        if let Some(name) = block.split_once("output").and_then(|(_, s)| s.split('"').nth(1)).filter(|_| !commented) {
            found.push((name, block));
        }
        rest = &tail[j + 2..];
    }
    found
}

fn hypr_lua(outs: &[Out], old: &str) -> String {
    let mut text = String::from("-- Generated by Digit Settings (Displays). Changes made there replace this file.\n\n");
    for o in outs {
        let mut props = vec![format!("    output = \"{}\"", o.name)];
        if o.on {
            props.push(format!("    mode = \"{}x{}@{:.3}\"", o.mode.w, o.mode.h, o.mode.mhz as f64 / 1000.0));
            props.push(format!("    position = \"{}x{}\"", o.x, o.y));
            props.push(format!("    scale = {}", o.scale));
            if o.hypr_transform() != 0 {
                props.push(format!("    transform = {}", o.hypr_transform()));
            }
            if o.ten_bit {
                props.push("    bitdepth = 10".into());
                if o.hdr == Hdr::Always {
                    props.push("    cm = \"hdr\"".into());
                    props.push(format!("    sdrbrightness = {}", trim(o.sdr_brightness)));
                    props.push(format!("    sdrsaturation = {}", trim(o.sdr_saturation)));
                }
            }
        } else {
            props.push("    disabled = true".into());
        }
        text.push_str(&format!("hl.monitor({{\n{}\n}})\n", props.join(",\n")));
    }
    for (name, block) in lua_monitor_blocks(old) {
        if !outs.iter().any(|o| o.name == name) {
            text.push_str(block);
            text.push('\n');
        }
    }
    text
}

// Hyprland watches every require()'d file and reloads by itself, unless the
// user turned that off.
fn hypr_reload_if_needed() {
    let off = run(&["hyprctl", "-j", "getoption", "misc:disable_autoreload"])
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("int").and_then(Value::as_i64))
        .is_some_and(|v| v != 0);
    if off {
        run(&["hyprctl", "reload"]);
    }
}

/// Display settings belong to the Digit session.
fn monitors_path() -> std::path::PathBuf {
    kit::hyprconf::dir().join("digit-monitors.lua")
}

/// Returns the old contents for Revert.
fn hypr_write(outs: &[Out]) -> Result<Option<String>, String> {
    if !kit::hyprconf::installed() {
        return Err("Log in to Hyprland with Digit to change these".into());
    }
    let monitors = monitors_path();
    let old = match std::fs::read_to_string(&monitors) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Couldn't back up display settings: {e}")),
    };
    save_atomic(&monitors, &hypr_lua(outs, old.as_deref().unwrap_or(""))).map_err(|e| e.to_string())?;
    hypr_reload_if_needed();
    Ok(old)
}

fn hypr_restore(old: Option<String>) -> Result<(), String> {
    if !kit::hyprconf::installed() { return Err("Digit session is unavailable".into()); }
    let path = monitors_path();
    match old {
        Some(text) => save_atomic(&path, &text),
        None => std::fs::remove_file(path),
    }.map_err(|e| e.to_string())?;
    run(&["hyprctl", "reload"]).ok_or("Hyprland couldn't reload display settings")?;
    hypr_check()
}

fn hypr_check() -> Result<(), String> {
    let errors = run(&["hyprctl", "configerrors"]).ok_or("Couldn't verify the Hyprland configuration")?;
    if let Some(error) = errors.lines().map(str::trim).find(|l| ["monitors.lua", "workspaces.lua", "digit-monitors", "hl.monitor", "\"monitors\"", "\"workspaces\""].iter().any(|k| l.contains(k))) {
        return Err(error.to_string());
    }
    Ok(())
}

fn save_atomic(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    kit::atomic::write(path, text)
}

fn persist(wm: Wm, outs: &[Out]) -> Result<String, String> {
    if !kit::setup::installed() {
        return Err("Log in to a Digit session to change these".into());
    }
    match wm {
        Wm::Niri => {
            let dir = kit::niriconf::niri();
            let mut text = String::new();
            for o in outs {
                if o.on {
                    text.push_str(&format!(
                        "output \"{}\" {{\n    mode \"{}x{}@{:.3}\"\n    scale {}\n    transform \"{}\"\n    position x={} y={}\n}}\n\n",
                        o.name,
                        o.mode.w,
                        o.mode.h,
                        o.mode.mhz as f64 / 1000.0,
                        o.scale,
                        o.niri_transform(),
                        o.x,
                        o.y
                    ));
                } else {
                    text.push_str(&format!("output \"{}\" {{\n    off\n}}\n\n", o.name));
                }
            }
            let test = glib::user_cache_dir().join("digit").join("niri-check");
            std::fs::create_dir_all(&test).map_err(|e| e.to_string())?;
            // Validate the output declarations without rewriting the session entry file.
            std::fs::write(test.join("config.kdl"), &text).map_err(|e| e.to_string())?;
            let ok = Command::new("niri").args(["validate", "-c"]).arg(test.join("config.kdl")).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
            let _ = std::fs::remove_dir_all(&test);
            if !ok {
                return Err("niri did not accept the saved display settings; they stay active until you log out".into());
            }
            save_atomic(&dir.join("digit-outputs.kdl"), &text).map_err(|e| e.to_string())?;
            kit::niriconf::sync()?;
            Ok("Saved to Digit's niri display config".into())
        }
        Wm::Hypr => Ok("Saved to Digit's Hyprland display config".into()),
        Wm::Other => Err("Display settings work on niri and Hyprland".into()),
    }
}

thread_local! {
    static REVERT: RefCell<Option<Rc<dyn Fn(bool)>>> = const { RefCell::new(None) };
}

pub fn revert_pending() {
    let finish = REVERT.with(|r| r.borrow_mut().take());
    if let Some(finish) = finish {
        finish(false);
    }
}

struct State {
    wm: Wm,
    outs: Vec<Out>,
    saved: Vec<Out>,
    pick: usize,
    drag: Option<(usize, i32, i32)>,
    fit: (f64, f64, f64),
    pending: Option<glib::SourceId>,
    undo: Option<Option<String>>,
}

impl State {
    fn set_scale(&mut self, i: usize, scale: f64) {
        if !scale::same(self.outs[i].scale, scale) {
            self.outs[i].scale = scale;
            snap(&mut self.outs, i);
        }
    }
}

fn normalize(outs: &mut [Out]) {
    let on: Vec<&Out> = outs.iter().filter(|o| o.on).collect();
    let (mx, my) = (on.iter().map(|o| o.x).min().unwrap_or(0), on.iter().map(|o| o.y).min().unwrap_or(0));
    for o in outs.iter_mut() {
        o.x -= mx;
        o.y -= my;
    }
}

fn snap(outs: &mut [Out], i: usize) {
    let (rw, rh) = outs[i].size();
    let (rx, ry) = (outs[i].x as f64, outs[i].y as f64);
    let mut best: Option<(f64, f64, f64)> = None;
    for (j, o) in outs.iter().enumerate() {
        if j == i || !o.on {
            continue;
        }
        let (ow, oh) = o.size();
        let (ox, oy) = (o.x as f64, o.y as f64);
        let align = |v: f64, lo: f64, len: f64, own: f64| {
            let v = v.clamp(lo - own + 1.0, lo + len - 1.0);
            [lo, lo + len - own].into_iter().find(|t| (v - t).abs() < 80.0).unwrap_or(v)
        };
        let ya = align(ry, oy, oh, rh);
        let xa = align(rx, ox, ow, rw);
        for (cx, cy) in [(ox + ow, ya), (ox - rw, ya), (xa, oy + oh), (xa, oy - rh)] {
            let overlaps = outs.iter().enumerate().any(|(k, p)| {
                if k == i || !p.on {
                    return false;
                }
                let (pw, ph) = p.size();
                cx < p.x as f64 + pw && cx + rw > p.x as f64 && cy < p.y as f64 + ph && cy + rh > p.y as f64
            });
            if overlaps {
                continue;
            }
            let d = (cx - rx).powi(2) + (cy - ry).powi(2);
            if best.is_none_or(|b| d < b.2) {
                best = Some((cx, cy, d));
            }
        }
    }
    if let Some((x, y, _)) = best {
        outs[i].x = x.round() as i32;
        outs[i].y = y.round() as i32;
    }
    normalize(outs);
}

fn hit(st: &State, x: f64, y: f64) -> Option<usize> {
    let (s, ox, oy) = st.fit;
    st.outs.iter().enumerate().rev().find(|(_, o)| {
        let (w, h) = o.size();
        let (rx, ry) = (ox + o.x as f64 * s, oy + o.y as f64 * s);
        o.on && x >= rx && x <= rx + w * s && y >= ry && y <= ry + h * s
    }).map(|(i, _)| i)
}

fn draw(st: &mut State, cr: &cairo::Context, w: f64, h: f64, accent: (f64, f64, f64), ink: (f64, f64, f64)) {
    let on: Vec<&Out> = st.outs.iter().filter(|o| o.on).collect();
    if on.is_empty() {
        return;
    }
    let maxx = on.iter().map(|o| o.x as f64 + o.size().0).fold(0.0, f64::max);
    let maxy = on.iter().map(|o| o.y as f64 + o.size().1).fold(0.0, f64::max);
    let s = ((w - 48.0) / maxx).min((h - 40.0) / maxy).min(0.25);
    let (ox, oy) = ((w - maxx * s) / 2.0, (h - maxy * s) / 2.0);
    st.fit = (s, ox, oy);
    for (i, o) in st.outs.iter().enumerate().filter(|(_, o)| o.on) {
        let (ow, oh) = o.size();
        let (x, y, rw, rh) = (ox + o.x as f64 * s + 2.0, oy + o.y as f64 * s + 2.0, ow * s - 4.0, oh * s - 4.0);
        let r = 10.0;
        cr.new_sub_path();
        cr.arc(x + rw - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
        cr.arc(x + rw - r, y + rh - r, r, 0.0, std::f64::consts::FRAC_PI_2);
        cr.arc(x + r, y + rh - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
        cr.arc(x + r, y + r, r, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
        cr.close_path();
        let picked = i == st.pick;
        if picked {
            cr.set_source_rgba(accent.0, accent.1, accent.2, 0.85);
        } else {
            cr.set_source_rgba(ink.0, ink.1, ink.2, 0.12);
        }
        let _ = cr.fill_preserve();
        cr.set_source_rgba(ink.0, ink.1, ink.2, if picked { 0.0 } else { 0.25 });
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        let text = if picked { (0.05, 0.05, 0.05) } else { ink };
        cr.set_source_rgb(text.0, text.1, text.2);
        cr.select_font_face("Readex Pro", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(14.0);
        if let Ok(ext) = cr.text_extents(&o.name) {
            cr.move_to(x + (rw - ext.width()) / 2.0, y + rh / 2.0);
            let _ = cr.show_text(&o.name);
        }
        cr.select_font_face("Readex Pro", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(11.5);
        let sub = format!("{}×{} · {}", o.mode.w, o.mode.h, o.mode.hz());
        if let Ok(ext) = cr.text_extents(&sub) {
            cr.move_to(x + (rw - ext.width()) / 2.0, y + rh / 2.0 + 18.0);
            let _ = cr.show_text(&sub);
        }
    }
}

fn rgb(c: gtk::gdk::RGBA) -> (f64, f64, f64) {
    (c.red() as f64, c.green() as f64, c.blue() as f64)
}

fn assign_workspace(prefs: &toml::Table, connector: &str, workspace: u8, active: bool) -> toml::Value {
    let mut assignments = kit::hyprconf::workspace_monitors(prefs);
    for numbers in assignments.values_mut() {
        numbers.retain(|n| *n != workspace);
    }
    if active {
        assignments.entry(connector.to_string()).or_default().push(workspace);
    }
    toml::Value::Table(assignments.into_iter().map(|(name, numbers)| {
        (name, toml::Value::Array(numbers.into_iter().map(|n| toml::Value::Integer(n.into())).collect()))
    }).collect())
}

fn save_role(key: &str, value: toml::Value) {
    if !kit::setup::installed() {
        ui::fail("Log in to a Digit session to change these");
        return;
    }
    let old = crate::prefs::read().get(key).cloned();
    if let Err(e) = crate::prefs::set(key, value) {
        ui::fail(&e);
        return;
    }
    if let Err(e) = kit::setup::apply() {
        let restored = match old {
            Some(value) => crate::prefs::set(key, value),
            None => crate::prefs::unset(key),
        };
        if let Err(restore) = restored.and_then(|_| kit::setup::apply()) {
            ui::fail(&format!("{e}. Could not restore the saved setting: {restore}"));
        } else {
            ui::fail(&e);
        }
    }
}

type Refill = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// The selected display's roles, which save right away: primary, and on Hyprland the
/// workspaces that live on it.
fn roles(detail: &gtk::Box, wm: Wm, o: &Out, outs: &[Out], refill: Refill) {
    let prefs = crate::prefs::read();
    let primary = crate::prefs::get_str(&prefs, "primary_monitor", "");
    let redraw = move || {
        if let Some(f) = refill.borrow().clone() {
            glib::idle_add_local_once(move || f());
        }
    };
    let (row, end) = ui::row(Some("star"), "Primary display", if wm == Wm::Hypr {
        "The dock and workspace 1 start here"
    } else {
        "The dock starts here and it has focus at login"
    });
    let sw = gtk::Switch::new();
    sw.set_active(primary == o.name);
    sw.set_valign(gtk::Align::Center);
    {
        let (name, redraw) = (o.name.clone(), redraw.clone());
        sw.connect_active_notify(move |w| {
            save_role("primary_monitor", toml::Value::String(if w.is_active() { name.clone() } else { String::new() }));
            redraw();
        });
    }
    end.append(&sw);
    detail.append(&row);
    if wm != Wm::Hypr || outs.iter().filter(|o| o.on).count() < 2 {
        return;
    }
    let assignments = kit::hyprconf::workspace_monitors(&prefs);
    let explicit_one = assignments.values().any(|numbers| numbers.contains(&1));
    let (row, end) = ui::row(Some("view_carousel"), "Workspaces", "Open on this display");
    let chips = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    chips.add_css_class("seg");
    chips.set_valign(gtk::Align::Center);
    for number in 1..=10_u8 {
        let button = gtk::ToggleButton::with_label(&number.to_string());
        button.set_focus_on_click(false);
        let implicit = number == 1 && !explicit_one && primary == o.name;
        button.set_active(implicit || assignments.get(&o.name).is_some_and(|numbers| numbers.contains(&number)));
        button.set_tooltip_text(Some(if implicit { "Workspace 1 follows the primary display" } else { "Open this workspace on this display" }));
        // The primary default moves with the primary display; never offer a toggle that
        // immediately turns itself back on.
        button.set_sensitive(!implicit);
        let (connector, redraw) = (o.name.clone(), redraw.clone());
        button.connect_toggled(move |b| {
            save_role("monitor_workspaces", assign_workspace(&crate::prefs::read(), &connector, number, b.is_active()));
            redraw();
        });
        chips.append(&button);
    }
    end.append(&chips);
    detail.append(&row);
}

const SHEET_MARGIN: i32 = 24;

/// A dialog card centred over the Settings page with a dimmed backdrop.
#[derive(Clone)]
struct Sheet {
    root: gtk::Box,
    card: gtk::Box,
}

impl Sheet {
    fn new(title: &str, detail: &gtk::Label, buttons: &[&gtk::Button]) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("sheet-backdrop");
        root.set_hexpand(true);
        root.set_vexpand(true);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
        card.add_css_class("dialog");
        card.set_size_request(420, -1);
        card.set_halign(gtk::Align::Center);
        card.set_valign(gtk::Align::Center);
        card.set_vexpand(true);
        card.set_margin_start(24);
        card.set_margin_end(24);
        card.append(&kit::ui::text(title, "dialog-title"));
        detail.set_xalign(0.0);
        card.append(detail);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_halign(gtk::Align::End);
        row.set_margin_top(6);
        for b in buttons {
            row.append(*b);
        }
        card.append(&row);
        root.append(&card);
        Sheet { root, card }
    }

    fn show(&self) {
        if self.root.parent().is_some() {
            return;
        }
        let Some(layer) = crate::layer() else { return };
        self.root.set_opacity(0.0);
        self.root.set_can_target(true);
        layer.add_overlay(&self.root);
        kit::ui::settle(&self.root, &self.card, SHEET_MARGIN, true, || {});
    }

    fn hide(&self) {
        if self.root.parent().is_none() {
            return;
        }
        self.root.set_can_target(false);
        let root = self.root.clone();
        kit::ui::settle(&self.root, &self.card, SHEET_MARGIN, false, move || {
            if let Some(layer) = root.parent().and_downcast::<gtk::Overlay>() {
                layer.remove_overlay(&root);
            }
        });
    }
}

pub fn build() -> gtk::Widget {
    let (scroll, body) = ui::page("Displays", "Drag screens to arrange them, then choose resolution, refresh rate, scale and rotation. New settings undo themselves after 15 seconds unless you keep them.");
    if let Some(kind) = kit::setup::kind().filter(|_| !kit::setup::installed()) {
        crate::desktop::session_notice(&body, kind);
        crate::desktop::night_light(&body, &crate::prefs::read());
        return scroll.upcast();
    }
    let (wm, outs) = read();
    if wm == Wm::Other || outs.is_empty() {
        let card = ui::card();
        let (row, _) = ui::row(Some("monitor"), "Displays", "Display settings work on niri and Hyprland.");
        card.append(&row);
        body.append(&card);
        crate::desktop::night_light(&body, &crate::prefs::read());
        return scroll.upcast();
    }
    let scaling = scale::Policy::read(wm);
    let st = Rc::new(RefCell::new(State { wm, saved: outs.clone(), outs, pick: 0, drag: None, fit: (0.1, 0.0, 0.0), pending: None, undo: None }));
    let area = gtk::DrawingArea::new();
    area.set_content_height(250);
    area.set_hexpand(true);
    let card = ui::card();
    card.append(&area);
    body.append(&card);
    let detail = ui::card();
    body.append(&detail);
    // Keep or revert asks in a dialog over the page, like the dialogs in Files.
    let ask = kit::ui::text("", "sub");
    let revert = ui::button("Revert", "");
    let keep = ui::button("Keep Changes", "accent");
    let bar = Sheet::new("Keep these display settings?", &ask, &[&revert, &keep]);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_halign(gtk::Align::End);
    actions.set_margin_top(4);
    let reset = ui::button("Reset", "");
    let apply = ui::button("Apply", "accent");
    actions.append(&reset);
    actions.append(&apply);
    body.append(&actions);

    let refill: Refill = Rc::new(RefCell::new(None));
    {
        let (st, area) = (st.clone(), area.clone());
        let widget = area.clone();
        area.set_draw_func(move |_, cr, w, h| {
            #[allow(deprecated)]
            let accent = widget.style_context().lookup_color("d_accent").map(rgb).unwrap_or((0.45, 0.65, 1.0));
            let ink = rgb(widget.color());
            if let Ok(mut s) = st.try_borrow_mut() {
                draw(&mut s, cr, w as f64, h as f64, accent, ink);
            }
        });
    }
    let fill = {
        let (st, detail, area, refill) = (st.clone(), detail.clone(), area.clone(), refill.clone());
        Rc::new(move || {
            kit::ui::clear(&detail);
            let (o, count_on) = {
                let s = st.borrow();
                (s.outs.get(s.pick).cloned(), s.outs.iter().filter(|o| o.on).count())
            };
            let Some(o) = o else { return };
            let head = kit::ui::text(&format!("{}  ·  {}", o.name, o.label), "name");
            head.set_margin_start(12);
            head.set_margin_top(8);
            head.set_margin_bottom(4);
            detail.append(&head);
            let (row, end) = ui::row(Some("power_settings_new"), "Use this display", "");
            let sw = gtk::Switch::new();
            sw.set_active(o.on);
            sw.set_valign(gtk::Align::Center);
            sw.set_sensitive(!(o.on && count_on <= 1));
            let (s2, a2, r2) = (st.clone(), area.clone(), refill.clone());
            sw.connect_active_notify(move |w| {
                {
                    let mut s = s2.borrow_mut();
                    let i = s.pick;
                    s.outs[i].on = w.is_active();
                    normalize(&mut s.outs);
                }
                a2.queue_draw();
                if let Some(f) = r2.borrow().clone() {
                    glib::idle_add_local_once(move || f());
                }
            });
            end.append(&sw);
            detail.append(&row);
            if !o.on {
                return;
            }
            if kit::setup::installed() {
                let s = st.borrow();
                roles(&detail, s.wm, &o, &s.outs, refill.clone());
            }
            let mut sizes: Vec<(i32, i32)> = Vec::new();
            for m in &o.modes {
                if !sizes.contains(&(m.w, m.h)) {
                    sizes.push((m.w, m.h));
                }
            }
            sizes.sort_by_key(|(w, h)| std::cmp::Reverse(w * h));
            let labels: Vec<String> = sizes.iter().map(|(w, h)| format!("{w} × {h}")).collect();
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let at = sizes.iter().position(|s| *s == (o.mode.w, o.mode.h)).unwrap_or(0);
            let (row, end) = ui::row(Some("aspect_ratio"), "Resolution", "");
            let pick = kit::ui::dropdown(&refs, at as u32);
            let (s2, a2, r2) = (st.clone(), area.clone(), refill.clone());
            pick.connect_selected_notify(move |p| {
                let Some((w, h)) = sizes.get(p.selected() as usize).copied() else { return };
                {
                    let mut s = s2.borrow_mut();
                    let i = s.pick;
                    let best = s.outs[i].modes.iter().filter(|m| m.w == w && m.h == h).max_by_key(|m| m.mhz).copied();
                    if let Some(m) = best {
                        s.outs[i].mode = m;
                        s.outs[i].scale = scaling.resolve(m, s.outs[i].scale).unwrap_or(1.0);
                    }
                    snap(&mut s.outs, i);
                }
                a2.queue_draw();
                if let Some(f) = r2.borrow().clone() {
                    glib::idle_add_local_once(move || f());
                }
            });
            end.append(&pick);
            detail.append(&row);
            let mut rates: Vec<Mode> = o.modes.iter().filter(|m| m.w == o.mode.w && m.h == o.mode.h).copied().collect();
            rates.sort_by_key(|m| std::cmp::Reverse(m.mhz));
            rates.dedup_by_key(|m| m.mhz);
            let labels: Vec<String> = rates.iter().map(Mode::hz).collect();
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let at = rates.iter().position(|m| m.mhz == o.mode.mhz).unwrap_or(0);
            let (row, end) = ui::row(Some("speed"), "Refresh rate", "");
            let pick = kit::ui::dropdown(&refs, at as u32);
            let (s2, a2) = (st.clone(), area.clone());
            pick.connect_selected_notify(move |p| {
                let Some(m) = rates.get(p.selected() as usize).copied() else { return };
                let mut s = s2.borrow_mut();
                let i = s.pick;
                s.outs[i].mode = m;
                drop(s);
                a2.queue_draw();
            });
            end.append(&pick);
            detail.append(&row);
            let (row, end) = ui::row(Some("zoom_in"), "Scale", "Bigger text and controls at higher values");
            let (s2, a2, r2) = (st.clone(), area.clone(), refill.clone());
            let i = st.borrow().pick;
            let selected = st.clone();
            let pick = scale::picker(scaling, o.mode, o.scale, move || selected.borrow().outs[i].turn, move |v, custom| {
                s2.borrow_mut().set_scale(i, v);
                a2.queue_draw();
                if custom && let Some(f) = r2.borrow().clone() {
                    glib::idle_add_local_once(move || f());
                }
            });
            end.append(&pick);
            detail.append(&row);
            let (row, end) = ui::row(Some("screen_rotation"), "Rotation", "");
            let pick = kit::ui::dropdown(&["Normal", "90°", "180°", "270°"], o.turn as u32 % 4);
            let (s2, a2) = (st.clone(), area.clone());
            pick.connect_selected_notify(move |p| {
                let mut s = s2.borrow_mut();
                let i = s.pick;
                s.outs[i].turn = p.selected() as u8 % 4;
                snap(&mut s.outs, i);
                drop(s);
                a2.queue_draw();
            });
            end.append(&pick);
            detail.append(&row);
            if st.borrow().wm == Wm::Hypr {
                // Applied with the rest, so a display that can't take it comes back by itself.
                let (row, end) = ui::row(Some("palette"), "10-bit color", "Smoother gradients and the full range of wide-color content. Some capture apps may not support it");
                let sw = gtk::Switch::new();
                sw.set_active(o.ten_bit);
                sw.set_valign(gtk::Align::Center);
                let s2 = st.clone();
                sw.connect_active_notify(move |w| {
                    let mut s = s2.borrow_mut();
                    let i = s.pick;
                    s.outs[i].ten_bit = w.is_active();
                });
                end.append(&sw);
                detail.append(&row);
                // HDR needs the display already running in 10-bit color: wide color on 8 bits
                // bands, and Hyprland warns about it.
                let ready = st.borrow().saved.iter().any(|s| s.name == o.name && s.on && s.ten_bit);
                let (row, end) = ui::row(Some("contrast"), "HDR", if ready {
                    "In full screen: games and videos that ask for it switch the display while they're full screen"
                } else {
                    "Turn on 10-bit color above and keep it first"
                });
                let at = if ready { o.hdr as u32 } else { 0 };
                let pick = kit::ui::dropdown(&["Off", "In full screen", "Always"], at);
                let (s2, r2) = (st.clone(), refill.clone());
                pick.connect_selected_notify(move |p| {
                    {
                        let mut s = s2.borrow_mut();
                        let i = s.pick;
                        s.outs[i].hdr = [Hdr::Off, Hdr::FullScreen, Hdr::Always][p.selected() as usize % 3];
                    }
                    if let Some(f) = r2.borrow().clone() {
                        glib::idle_add_local_once(move || f());
                    }
                });
                end.append(&pick);
                row.set_sensitive(ready);
                detail.append(&row);
                if ready && o.hdr == Hdr::Always {
                    for (icon, title, sub, value, set) in [
                        ("brightness_6", "SDR brightness", "How bright apps and the desktop look in HDR", o.sdr_brightness, (|o: &mut Out, v| o.sdr_brightness = v) as fn(&mut Out, f64)),
                        ("palette", "SDR saturation", "How vivid their colors look in HDR", o.sdr_saturation, |o: &mut Out, v| o.sdr_saturation = v),
                    ] {
                        let (row, end) = ui::row(Some(icon), title, sub);
                        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.5, 2.0, 0.05);
                        scale.set_value(value);
                        scale.set_draw_value(false);
                        scale.set_size_request(240, -1);
                        let s2 = st.clone();
                        scale.connect_value_changed(move |sc| {
                            let mut s = s2.borrow_mut();
                            let i = s.pick;
                            set(&mut s.outs[i], (sc.value() * 20.0).round() / 20.0);
                        });
                        end.append(&scale);
                        detail.append(&row);
                    }
                }
            }
        })
    };
    *refill.borrow_mut() = Some(fill.clone());
    fill();
    let drag = gtk::GestureDrag::new();
    {
        let (s2, a2, f2) = (st.clone(), area.clone(), fill.clone());
        drag.connect_drag_begin(move |_, x, y| {
            let mut s = s2.borrow_mut();
            if let Some(i) = hit(&s, x, y) {
                let changed = s.pick != i;
                s.pick = i;
                s.drag = Some((i, s.outs[i].x, s.outs[i].y));
                drop(s);
                a2.queue_draw();
                if changed {
                    f2();
                }
            }
        });
    }
    {
        let (s2, a2) = (st.clone(), area.clone());
        drag.connect_drag_update(move |_, dx, dy| {
            let mut s = s2.borrow_mut();
            let Some((i, x0, y0)) = s.drag else { return };
            let k = s.fit.0.max(0.0001);
            s.outs[i].x = x0 + (dx / k).round() as i32;
            s.outs[i].y = y0 + (dy / k).round() as i32;
            drop(s);
            a2.queue_draw();
        });
    }
    {
        let (s2, a2) = (st.clone(), area.clone());
        drag.connect_drag_end(move |_, _, _| {
            let mut s = s2.borrow_mut();
            if let Some((i, _, _)) = s.drag.take() {
                snap(&mut s.outs, i);
            }
            drop(s);
            a2.queue_draw();
        });
    }
    area.add_controller(drag);
    {
        let (s2, a2, f2) = (st.clone(), area.clone(), fill.clone());
        reset.connect_clicked(move |_| {
            let (_, outs) = read();
            {
                let mut s = s2.borrow_mut();
                s.saved = outs.clone();
                s.outs = outs;
                s.pick = s.pick.min(s.outs.len().saturating_sub(1));
            }
            a2.queue_draw();
            f2();
        });
    }
    let finish = {
        let (s2, a2, f2, bar, apply) = (st.clone(), area.clone(), fill.clone(), bar.clone(), apply.clone());
        Rc::new(move |keep: bool| {
            let previous = REVERT.with(|r| r.borrow_mut().take());
            drop(previous);
            let (wm, outs, saved, pending, undo) = {
                let mut s = s2.borrow_mut();
                (s.wm, s.outs.clone(), s.saved.clone(), s.pending.take(), s.undo.take())
            };
            if let Some(id) = pending {
                id.remove();
            }
            bar.hide();
            apply.set_sensitive(true);
            if keep {
                match persist(wm, &outs) {
                    Ok(msg) => {
                        // Full screen HDR is one Hyprland switch; never left on without 10-bit.
                        let full = outs.iter().any(|o| o.on && o.ten_bit && o.hdr == Hdr::FullScreen);
                        if wm == Wm::Hypr && full != crate::prefs::get_bool(&crate::prefs::read(), "hdr_fullscreen", false) {
                            crate::desktop::save("hdr_fullscreen", toml::Value::Boolean(full));
                        }
                        s2.borrow_mut().saved = outs;
                        ui::done(&msg);
                    }
                    Err(e) => ui::fail(&e),
                }
            } else {
                let restored = match (wm, undo) {
                    (Wm::Hypr, Some(old)) => hypr_restore(old),
                    _ => apply_now(wm, &saved),
                };
                match restored {
                    Ok(()) => {
                        s2.borrow_mut().outs = saved;
                        ui::done("Display settings restored");
                    }
                    Err(e) => ui::fail(&format!("Couldn't restore display settings: {e}")),
                }
            }
            a2.queue_draw();
            f2();
        })
    };
    {
        let f = finish.clone();
        keep.connect_clicked(move |_| f(true));
        let f = finish.clone();
        revert.connect_clicked(move |_| f(false));
    }
    {
        let (s2, bar, ask, finish, apply2) = (st.clone(), bar.clone(), ask.clone(), finish.clone(), apply.clone());
        apply.connect_clicked(move |_| {
            revert_pending();
            let (wm, outs, saved) = {
                let s = s2.borrow();
                (s.wm, s.outs.clone(), s.saved.clone())
            };
            if outs == saved {
                ui::done("Nothing changed");
                return;
            }
            if wm == Wm::Hypr {
                match hypr_write(&outs) {
                    Ok(old) => s2.borrow_mut().undo = Some(old),
                    Err(e) => {
                        ui::fail(&e);
                        return;
                    }
                }
                let (finish, s3) = (finish.clone(), s2.clone());
                glib::timeout_add_local_once(Duration::from_millis(900), move || {
                    if s3.borrow().undo.is_none() {
                        return;
                    }
                    if let Err(e) = hypr_check() {
                        finish(false);
                        ui::fail(&format!("Hyprland did not accept the new display settings: {e}"));
                    }
                });
            } else if let Err(e) = apply_now(wm, &outs) {
                match apply_now(wm, &saved) {
                    Ok(()) => ui::fail(&e),
                    Err(err) => ui::fail(&format!("{e}. Couldn't restore display settings: {err}")),
                }
                return;
            }
            REVERT.with(|r| *r.borrow_mut() = Some(finish.clone()));
            apply2.set_sensitive(false);
            bar.show();
            let left = Rc::new(std::cell::Cell::new(15));
            ask.set_text("Keep these display settings? Reverting in 15 s");
            let (ask, finish, left, s3) = (ask.clone(), finish.clone(), left.clone(), s2.clone());
            let id = glib::timeout_add_local(Duration::from_secs(1), move || {
                let n = left.get() - 1;
                left.set(n);
                if n <= 0 {
                    let _ = s3.borrow_mut().pending.take();
                    finish(false);
                    return glib::ControlFlow::Break;
                }
                ask.set_text(&format!("Keep these display settings? Reverting in {n} s"));
                glib::ControlFlow::Continue
            });
            s2.borrow_mut().pending = Some(id);
        });
    }
    crate::desktop::night_light(&body, &crate::prefs::read());
    scroll.upcast()
}

#[cfg(test)]
pub(super) fn test_scale_picker(changed: impl Fn(f64, bool) + 'static) -> gtk::DropDown {
    scale::picker(scale::Policy::Hypr, Mode { w: 1920, h: 1080, mhz: 60000 }, 1.25, || 0, changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_revert_runs_once_and_can_reenter() {
        let calls = Rc::new(std::cell::Cell::new(0));
        let count = calls.clone();
        REVERT.with(|r| *r.borrow_mut() = Some(Rc::new(move |keep| {
            assert!(!keep);
            count.set(count.get() + 1);
            revert_pending();
        })));
        revert_pending();
        revert_pending();
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn bit_depth_and_hdr_are_written_only_for_a_display_in_10_bit_color() {
        let out = |name: &str, ten_bit: bool, hdr: Hdr| Out { name: name.into(), label: String::new(), modes: Vec::new(), mode: Mode { w: 2560, h: 1440, mhz: 165000 }, x: 0, y: 0, scale: 1.0, turn: 0, flip: false, on: true, ten_bit, hdr, sdr_brightness: 1.2, sdr_saturation: 0.9 };
        let lua = hypr_lua(&[out("DP-2", true, Hdr::Always), out("DP-3", true, Hdr::FullScreen), out("HDMI-A-1", false, Hdr::Always)], "");
        let block = |name: &str| lua.split("hl.monitor(").find(|b| b.contains(&format!("\"{name}\""))).unwrap().to_string();
        assert!(block("DP-2").contains("bitdepth = 10"));
        assert!(block("DP-2").contains("cm = \"hdr\"") && block("DP-2").contains("sdrbrightness = 1.2") && block("DP-2").contains("sdrsaturation = 0.9"));
        // Full screen HDR is Hyprland's cm_auto_hdr, not a monitor setting.
        assert!(block("DP-3").contains("bitdepth = 10") && !block("DP-3").contains("cm ="));
        assert!(!block("HDMI-A-1").contains("bitdepth") && !block("HDMI-A-1").contains("cm ="));
    }

    #[test]
    fn fractional_scale_survives_layout_rotation_and_lua_serialization() {
        let mode = Mode { w: 1920, h: 1080, mhz: 60000 };
        let mut output = Out {
            name: "DP-2".into(), label: String::new(), modes: vec![mode], mode, x: 0, y: 0,
            scale: scale::Policy::Hypr.resolve(mode, 1.75).unwrap(), turn: 1, flip: false, on: true,
            ten_bit: false, hdr: Hdr::Off, sdr_brightness: 1.0, sdr_saturation: 1.0,
        };
        assert_eq!(output.size(), (648.0, 1152.0));
        let lua = hypr_lua(std::slice::from_ref(&output), "");
        let written = lua.lines().find_map(|l| l.trim().strip_prefix("scale = ")).unwrap().trim_end_matches(',');
        assert_eq!(written.parse::<f64>().unwrap(), output.scale);
        output.scale = 1.6666666;
        assert_eq!(output.size(), (648.0, 1152.0));
    }

    #[test]
    fn moving_a_workspace_keeps_other_and_unplugged_assignments() {
        let mut prefs = "[monitor_workspaces]\nDP-1 = [1, 2]\nHDMI-A-1 = [3, 4]\nUNPLUGGED = [9, 10]\n".parse::<toml::Table>().unwrap();
        prefs.insert("monitor_workspaces".into(), assign_workspace(&prefs, "DP-1", 3, true));
        let assignments = kit::hyprconf::workspace_monitors(&prefs);
        assert_eq!(assignments["DP-1"], [1, 2, 3]);
        assert_eq!(assignments["HDMI-A-1"], [4]);
        assert_eq!(assignments["UNPLUGGED"], [9, 10]);
        prefs.insert("monitor_workspaces".into(), assign_workspace(&prefs, "DP-1", 3, false));
        let assignments = kit::hyprconf::workspace_monitors(&prefs);
        assert_eq!(assignments["DP-1"], [1, 2]);
        assert_eq!(assignments["UNPLUGGED"], [9, 10]);
    }
}
